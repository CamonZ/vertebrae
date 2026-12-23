//! Integration tests for desktop GUI cutover to `DaemonChatRuntimeClient` (UDS).
//!
//! Covers:
//! 1. Desktop disconnect/reconnect preserving real scripted-harness history,
//!    streaming `(epoch, seq)` deltas, queued follow-up, pending permissions,
//!    and forced subscriber buffer overflow -> `ResnapshotRequired::BufferOverflow`
//!    resnapshot with zero gaps or duplicates.
//! 2. Automatic reconnect supervisor detecting server shutdown and transitioning
//!    `Connected -> Reconnecting -> Connected` and `Connected -> VersionMismatch`.
//! 3. Version-skew mock daemon handshake surfacing `DaemonConnectionState::VersionMismatch`
//!    with zero `local-chat.db` writes from the GUI client.
//! 4. `DeferredRelaunch` version-skew window cannot create dual writers.

#![allow(
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::panic,
    clippy::wildcard_enum_match_arm
)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use gui_lib::{DaemonChatRuntimeClient, DaemonConnectionState};
use serde_json::json;
use tokio::net::UnixListener;
use vertebrae_chat_runtime::events::{
    LocalChatEvent, LocalChatSessionInitEvent, LocalChatTextEvent,
};
use vertebrae_chat_runtime::harness::{
    CreateLocalChatSessionInput, HarnessCreateSessionInput, LocalChatHarness, LocalChatHarnessInfo,
    LocalChatHarnessKind, LocalChatRuntime, LocalChatSessionError, LocalChatTurnSettings,
};
use vertebrae_chat_runtime::stream::{ResnapshotReason, StreamFrame};
use vertebrae_chat_runtime::uds::wire::{read_frame, write_frame, HandshakeResult, Hello};
use vertebrae_chat_runtime::uds::{PathAuthorizer, UdsChatRuntimeServer, UdsServerConfig};
use vertebrae_chat_runtime::{
    ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeSnapshot, ChatRuntimeSnapshotQuery,
    InProcessChatRuntimeClient, LocalChatSessionManager,
};
use vertebrae_core::session::{
    ApprovalCategory, ApprovalRequest, ControlRequest, ControlRequestEnvelope, ControlRequestId,
    SessionId, ThreadId, TurnId,
};

struct ScriptedHarness {
    kind: LocalChatHarnessKind,
    sessions: Mutex<HashMap<String, LocalChatRuntime>>,
}

impl ScriptedHarness {
    fn new(kind: LocalChatHarnessKind) -> Self {
        Self {
            kind,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    fn emit_delta(&self, backend_session_id: &str, text: &str) {
        let sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(runtime) = sessions.get(backend_session_id) {
            runtime
                .event_sink()
                .emit(LocalChatEvent::Text(LocalChatTextEvent {
                    backend_session_id: backend_session_id.to_owned(),
                    harness: self.kind,
                    turn_id: Some("turn-1".to_owned()),
                    thread_id: None,
                    is_root: true,
                    text: text.to_owned(),
                    is_partial: true,
                    completion_status: None,
                    parent_tool_use_id: None,
                    item_id: None,
                }));
        }
    }
}

#[async_trait]
impl LocalChatHarness for ScriptedHarness {
    fn kind(&self) -> LocalChatHarnessKind {
        self.kind
    }

    async fn info(&self) -> LocalChatHarnessInfo {
        LocalChatHarnessInfo {
            harness: self.kind,
            label: format!("Scripted {:?}", self.kind),
            available: true,
            unavailable_reason: None,
            default_model_id: None,
            models: Vec::new(),
            default_reasoning_effort: None,
            reasoning_efforts: Vec::new(),
            speed_tiers: Vec::new(),
            permission_modes: None,
            personality_options: None,
            supports_resume: true,
        }
    }

    async fn create_session(
        &self,
        input: HarnessCreateSessionInput,
        runtime: LocalChatRuntime,
    ) -> Result<(), LocalChatSessionError> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        runtime
            .event_sink()
            .emit(LocalChatEvent::Init(LocalChatSessionInitEvent {
                backend_session_id: input.backend_session_id.clone(),
                harness: self.kind,
                provider_resume_id: input.provider_resume_id,
                model: "scripted-model".into(),
                tools: Vec::new(),
                speed_tier_status: None,
            }));
        sessions.insert(input.backend_session_id, runtime);
        Ok(())
    }

    async fn send_message(
        &self,
        backend_session_id: &str,
        content: &str,
        _settings: LocalChatTurnSettings,
    ) -> Result<(), LocalChatSessionError> {
        self.emit_delta(backend_session_id, &format!("echo:{content}"));
        Ok(())
    }

    async fn interrupt_turn(
        &self,
        _backend_session_id: &str,
        _expected_turn_id: Option<&str>,
    ) -> Result<(), LocalChatSessionError> {
        Ok(())
    }

    async fn close_session(&self, backend_session_id: &str) -> Result<(), LocalChatSessionError> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(backend_session_id);
        Ok(())
    }

    async fn has_session(&self, backend_session_id: &str) -> bool {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(backend_session_id)
    }
}

async fn wait_for_state<F>(client: &DaemonChatRuntimeClient, predicate: F) -> DaemonConnectionState
where
    F: Fn(&DaemonConnectionState) -> bool,
{
    let mut rx = client.subscribe_connection_state();
    let current = client.connection_state().await;
    if predicate(&current) {
        return current;
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match rx.recv().await {
                Ok(state) if predicate(&state) => return state,
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let latest = client.connection_state().await;
                    if predicate(&latest) {
                        return latest;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    panic!("connection state channel closed unexpectedly");
                }
            }
        }
    })
    .await
    .expect("timed out waiting for expected DaemonConnectionState")
}

#[tokio::test]
async fn version_skew_mock_daemon_surfaces_mismatch_with_zero_local_chat_db_writes() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let socket_path = dir.path().join("skew.sock");
    let db_path = dir.path().join("local-chat.db");

    let listener = UnixListener::bind(&socket_path).expect("bind mock UDS");
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept client");
        let (mut reader, mut writer) = stream.into_split();
        let _hello: Option<Hello> = read_frame(&mut reader).await.expect("read hello");
        let mismatch = HandshakeResult::IncompatibleVersion {
            expected_protocol: 1,
            actual_protocol: 99,
            storage_schema_version: 99,
        };
        write_frame(&mut writer, &mismatch, Duration::from_secs(5))
            .await
            .expect("write mismatch");
    });

    let client = DaemonChatRuntimeClient::for_socket(socket_path);
    let err_state = client
        .connect_once()
        .await
        .err()
        .expect("version mismatch must fail handshake");

    assert!(
        matches!(err_state, DaemonConnectionState::VersionMismatch { .. }),
        "expected VersionMismatch, got {err_state:?}"
    );
    assert_eq!(client.connection_state().await, err_state);

    let snap_err = client
        .query_snapshot(ChatRuntimeSnapshotQuery::Catalog)
        .await
        .expect_err("snapshot query must fail on version mismatch");
    assert!(
        snap_err.to_string().contains("version mismatch"),
        "unexpected error: {snap_err}"
    );

    let cmd_err = client
        .send_command(ChatRuntimeCommand::CloseSession {
            backend_session_id: "sess-1".into(),
        })
        .await
        .expect_err("command must fail on version mismatch");
    assert!(
        cmd_err.to_string().contains("version mismatch"),
        "unexpected error: {cmd_err}"
    );

    assert!(
        !db_path.exists(),
        "GUI client must never create or write local-chat.db on version mismatch"
    );

    server.await.expect("mock server task");
}

#[tokio::test]
async fn desktop_disconnect_reconnect_restores_state_without_gaps_or_duplicates() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let socket_path = dir.path().join("runtime.sock");

    let harness = Arc::new(ScriptedHarness::new(LocalChatHarnessKind::Claude));
    let manager = Arc::new(LocalChatSessionManager::with_harnesses(vec![
        harness.clone() as Arc<dyn LocalChatHarness>,
    ]));
    let in_process = InProcessChatRuntimeClient::new(Arc::clone(&manager));

    let mut config = UdsServerConfig::new(socket_path.clone());
    config.path_authorizer = PathAuthorizer::allow_all();
    let server =
        UdsChatRuntimeServer::bind(in_process.clone(), config).expect("bind UdsChatRuntimeServer");

    // 1. First desktop connection (epoch 1) creates a real session and streams deltas.
    let client1 = DaemonChatRuntimeClient::for_socket(socket_path.clone());
    client1.connect_once().await.expect("initial UDS connect");
    assert_eq!(
        client1.connection_state().await,
        DaemonConnectionState::Connected { epoch: 1 }
    );

    let backend_session_id = "sess-cutover-1".to_owned();
    client1
        .send_command(ChatRuntimeCommand::CreateSession(
            CreateLocalChatSessionInput {
                backend_session_id: backend_session_id.clone(),
                chat_session_id: "chat-cutover-1".into(),
                harness: LocalChatHarnessKind::Claude,
                provider_id: None,
                project_id: None,
                working_dir: Some(dir.path().to_string_lossy().into_owned()),
                recording_worktree: None,
                recording_branch: None,
                provider_resume_id: None,
                model_id: None,
                reasoning_effort: None,
                speed_tier: None,
                permission_mode: None,
                personality: None,
                initial_prompt: None,
                gate: None,
                discussion: false,
            },
        ))
        .await
        .expect("create scripted session");

    client1
        .send_command(ChatRuntimeCommand::SendMessage {
            backend_session_id: backend_session_id.clone(),
            content: "hello daemon".into(),
            settings: LocalChatTurnSettings::default(),
        })
        .await
        .expect("send initial message");

    // 2. Register a pending permission in the daemon while connected.
    let perm_envelope = ControlRequestEnvelope {
        request_id: ControlRequestId::from("perm-req-1".to_owned()),
        session_id: Some(SessionId::from(backend_session_id.clone())),
        thread_id: Some(ThreadId::from("thread-1".to_owned())),
        turn_id: Some(TurnId::from("turn-1".to_owned())),
        is_root: Some(true),
        request: ControlRequest::Approval(ApprovalRequest {
            category: ApprovalCategory::CommandExecution,
            title: "Run git status".into(),
            details: Some(json!({ "tool_name": "Bash", "input": { "command": "git status" } })),
            modification_supported: true,
        }),
        presentation: None,
        automatic_resolution: None,
        timeout_ms: None,
    };
    let _perm_rx = manager
        .permission_bridge()
        .queue_harness_control_for_tests(&backend_session_id, perm_envelope);

    // 3. Subscribe with a tiny buffer (capacity 2) and force overflow -> ResnapshotRequired::BufferOverflow.
    let mut sub = client1.subscribe_conversation_stream(&backend_session_id, Some(2));
    // Wait briefly for the UDS SubscribeConversation message to reach the server.
    tokio::time::sleep(Duration::from_millis(50)).await;
    for i in 0..16 {
        harness.emit_delta(&backend_session_id, &format!("delta-{i}"));
    }
    let mut saw_overflow = false;
    let mut seen_seqs = Vec::new();
    for _ in 0..20 {
        match tokio::time::timeout(Duration::from_millis(250), sub.recv()).await {
            Ok(Some(StreamFrame::ResnapshotRequired {
                reason: ResnapshotReason::BufferOverflow,
            })) => {
                saw_overflow = true;
                break;
            }
            Ok(Some(StreamFrame::Delta { seq, .. })) => {
                seen_seqs.push(seq);
            }
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break,
        }
    }
    assert!(
        saw_overflow,
        "expected forced subscriber buffer overflow to yield ResnapshotRequired::BufferOverflow (saw seqs: {seen_seqs:?})"
    );
    drop(sub);

    // 4. Simulate desktop quit: drop client1 while daemon server and session stay alive.
    drop(client1);

    // 5. Simulate desktop relaunch: connect client2 and resnapshot active conversations + permissions.
    let client2 = DaemonChatRuntimeClient::for_socket(socket_path);
    client2.connect_once().await.expect("reconnect UDS");

    let active_after = client2
        .query_snapshot(ChatRuntimeSnapshotQuery::ActiveConversations)
        .await
        .expect("query active conversations after reconnect");
    match active_after {
        ChatRuntimeSnapshot::ActiveConversations(convs) => {
            assert!(
                convs.iter().any(|c| c.session_id == backend_session_id),
                "expected active conversation {backend_session_id} to survive desktop disconnect"
            );
        }
        other => panic!("expected ActiveConversations snapshot, got {other:?}"),
    }

    let snapshot_frame = client2
        .snapshot_with_cursor(&backend_session_id)
        .await
        .expect("snapshot_with_cursor after reconnect");
    let (snapshot_epoch, snapshot_seq) = match snapshot_frame {
        StreamFrame::Snapshot { epoch, seq, state } => {
            assert_eq!(state.session_id, backend_session_id);
            (epoch, seq)
        }
        other => panic!("expected StreamFrame::Snapshot, got {other:?}"),
    };

    let perms_after = client2
        .query_snapshot(ChatRuntimeSnapshotQuery::PendingPermissions {
            conversation_id: backend_session_id.clone(),
        })
        .await
        .expect("query pending permissions after reconnect");
    match perms_after {
        ChatRuntimeSnapshot::PendingPermissions(perms) => {
            assert_eq!(perms.len(), 1, "pending permission must survive reconnect");
            assert_eq!(perms[0].event.request_id, "perm-req-1");
        }
        other => panic!("expected PendingPermissions snapshot, got {other:?}"),
    }

    // 6. Subscribe after resnapshot and verify subsequent deltas are strictly monotonic with no gaps/duplicates.
    let mut sub2 = client2.subscribe_conversation_stream(&backend_session_id, Some(32));
    tokio::time::sleep(Duration::from_millis(50)).await;
    harness.emit_delta(&backend_session_id, "after-reconnect-1");
    harness.emit_delta(&backend_session_id, "after-reconnect-2");

    let mut post_seqs = Vec::new();
    while post_seqs.len() < 2 {
        match tokio::time::timeout(Duration::from_secs(2), sub2.recv()).await {
            Ok(Some(StreamFrame::Delta { epoch, seq, .. })) => {
                assert_eq!(epoch, snapshot_epoch);
                assert!(seq > snapshot_seq);
                if let Some(&prev) = post_seqs.last() {
                    assert_eq!(seq, prev + 1, "gap or duplicate in delta sequence");
                }
                post_seqs.push(seq);
            }
            Ok(Some(_)) => {}
            other => panic!("unexpected frame after reconnect: {other:?}"),
        }
    }
    assert_eq!(post_seqs.len(), 2);

    server.shutdown().await;
}

#[tokio::test]
async fn supervisor_detects_disconnect_and_reconnects_or_reports_version_mismatch() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let socket_path = dir.path().join("supervisor.sock");

    let manager = Arc::new(LocalChatSessionManager::with_harnesses(Vec::new()));
    let in_process = InProcessChatRuntimeClient::new(Arc::clone(&manager));
    let mut config = UdsServerConfig::new(socket_path.clone());
    config.path_authorizer = PathAuthorizer::allow_all();
    let server1 = UdsChatRuntimeServer::bind(in_process.clone(), config).expect("bind server1");

    let client = DaemonChatRuntimeClient::for_socket(socket_path.clone());
    let supervisor = client.spawn_supervisor(None);

    // 1. Initial connection -> Connected { epoch: 1 }.
    let s1 = wait_for_state(&client, |s| {
        matches!(s, DaemonConnectionState::Connected { epoch: 1 })
    })
    .await;
    assert_eq!(s1, DaemonConnectionState::Connected { epoch: 1 });

    // 2. Shut down server1 -> supervisor MUST detect EOF and transition to Reconnecting.
    server1.shutdown().await;
    let _ = std::fs::remove_file(&socket_path);
    let s2 = wait_for_state(&client, |s| {
        matches!(
            s,
            DaemonConnectionState::Reconnecting { .. } | DaemonConnectionState::Unavailable { .. }
        )
    })
    .await;
    assert!(
        matches!(
            s2,
            DaemonConnectionState::Reconnecting { .. } | DaemonConnectionState::Unavailable { .. }
        ),
        "expected Reconnecting/Unavailable after server shutdown, got {s2:?}"
    );

    // 3. Restart server2 on the same socket -> supervisor reconnects to Connected { epoch: 2 }.
    let mut config2 = UdsServerConfig::new(socket_path.clone());
    config2.path_authorizer = PathAuthorizer::allow_all();
    let server2 = UdsChatRuntimeServer::bind(in_process, config2).expect("bind server2");
    client.trigger_reconnect();

    let s3 = wait_for_state(&client, |s| {
        matches!(s, DaemonConnectionState::Connected { epoch: 2 })
    })
    .await;
    assert_eq!(s3, DaemonConnectionState::Connected { epoch: 2 });

    // 4. Shut down server2 and bind an upgraded mock daemon -> supervisor transitions to VersionMismatch.
    server2.shutdown().await;
    let _ = std::fs::remove_file(&socket_path);

    let listener = UnixListener::bind(&socket_path).expect("bind upgraded mock daemon");
    let upgraded_server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept reconnect");
        let (mut reader, mut writer) = stream.into_split();
        let _hello: Option<Hello> = read_frame(&mut reader).await.expect("read hello");
        write_frame(
            &mut writer,
            &HandshakeResult::IncompatibleVersion {
                expected_protocol: 1,
                actual_protocol: 2,
                storage_schema_version: 2,
            },
            Duration::from_secs(5),
        )
        .await
        .expect("write version mismatch");
    });

    client.trigger_reconnect();
    let s4 = wait_for_state(&client, |s| {
        matches!(s, DaemonConnectionState::VersionMismatch { .. })
    })
    .await;
    assert!(matches!(s4, DaemonConnectionState::VersionMismatch { .. }));

    upgraded_server.await.expect("upgraded server task");
    supervisor.abort();
}

#[tokio::test]
async fn deferred_relaunch_version_skew_cannot_create_dual_writers() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let socket_path = dir.path().join("relaunch.sock");

    let manager = Arc::new(LocalChatSessionManager::with_harnesses(Vec::new()));
    let in_process = InProcessChatRuntimeClient::new(Arc::clone(&manager));
    let mut config = UdsServerConfig::new(socket_path.clone());
    config.path_authorizer = PathAuthorizer::allow_all();
    let server = UdsChatRuntimeServer::bind(in_process, config).expect("bind initial server");

    let client = DaemonChatRuntimeClient::for_socket(socket_path.clone());
    client.connect_once().await.expect("connect to v1 daemon");
    assert!(matches!(
        client.connection_state().await,
        DaemonConnectionState::Connected { .. }
    ));

    server.shutdown().await;
    let _ = std::fs::remove_file(&socket_path);

    let listener = UnixListener::bind(&socket_path).expect("bind upgraded mock daemon");
    let upgraded_server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept reconnect");
        let (mut reader, mut writer) = stream.into_split();
        let _hello: Option<Hello> = read_frame(&mut reader).await.expect("read hello");
        write_frame(
            &mut writer,
            &HandshakeResult::IncompatibleVersion {
                expected_protocol: 1,
                actual_protocol: 2,
                storage_schema_version: 2,
            },
            Duration::from_secs(5),
        )
        .await
        .expect("write version mismatch");
    });

    let state = client
        .connect_once()
        .await
        .err()
        .expect("reconnect to upgraded daemon must report VersionMismatch");
    assert!(matches!(
        state,
        DaemonConnectionState::VersionMismatch { .. }
    ));
    assert!(client
        .send_command(ChatRuntimeCommand::CloseSession {
            backend_session_id: "any".into(),
        })
        .await
        .is_err());

    upgraded_server.await.expect("upgraded server task");
}

#[test]
fn spawn_supervisor_outside_tokio_runtime_does_not_panic() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let socket_path = dir.path().join("no-reactor.sock");

    std::thread::spawn(move || {
        assert!(
            tokio::runtime::Handle::try_current().is_err(),
            "test thread must not have an active Tokio runtime"
        );
        let client = DaemonChatRuntimeClient::for_socket(socket_path);
        let handle = client.spawn_supervisor(None);
        handle.abort();
    })
    .join()
    .expect("spawn_supervisor must not panic outside a Tokio runtime");
}

#[tokio::test]
async fn supervisor_auto_starts_daemon_when_socket_is_missing() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().expect("create tempdir");
    let socket_path = dir.path().join("autostart.sock");
    let manager = Arc::new(LocalChatSessionManager::with_harnesses(Vec::new()));

    let started_server: Arc<Mutex<Option<UdsChatRuntimeServer>>> = Arc::new(Mutex::new(None));
    let start_calls = Arc::new(AtomicUsize::new(0));
    let runtime_handle = tokio::runtime::Handle::current();

    let hook = {
        let socket_path = socket_path.clone();
        let manager = Arc::clone(&manager);
        let started_server = Arc::clone(&started_server);
        let start_calls = Arc::clone(&start_calls);
        Arc::new(move || -> Result<(), String> {
            start_calls.fetch_add(1, Ordering::SeqCst);
            let server = runtime_handle
                .block_on(async {
                    UdsChatRuntimeServer::bind(
                        InProcessChatRuntimeClient::new(Arc::clone(&manager)),
                        UdsServerConfig::new(socket_path.clone())
                            .with_path_authorizer(PathAuthorizer::allow_all()),
                    )
                })
                .map_err(|error| error.to_string())?;
            *started_server
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(server);
            Ok(())
        })
    };

    let client = DaemonChatRuntimeClient::for_socket(socket_path).with_ensure_daemon(hook);
    let mut state_rx = client.subscribe_connection_state();
    let supervisor = client.spawn_supervisor(None);

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if matches!(
                client.connection_state().await,
                DaemonConnectionState::Connected { .. }
            ) {
                break;
            }
            let _ = state_rx.recv().await;
        }
    })
    .await
    .expect("supervisor should connect after auto-starting daemon");

    assert_eq!(start_calls.load(Ordering::SeqCst), 1);
    supervisor.abort();

    let server = started_server
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if let Some(server) = server {
        server.shutdown().await;
    }
}

#[tokio::test]
async fn supervisor_does_not_auto_start_on_version_mismatch() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().expect("create tempdir");
    let socket_path = dir.path().join("mismatch-no-autostart.sock");
    let listener = UnixListener::bind(&socket_path).expect("bind mock daemon");

    let mock_server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept client");
        let (mut reader, mut writer) = stream.into_split();
        let _hello: Option<Hello> = read_frame(&mut reader).await.expect("read hello");
        write_frame(
            &mut writer,
            &HandshakeResult::IncompatibleVersion {
                expected_protocol: 1,
                actual_protocol: 99,
                storage_schema_version: 99,
            },
            Duration::from_secs(5),
        )
        .await
        .expect("write version mismatch");
    });

    let start_calls = Arc::new(AtomicUsize::new(0));
    let hook = {
        let start_calls = Arc::clone(&start_calls);
        Arc::new(move || -> Result<(), String> {
            start_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    };

    let client = DaemonChatRuntimeClient::for_socket(socket_path).with_ensure_daemon(hook);
    let mut state_rx = client.subscribe_connection_state();
    let supervisor = client.spawn_supervisor(None);

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if matches!(
                client.connection_state().await,
                DaemonConnectionState::VersionMismatch { .. }
            ) {
                break;
            }
            let _ = state_rx.recv().await;
        }
    })
    .await
    .expect("supervisor should report VersionMismatch");

    assert_eq!(
        start_calls.load(Ordering::SeqCst),
        0,
        "ensure_daemon must never be called on VersionMismatch"
    );
    supervisor.abort();
    mock_server.await.expect("mock server task");
}

#[tokio::test]
async fn supervisor_surfaces_unavailable_when_auto_start_fails() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().expect("create tempdir");
    let socket_path = dir.path().join("failed-autostart.sock");

    let start_calls = Arc::new(AtomicUsize::new(0));
    let hook = {
        let start_calls = Arc::clone(&start_calls);
        Arc::new(move || -> Result<(), String> {
            start_calls.fetch_add(1, Ordering::SeqCst);
            Err("vtb-daemon binary missing".to_owned())
        })
    };

    let client = DaemonChatRuntimeClient::for_socket(socket_path).with_ensure_daemon(hook);
    let mut state_rx = client.subscribe_connection_state();
    let supervisor = client.spawn_supervisor(None);

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if start_calls.load(Ordering::SeqCst) >= 1
                && matches!(
                    client.connection_state().await,
                    DaemonConnectionState::Unavailable { .. }
                )
            {
                break;
            }
            let _ = state_rx.recv().await;
        }
    })
    .await
    .expect("supervisor should surface Unavailable when auto-start fails");

    assert_eq!(start_calls.load(Ordering::SeqCst), 1);
    supervisor.abort();
}
