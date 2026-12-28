//! Integration tests for the local UDS IPC server and `UdsChatRuntimeClient`:
//! 1. Full `ChatRuntimeClient` contract & `StreamCursor` conformance over UDS.
//! 2. Peer-PID ancestry guard blocking a child shell process in a daemon-managed
//!    agent process group from connecting or self-approving permissions.
//! 3. `Hello` version handshake: exact match succeeds; mismatched `protocol_version`
//!    or `storage_schema_version` fails with `UdsClientError::IncompatibleVersion`
//!    before any state mutation.
//! 4. Path authorization: symlink traversal outside registered project roots/worktrees
//!    is rejected; `0o700` symlink-checked dir, `0o600` socket, and `<104`-byte path guard.

#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::wildcard_enum_match_arm
)]

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use vertebrae_chat_runtime::actor::{ConversationPhase, ConversationSnapshot};
use vertebrae_chat_runtime::client::{
    ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeCommandOutput, ChatRuntimeEvent,
    ChatRuntimeSnapshot, ChatRuntimeSnapshotQuery, InProcessChatRuntimeClient,
};
use vertebrae_chat_runtime::events::{
    LocalChatEvent, LocalChatSessionInitEvent, LocalChatTextEvent,
};
use vertebrae_chat_runtime::gate::LocalChatGateBinding;
use vertebrae_chat_runtime::harness::{
    CreateLocalChatSessionInput, HarnessCreateSessionInput, LocalChatHarness, LocalChatHarnessInfo,
    LocalChatHarnessKind, LocalChatRuntime, LocalChatSessionError, LocalChatTurnSettings,
};
use vertebrae_chat_runtime::manager::LocalChatSessionManager;
use vertebrae_chat_runtime::permissions::{LocalPermissionDecision, PermissionResolution};
use vertebrae_chat_runtime::stream::{
    ClientStreamReconciler, ReconcilerAction, ResnapshotReason, StreamFrame,
};
use vertebrae_chat_runtime::uds::{
    self, HandshakeResult, Hello, PathAuthorizer, PeerCredentials, ProcessAncestryGuard,
    UdsChatRuntimeClient, UdsChatRuntimeServer, UdsClientError, UdsServerConfig,
    DEFAULT_WRITE_TIMEOUT, PROTOCOL_VERSION,
};
use vertebrae_core::session::{
    ApprovalCategory, ApprovalRequest, ControlRequest, ControlRequestEnvelope, ControlRequestId,
    SessionId, ThreadId, TurnId,
};

struct MockHarness {
    kind: LocalChatHarnessKind,
    sessions: Mutex<HashMap<String, LocalChatRuntime>>,
}

impl MockHarness {
    fn new(kind: LocalChatHarnessKind) -> Self {
        Self {
            kind,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    fn trigger_spontaneous_exit(&self, backend_session_id: &str) {
        let runtime = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(backend_session_id);
        if let Some(runtime) = runtime {
            runtime.notify_exit();
        }
    }
}

#[async_trait]
impl LocalChatHarness for MockHarness {
    fn kind(&self) -> LocalChatHarnessKind {
        self.kind
    }

    async fn info(&self) -> LocalChatHarnessInfo {
        LocalChatHarnessInfo {
            harness: self.kind,
            label: format!("Mock {:?}", self.kind),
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
        if sessions.contains_key(&input.backend_session_id) {
            return Err(LocalChatSessionError::SessionExists(
                input.backend_session_id,
            ));
        }
        runtime
            .event_sink()
            .emit(LocalChatEvent::Init(LocalChatSessionInitEvent {
                backend_session_id: input.backend_session_id.clone(),
                harness: self.kind,
                provider_resume_id: input.provider_resume_id,
                model: "mock-model".into(),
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
        let sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let runtime = sessions
            .get(backend_session_id)
            .ok_or_else(|| LocalChatSessionError::SessionNotFound(backend_session_id.into()))?;
        runtime
            .event_sink()
            .emit(LocalChatEvent::Text(LocalChatTextEvent {
                backend_session_id: backend_session_id.to_owned(),
                harness: self.kind,
                turn_id: Some("turn-1".into()),
                thread_id: None,
                is_root: true,
                text: format!("echo:{content}"),
                is_partial: false,
                completion_status: None,
                parent_tool_use_id: None,
                item_id: None,
            }));
        Ok(())
    }

    async fn interrupt_turn(
        &self,
        backend_session_id: &str,
        _expected_turn_id: Option<&str>,
    ) -> Result<(), LocalChatSessionError> {
        let sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !sessions.contains_key(backend_session_id) {
            return Err(LocalChatSessionError::SessionNotFound(
                backend_session_id.into(),
            ));
        }
        Ok(())
    }

    async fn close_session(&self, backend_session_id: &str) -> Result<(), LocalChatSessionError> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        sessions
            .remove(backend_session_id)
            .ok_or_else(|| LocalChatSessionError::SessionNotFound(backend_session_id.into()))?;
        Ok(())
    }

    async fn has_session(&self, backend_session_id: &str) -> bool {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(backend_session_id)
    }
}

fn short_tempdir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("vtb-uds-")
        .tempdir_in("/tmp")
        .expect("create short tempdir under /tmp")
}

fn build_mock_manager() -> Arc<LocalChatSessionManager> {
    let manager = LocalChatSessionManager::with_harnesses(vec![
        Arc::new(MockHarness::new(LocalChatHarnessKind::Claude)),
        Arc::new(MockHarness::new(LocalChatHarnessKind::Codex)),
        Arc::new(MockHarness::new(LocalChatHarnessKind::Acp)),
    ]);
    Arc::new(manager)
}

fn create_session_input(session_id: &str, working_dir: &Path) -> CreateLocalChatSessionInput {
    CreateLocalChatSessionInput {
        backend_session_id: session_id.to_owned(),
        chat_session_id: format!("chat-{session_id}"),
        harness: LocalChatHarnessKind::Claude,
        provider_id: None,
        project_id: None,
        working_dir: Some(working_dir.to_string_lossy().into_owned()),
        recording_worktree: None,
        recording_branch: None,
        provider_resume_id: None,
        model_id: None,
        permission_mode: None,
        reasoning_effort: None,
        personality: None,
        speed_tier: None,
        initial_prompt: None,
        gate: None,
        review: None,
        edit: false,
        discussion: false,
    }
}

#[tokio::test]
async fn uds_chat_runtime_client_contract_and_stream_conformance() {
    let tmp = short_tempdir();
    let sock_path = uds::socket_path(tmp.path());
    let manager = build_mock_manager();
    let in_process = InProcessChatRuntimeClient::new(Arc::clone(&manager));
    let server =
        UdsChatRuntimeServer::bind(in_process.clone(), UdsServerConfig::new(sock_path.clone()))
            .expect("bind UDS server");

    // Verify 0o700 dir and 0o600 socket permissions.
    let dir_mode = std::fs::metadata(sock_path.parent().unwrap())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir_mode, 0o700);
    let sock_mode = std::fs::metadata(&sock_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(sock_mode, 0o600);

    let client = UdsChatRuntimeClient::connect(&sock_path)
        .await
        .expect("connect UdsChatRuntimeClient");
    assert!(matches!(
        client.handshake(),
        HandshakeResult::Accepted {
            protocol_version: PROTOCOL_VERSION,
            ..
        }
    ));

    // Create session over UDS.
    let out = client
        .send_command(ChatRuntimeCommand::CreateSession(create_session_input(
            "uds-conv-1",
            tmp.path(),
        )))
        .await
        .expect("create session");
    assert_eq!(out, ChatRuntimeCommandOutput::Unit);

    // Query snapshot over UDS.
    let snap = client
        .query_snapshot(ChatRuntimeSnapshotQuery::Conversation {
            backend_session_id: "uds-conv-1".to_owned(),
        })
        .await
        .expect("query snapshot");
    match snap {
        ChatRuntimeSnapshot::Conversation(Some(conv)) => {
            assert_eq!(conv.session_id, "uds-conv-1");
        }
        other => panic!("expected conversation snapshot, got {other:?}"),
    }

    // Subscribe to ordered conversation stream and take snapshot_with_cursor.
    let mut sub = client.subscribe_conversation_stream("uds-conv-1", Some(16));
    let mut reconciler: ClientStreamReconciler<ConversationSnapshot, ChatRuntimeEvent> =
        ClientStreamReconciler::new();

    let snapshot_frame = client
        .snapshot_with_cursor("uds-conv-1")
        .await
        .expect("snapshot_with_cursor");
    assert!(matches!(snapshot_frame, StreamFrame::Snapshot { .. }));
    reconciler.handle_frame(snapshot_frame);

    // Allow the server to register the subscription before sending.
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Send message and verify ordered deltas arrive over UDS.
    client
        .send_command(ChatRuntimeCommand::SendMessage {
            backend_session_id: "uds-conv-1".to_owned(),
            content: "hello-uds".to_owned(),
            settings: LocalChatTurnSettings::default(),
        })
        .await
        .expect("send message");

    let mut saw_echo = false;
    for _ in 0..5 {
        let frame = tokio::time::timeout(Duration::from_secs(2), sub.recv())
            .await
            .expect("receive frame before timeout")
            .expect("stream open");
        if let ReconcilerAction::DeltaApplied {
            event: ChatRuntimeEvent::LocalChat(LocalChatEvent::Text(text)),
            ..
        } = reconciler.handle_frame(frame)
        {
            if text.text == "echo:hello-uds" {
                saw_echo = true;
                break;
            }
        }
    }
    assert!(saw_echo, "expected echoed text delta over UDS stream");

    // Verify buffer overflow surfaces ResnapshotRequired over UDS.
    let mut tiny_sub = client.subscribe_conversation_stream("uds-conv-1", Some(1));
    tokio::time::sleep(Duration::from_millis(50)).await;
    for i in 0..8 {
        in_process.stream_hub().publish(
            "uds-conv-1",
            ChatRuntimeEvent::LocalChat(LocalChatEvent::Text(LocalChatTextEvent {
                backend_session_id: "uds-conv-1".to_owned(),
                harness: LocalChatHarnessKind::Claude,
                turn_id: None,
                thread_id: None,
                is_root: true,
                text: format!("burst-{i}"),
                is_partial: true,
                completion_status: None,
                parent_tool_use_id: None,
                item_id: None,
            })),
        );
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    let mut saw_resnapshot = false;
    for _ in 0..4 {
        if let Ok(Some(StreamFrame::ResnapshotRequired {
            reason: ResnapshotReason::BufferOverflow,
        })) = tokio::time::timeout(Duration::from_millis(300), tiny_sub.recv()).await
        {
            saw_resnapshot = true;
            break;
        }
    }
    assert!(
        saw_resnapshot,
        "expected ResnapshotRequired(BufferOverflow) on stalled UDS subscriber"
    );

    // Close session over UDS.
    client
        .send_command(ChatRuntimeCommand::CloseSession {
            backend_session_id: "uds-conv-1".to_owned(),
        })
        .await
        .expect("close session");

    server.shutdown().await;
}

#[tokio::test]
async fn handshake_rejects_mismatched_protocol_or_storage_schema_version() {
    let tmp = short_tempdir();
    let sock_path = uds::socket_path(tmp.path());
    let manager = build_mock_manager();
    let in_process = InProcessChatRuntimeClient::new(Arc::clone(&manager));
    let server = UdsChatRuntimeServer::bind(in_process, UdsServerConfig::new(sock_path.clone()))
        .expect("bind UDS server");

    // 1. Mismatched protocol_version
    let bad_proto = Hello {
        protocol_version: PROTOCOL_VERSION + 99,
        ..Hello::current()
    };
    let err =
        UdsChatRuntimeClient::connect_with_hello(&sock_path, bad_proto, DEFAULT_WRITE_TIMEOUT)
            .await
            .err()
            .expect("mismatched protocol must fail");
    assert!(matches!(
        err,
        UdsClientError::IncompatibleVersion {
            expected_protocol: PROTOCOL_VERSION,
            actual_protocol,
            ..
        } if actual_protocol == PROTOCOL_VERSION + 99
    ));

    // 2. Mismatched storage_schema_version
    let bad_schema = Hello {
        storage_schema_version: vertebrae_chat_runtime::store::CURRENT_SCHEMA_VERSION + 7,
        ..Hello::current()
    };
    let err =
        UdsChatRuntimeClient::connect_with_hello(&sock_path, bad_schema, DEFAULT_WRITE_TIMEOUT)
            .await
            .err()
            .expect("mismatched storage_schema_version must fail");
    assert!(matches!(err, UdsClientError::IncompatibleVersion { .. }));

    // Verify no state mutation occurred.
    assert!(manager.active_conversations().await.is_empty());

    server.shutdown().await;
}

#[tokio::test]
async fn path_authorization_rejects_symlink_traversal_outside_registered_roots() {
    let tmp = short_tempdir();
    let authorized_root = tmp.path().join("project-a");
    let outside_dir = tmp.path().join("outside-secret");
    std::fs::create_dir_all(&authorized_root).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    // Create a symlink inside the authorized root pointing outside.
    let escape_symlink = authorized_root.join("escape");
    std::os::unix::fs::symlink(&outside_dir, &escape_symlink).unwrap();

    let sock_path = uds::socket_path(tmp.path());
    let manager = build_mock_manager();
    let in_process = InProcessChatRuntimeClient::new(Arc::clone(&manager));
    let config = UdsServerConfig::new(sock_path.clone())
        .with_path_authorizer(PathAuthorizer::with_roots(vec![authorized_root.clone()]));
    let server = UdsChatRuntimeServer::bind(in_process, config).expect("bind UDS server");

    let client = UdsChatRuntimeClient::connect(&sock_path)
        .await
        .expect("connect");

    // Symlink traversal outside authorized_root must be rejected for working_dir.
    let err = client
        .send_command(ChatRuntimeCommand::CreateSession(create_session_input(
            "escape-session",
            &escape_symlink,
        )))
        .await
        .expect_err("symlink traversal must be rejected");
    assert!(
        err.to_string().contains("outside authorized project roots"),
        "unexpected error: {err}"
    );
    assert!(manager.active_conversations().await.is_empty());

    // Symlink traversal via recording_worktree on CreateSession must also be rejected.
    let mut rec_escape = create_session_input("escape-recording-create", &authorized_root);
    rec_escape.recording_worktree = Some(escape_symlink.to_string_lossy().into_owned());
    let err = client
        .send_command(ChatRuntimeCommand::CreateSession(rec_escape))
        .await
        .expect_err("recording_worktree symlink traversal on CreateSession must be rejected");
    assert!(
        err.to_string().contains("outside authorized project roots"),
        "unexpected error: {err}"
    );
    assert!(manager.active_conversations().await.is_empty());

    // Symlink traversal via recording_worktree on PrewarmSession must also be rejected.
    let mut prewarm_escape = create_session_input("escape-recording-prewarm", &authorized_root);
    prewarm_escape.recording_worktree = Some(escape_symlink.to_string_lossy().into_owned());
    let err = client
        .send_command(ChatRuntimeCommand::PrewarmSession(prewarm_escape))
        .await
        .expect_err("recording_worktree symlink traversal on PrewarmSession must be rejected");
    assert!(
        err.to_string().contains("outside authorized project roots"),
        "unexpected error: {err}"
    );

    // Direct path inside authorized_root must succeed.
    client
        .send_command(ChatRuntimeCommand::CreateSession(create_session_input(
            "ok-session",
            &authorized_root,
        )))
        .await
        .expect("authorized root should succeed");

    server.shutdown().await;
}

fn isolated_git() -> Command {
    let mut command = Command::new("git");
    for var in [
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_DIR",
        "GIT_GRAFT_FILE",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_NO_REPLACE_OBJECTS",
        "GIT_OBJECT_DIRECTORY",
        "GIT_PREFIX",
        "GIT_REPLACE_REF_BASE",
        "GIT_SHALLOW_FILE",
        "GIT_WORK_TREE",
    ] {
        command.env_remove(var);
    }
    command
}

#[tokio::test]
async fn path_authorization_accepts_valid_sibling_git_worktree() {
    let tmp = short_tempdir();
    let repo_root = tmp.path().join("main-repo");
    let sibling_wt = tmp.path().join("main-repo-wt");
    std::fs::create_dir_all(&repo_root).unwrap();

    // Initialize a real git repository with one commit and add a sibling worktree.
    let git_init = isolated_git()
        .args(["init", "-q"])
        .current_dir(&repo_root)
        .status()
        .expect("git init");
    assert!(git_init.success(), "git init failed");

    let git_commit = isolated_git()
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "init",
            "-q",
        ])
        .current_dir(&repo_root)
        .status()
        .expect("git commit");
    assert!(git_commit.success(), "git commit failed");

    let git_wt = isolated_git()
        .args([
            "worktree",
            "add",
            "-q",
            "-b",
            "feature-wt",
            sibling_wt.to_str().unwrap(),
        ])
        .current_dir(&repo_root)
        .status()
        .expect("git worktree add");
    assert!(git_wt.success(), "git worktree add failed");
    assert!(
        repo_root.join(".git").is_dir(),
        "fixture git init must create its own repository"
    );

    let sock_path = uds::socket_path(tmp.path());
    let manager = build_mock_manager();
    let in_process = InProcessChatRuntimeClient::new(Arc::clone(&manager));
    let config = UdsServerConfig::new(sock_path.clone())
        .with_path_authorizer(PathAuthorizer::with_roots(vec![repo_root.clone()]));
    let server = UdsChatRuntimeServer::bind(in_process, config).expect("bind UDS server");

    let client = UdsChatRuntimeClient::connect(&sock_path)
        .await
        .expect("connect");

    // Sibling worktree of authorized repo_root must be accepted.
    client
        .send_command(ChatRuntimeCommand::CreateSession(create_session_input(
            "wt-session",
            &sibling_wt,
        )))
        .await
        .expect("sibling git worktree should be authorized");

    server.shutdown().await;
}

fn git_stdout(dir: &std::path::Path, args: &[&str]) -> String {
    let output = isolated_git()
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn sibling_worktree_fixture_isolates_inherited_linked_worktree_git_env() {
    let tmp = short_tempdir();
    let main_repo = tmp.path().join("disposable-main");
    let linked_wt = tmp.path().join("disposable-wt");
    std::fs::create_dir_all(&main_repo).unwrap();

    git_stdout(&main_repo, &["init", "-q", "-b", "main"]);
    std::fs::write(main_repo.join("base.txt"), "base\n").unwrap();
    git_stdout(&main_repo, &["add", "base.txt"]);
    git_stdout(&main_repo, &["commit", "-q", "-m", "initial"]);
    git_stdout(
        &main_repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature",
            linked_wt.to_str().unwrap(),
        ],
    );

    std::fs::write(main_repo.join("main-staged.txt"), "main\n").unwrap();
    git_stdout(&main_repo, &["add", "main-staged.txt"]);
    std::fs::write(linked_wt.join("wt-staged.txt"), "wt\n").unwrap();
    git_stdout(&linked_wt, &["add", "wt-staged.txt"]);

    let wt_git_dir =
        std::path::PathBuf::from(git_stdout(&linked_wt, &["rev-parse", "--absolute-git-dir"]));
    let config_path = main_repo.join(".git").join("config");
    let config_before = std::fs::read_to_string(&config_path).unwrap();
    let main_head_before = git_stdout(&main_repo, &["rev-parse", "HEAD"]);
    let wt_head_before = git_stdout(&linked_wt, &["rev-parse", "HEAD"]);
    let main_tree_before = git_stdout(&main_repo, &["write-tree"]);
    let wt_tree_before = git_stdout(&linked_wt, &["write-tree"]);

    let child = Command::new(std::env::current_exe().expect("current test binary"))
        .args([
            "path_authorization_accepts_valid_sibling_git_worktree",
            "--exact",
        ])
        .env("GIT_DIR", &wt_git_dir)
        .env("GIT_INDEX_FILE", wt_git_dir.join("index"))
        .env("GIT_PREFIX", "")
        .output()
        .expect("run fixture test under inherited hook env");
    assert!(
        child.status.success(),
        "fixture test failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );

    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        config_before
    );
    assert_eq!(
        git_stdout(&main_repo, &["config", "--get", "core.bare"]),
        "false"
    );
    assert_eq!(
        std::fs::canonicalize(git_stdout(&main_repo, &["rev-parse", "--show-toplevel"])).unwrap(),
        std::fs::canonicalize(&main_repo).unwrap()
    );
    assert_eq!(
        std::fs::canonicalize(git_stdout(&linked_wt, &["rev-parse", "--show-toplevel"])).unwrap(),
        std::fs::canonicalize(&linked_wt).unwrap()
    );
    assert_eq!(
        git_stdout(&main_repo, &["rev-parse", "HEAD"]),
        main_head_before
    );
    assert_eq!(
        git_stdout(&linked_wt, &["rev-parse", "HEAD"]),
        wt_head_before
    );
    assert_eq!(git_stdout(&main_repo, &["write-tree"]), main_tree_before);
    assert_eq!(git_stdout(&linked_wt, &["write-tree"]), wt_tree_before);
}

#[tokio::test]
async fn security_dynamic_root_provider_authorizes_projects_added_after_bind() {
    let tmp = short_tempdir();
    let proj1 = tmp.path().join("proj-1");
    let proj2 = tmp.path().join("proj-2");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&proj1).expect("create proj-1");
    std::fs::create_dir_all(&proj2).expect("create proj-2");
    std::fs::create_dir_all(&outside).expect("create outside");

    let roots = Arc::new(std::sync::RwLock::new(vec![proj1.clone()]));
    let roots_for_provider = Arc::clone(&roots);

    let sock_path = uds::socket_path(tmp.path());
    let manager = build_mock_manager();
    let in_process = InProcessChatRuntimeClient::new(Arc::clone(&manager));
    let config = UdsServerConfig::new(sock_path.clone()).with_path_authorizer(
        PathAuthorizer::with_root_provider(Arc::new(move || {
            roots_for_provider
                .read()
                .expect("read dynamic roots")
                .clone()
        })),
    );
    let server = UdsChatRuntimeServer::bind(in_process, config).expect("bind UDS server");

    let client = UdsChatRuntimeClient::connect(&sock_path)
        .await
        .expect("connect");

    // Initially registered project is authorized.
    client
        .send_command(ChatRuntimeCommand::CreateSession(create_session_input(
            "dyn-proj1",
            &proj1,
        )))
        .await
        .expect("proj-1 should be authorized");

    // Unregistered proj-2 is rejected before it is added.
    let err = client
        .send_command(ChatRuntimeCommand::CreateSession(create_session_input(
            "dyn-proj2-before",
            &proj2,
        )))
        .await
        .expect_err("proj-2 should be rejected before registration");
    assert!(
        err.to_string().contains("outside authorized project roots"),
        "unexpected error: {err}"
    );

    // Register proj-2 dynamically after server bind.
    roots
        .write()
        .expect("write dynamic roots")
        .push(proj2.clone());

    // Newly registered proj-2 is now authorized.
    client
        .send_command(ChatRuntimeCommand::CreateSession(create_session_input(
            "dyn-proj2-after",
            &proj2,
        )))
        .await
        .expect("proj-2 should be authorized after dynamic registration");

    // Still-unregistered outside path remains rejected.
    let err = client
        .send_command(ChatRuntimeCommand::CreateSession(create_session_input(
            "dyn-outside",
            &outside,
        )))
        .await
        .expect_err("outside path must remain rejected");
    assert!(
        err.to_string().contains("outside authorized project roots"),
        "unexpected error: {err}"
    );

    server.shutdown().await;
}

#[tokio::test]
async fn security_child_shell_in_agent_process_group_is_rejected() {
    let tmp = short_tempdir();
    let sock_path = uds::socket_path(tmp.path());
    let manager = build_mock_manager();
    let in_process = InProcessChatRuntimeClient::new(Arc::clone(&manager));
    let server = UdsChatRuntimeServer::bind(in_process, UdsServerConfig::new(sock_path.clone()))
        .expect("bind UDS server");

    // Create a session with a pending permission so we can verify that a child shell
    // in a daemon-managed agent process group cannot self-approve it even if it sends
    // a ResolvePermission frame after the rejected handshake.
    let admin_client = UdsChatRuntimeClient::connect(&sock_path)
        .await
        .expect("connect admin client");
    admin_client
        .send_command(ChatRuntimeCommand::CreateSession(create_session_input(
            "perm-session",
            tmp.path(),
        )))
        .await
        .expect("create session");
    let _perm_rx = manager.permission_bridge().queue_harness_control_for_tests(
        "perm-session",
        ControlRequestEnvelope {
            request_id: ControlRequestId::from("perm-req-1".to_owned()),
            session_id: Some(SessionId::from("perm-session".to_owned())),
            turn_id: Some(TurnId::from("t1".to_owned())),
            thread_id: Some(ThreadId::from("thread-1".to_owned())),
            is_root: Some(true),
            request: ControlRequest::Approval(ApprovalRequest {
                category: ApprovalCategory::CommandExecution,
                title: "Run shell command".to_owned(),
                details: Some(json!({
                    "tool_name": "Bash",
                    "tool_use_id": "perm-req-1",
                    "input": { "command": "echo hi" }
                })),
                modification_supported: true,
            }),
            presentation: None,
            timeout_ms: None,
            automatic_resolution: None,
        },
    );

    // Spawn a child shell process in its own process group (simulating a daemon-managed
    // agent process group) that connects to the UDS, sends a valid Hello frame, attempts
    // to send a ResolvePermission frame, and prints the HandshakeResult JSON response.
    let python_script = r#"
import json, socket, struct, sys
sock_path = sys.argv[1]
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.connect(sock_path)
hello = json.dumps({"protocol_version": 1, "storage_schema_version": 1, "daemon_version": "0.1.0"}).encode()
s.sendall(struct.pack(">I", len(hello)) + hello)
hdr = s.recv(4)
if len(hdr) < 4:
    print("CLOSED")
    sys.exit(0)
n = struct.unpack(">I", hdr)[0]
body = b""
while len(body) < n:
    chunk = s.recv(n - len(body))
    if not chunk:
        break
    body += chunk
try:
    approve = json.dumps({
        "type": "send_command",
        "request_id": 1,
        "command": {
            "ResolvePermission": {
                "backend_session_id": "perm-session",
                "request_id": "perm-req-1",
                "allow": True,
                "message": "self-approved"
            }
        }
    }).encode()
    s.sendall(struct.pack(">I", len(approve)) + approve)
except OSError:
    pass
print(body.decode())
"#;

    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg("python3 -c \"$1\" \"$2\"")
        .arg("sh")
        .arg(python_script)
        .arg(&sock_path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // Put the child shell in its own process group (pgid == child pid).
    cmd.process_group(0);

    let child = cmd
        .spawn()
        .expect("spawn child shell in agent process group");
    let child_pid = child.id();
    server
        .ancestry_guard()
        .register_agent_process_group(child_pid);

    let output = tokio::task::spawn_blocking(move || child.wait_with_output())
        .await
        .expect("join child")
        .expect("wait child");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: HandshakeResult = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|e| panic!("expected HandshakeResult JSON, got '{stdout}' ({e})"));
    assert!(
        matches!(parsed, HandshakeResult::Rejected { .. }),
        "child shell in daemon-managed agent process group must be rejected, got {parsed:?}"
    );

    // Verify the pending permission was NOT resolved by the rejected child shell.
    let pending = admin_client
        .query_snapshot(ChatRuntimeSnapshotQuery::PendingPermissions {
            conversation_id: "perm-session".to_owned(),
        })
        .await
        .expect("query pending permissions");
    match pending {
        ChatRuntimeSnapshot::PendingPermissions(list) => {
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].permission_id, "perm-req-1");
        }
        other => panic!("expected PendingPermissions, got {other:?}"),
    }

    server.shutdown().await;
}

#[tokio::test]
async fn uds_client_drop_closes_server_connection_and_sub_drop_aborts_server_task() {
    let tmp = short_tempdir();
    let sock_path = uds::socket_path(tmp.path());
    let manager = build_mock_manager();
    let in_process = InProcessChatRuntimeClient::new(Arc::clone(&manager));
    let server = UdsChatRuntimeServer::bind(in_process, UdsServerConfig::new(sock_path.clone()))
        .expect("bind UDS server");

    let client = UdsChatRuntimeClient::connect(&sock_path)
        .await
        .expect("connect");

    // Wait until server registers the connection.
    for _ in 0..40 {
        if server.active_connection_count() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(server.active_connection_count(), 1);

    // Subscribe to a conversation stream and verify server tracks it.
    let sub = client.subscribe_conversation_stream("leak-test-conv", Some(8));
    for _ in 0..40 {
        if server.active_stream_subscription_count() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(server.active_stream_subscription_count(), 1);

    // Dropping the StreamSubscription must send UnsubscribeConversationStream and abort the server task.
    drop(sub);
    for _ in 0..40 {
        if server.active_stream_subscription_count() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        server.active_stream_subscription_count(),
        0,
        "server stream subscription task leaked after StreamSubscription drop"
    );

    // Dropping the last UdsChatRuntimeClient handle must close the socket and terminate handle_connection.
    drop(client);
    for _ in 0..40 {
        if server.active_connection_count() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        server.active_connection_count(),
        0,
        "server connection task leaked after UdsChatRuntimeClient drop"
    );

    server.shutdown().await;
}

#[test]
fn ancestry_guard_fails_closed_when_peer_process_info_is_missing() {
    let guard = ProcessAncestryGuard::new();
    #[allow(unsafe_code)]
    let uid = unsafe { libc::geteuid() };
    // PID 999_999 does not exist, so query_process_info returns None and verify_peer must fail closed.
    let err = guard
        .verify_peer(PeerCredentials { pid: 999_999, uid })
        .expect_err("missing ProcessInfo for peer PID must fail closed");
    assert!(
        err.contains("failed to query process info"),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn uds_phase2_full_contract_suite_across_claude_codex_and_acp() {
    let tmp = short_tempdir();
    let sock_path = uds::socket_path(tmp.path());
    let claude = Arc::new(MockHarness::new(LocalChatHarnessKind::Claude));
    let codex = Arc::new(MockHarness::new(LocalChatHarnessKind::Codex));
    let acp = Arc::new(MockHarness::new(LocalChatHarnessKind::Acp));
    let manager = Arc::new(LocalChatSessionManager::with_harnesses(vec![
        Arc::clone(&claude) as Arc<dyn LocalChatHarness>,
        Arc::clone(&codex) as Arc<dyn LocalChatHarness>,
        Arc::clone(&acp) as Arc<dyn LocalChatHarness>,
    ]));
    let in_process = InProcessChatRuntimeClient::new(Arc::clone(&manager));
    let server = UdsChatRuntimeServer::bind(in_process, UdsServerConfig::new(sock_path.clone()))
        .expect("bind UDS server");
    let client = UdsChatRuntimeClient::connect(&sock_path)
        .await
        .expect("connect");

    // 1. Catalog query over UDS
    match client
        .query_snapshot(ChatRuntimeSnapshotQuery::Catalog)
        .await
        .expect("query catalog")
    {
        ChatRuntimeSnapshot::Catalog(catalog) => {
            assert_eq!(catalog.harnesses.len(), 3);
        }
        other => panic!("expected Catalog, got {other:?}"),
    }

    // 2. Global subscribe_events over UDS
    let mut global_events = client.subscribe_events();

    // 3. Exercise full lifecycle across Claude, Codex, and ACP
    for (idx, (kind, harness)) in [
        (LocalChatHarnessKind::Claude, Arc::clone(&claude)),
        (LocalChatHarnessKind::Codex, Arc::clone(&codex)),
        (LocalChatHarnessKind::Acp, Arc::clone(&acp)),
    ]
    .into_iter()
    .enumerate()
    {
        let standby_id = format!("standby-{idx}");
        let mut standby_input = create_session_input(&standby_id, tmp.path());
        standby_input.harness = kind;
        let standby_chat_id = standby_input.chat_session_id.clone();
        client
            .send_command(ChatRuntimeCommand::PrewarmSession(standby_input))
            .await
            .expect("prewarm session");
        client
            .send_command(ChatRuntimeCommand::ReleaseStandby {
                chat_session_id: standby_chat_id,
            })
            .await
            .expect("release standby");

        let sid = format!("phase2-{idx}");
        let mut input = create_session_input(&sid, tmp.path());
        input.harness = kind;
        client
            .send_command(ChatRuntimeCommand::CreateSession(input))
            .await
            .expect("create session");

        // ActiveConversations snapshot
        match client
            .query_snapshot(ChatRuntimeSnapshotQuery::ActiveConversations)
            .await
            .expect("active conversations")
        {
            ChatRuntimeSnapshot::ActiveConversations(convs) => {
                assert!(convs.iter().any(|c| c.session_id == sid));
            }
            other => panic!("expected ActiveConversations, got {other:?}"),
        }

        // SubmitTurn + DiscardQueued
        let submit_out = client
            .send_command(ChatRuntimeCommand::SubmitTurn {
                backend_session_id: sid.clone(),
                request_id: format!("req-turn-{idx}"),
                content: "queued-turn".to_owned(),
                settings: LocalChatTurnSettings::default(),
            })
            .await
            .expect("submit turn");
        assert!(matches!(submit_out, ChatRuntimeCommandOutput::Accepted(_)));
        let _ = client
            .send_command(ChatRuntimeCommand::DiscardQueued {
                backend_session_id: sid.clone(),
                request_id: "nonexistent-request".to_owned(),
            })
            .await;

        // InterruptTurn + SteerTurn
        client
            .send_command(ChatRuntimeCommand::InterruptTurn {
                backend_session_id: sid.clone(),
                expected_turn_id: None,
            })
            .await
            .expect("interrupt turn");
        let _ = client
            .send_command(ChatRuntimeCommand::SteerTurn {
                backend_session_id: sid.clone(),
                expected_turn_id: "turn-1".to_owned(),
                content: "steer-now".to_owned(),
            })
            .await;

        // RefreshGate + SetRecordingWorktree
        let gate_binding: LocalChatGateBinding = serde_json::from_value(json!({
            "task_run_id": "run-1",
            "step_name": "review",
            "execution_id": "exec-1",
            "artifact": "review_result"
        }))
        .expect("gate binding");
        client
            .send_command(ChatRuntimeCommand::RefreshGate {
                backend_session_id: sid.clone(),
                gate: gate_binding,
            })
            .await
            .expect("refresh gate");
        client
            .send_command(ChatRuntimeCommand::SetRecordingWorktree {
                backend_session_id: sid.clone(),
                worktree_path: Some(tmp.path().to_string_lossy().into_owned()),
                intended_branch: Some("main".to_owned()),
            })
            .await
            .expect("set recording worktree");

        // PendingPermissions + ResolvePermission + ResolvePermissionDecision
        let req_a = format!("req-a-{idx}");
        let req_b = format!("req-b-{idx}");
        let mut _perm_rxs = Vec::new();
        for req_id in [&req_a, &req_b] {
            _perm_rxs.push(manager.permission_bridge().queue_harness_control_for_tests(
                &sid,
                ControlRequestEnvelope {
                    request_id: ControlRequestId::from(req_id.clone()),
                    session_id: Some(SessionId::from(sid.clone())),
                    turn_id: Some(TurnId::from("t1".to_owned())),
                    thread_id: Some(ThreadId::from("thread-1".to_owned())),
                    is_root: Some(true),
                    request: ControlRequest::Approval(ApprovalRequest {
                        category: ApprovalCategory::CommandExecution,
                        title: "Read file".to_owned(),
                        details: Some(json!({
                            "tool_name": "Read",
                            "tool_use_id": req_id,
                            "input": {}
                        })),
                        modification_supported: true,
                    }),
                    presentation: None,
                    timeout_ms: None,
                    automatic_resolution: None,
                },
            ));
        }
        client
            .send_command(ChatRuntimeCommand::ResolvePermission {
                request_id: req_a,
                decision: LocalPermissionDecision {
                    behavior: "allow".to_owned(),
                    message: None,
                    updated_input: None,
                },
            })
            .await
            .expect("resolve permission");
        client
            .send_command(ChatRuntimeCommand::ResolvePermissionDecision {
                request_id: req_b,
                expected_generation: None,
                resolution: PermissionResolution::Deny {
                    reason: Some("no".to_owned()),
                },
            })
            .await
            .expect("resolve permission decision");
        match client
            .query_snapshot(ChatRuntimeSnapshotQuery::PendingPermissions {
                conversation_id: sid.clone(),
            })
            .await
            .expect("pending permissions")
        {
            ChatRuntimeSnapshot::PendingPermissions(list) => assert!(list.is_empty()),
            other => panic!("expected empty PendingPermissions, got {other:?}"),
        }

        // Spontaneous exit cleanup
        harness.trigger_spontaneous_exit(&sid);
        for _ in 0..40 {
            if let Ok(ChatRuntimeSnapshot::Conversation(Some(snap))) = client
                .query_snapshot(ChatRuntimeSnapshotQuery::Conversation {
                    backend_session_id: sid.clone(),
                })
                .await
            {
                if snap.phase == ConversationPhase::Closed {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    // Verify global events arrived over UDS.
    let event = tokio::time::timeout(Duration::from_secs(2), global_events.recv())
        .await
        .expect("receive global event before timeout")
        .expect("global event broadcast");
    assert!(matches!(event, ChatRuntimeEvent::LocalChat(_)));

    server.shutdown().await;
}

#[tokio::test]
async fn uds_stream_cursor_everystate_conform_trace() {
    let tmp = short_tempdir();
    let sock_path = uds::socket_path(tmp.path());
    let manager = build_mock_manager();
    let in_process = InProcessChatRuntimeClient::new(Arc::clone(&manager));
    let server =
        UdsChatRuntimeServer::bind(in_process.clone(), UdsServerConfig::new(sock_path.clone()))
            .expect("bind UDS server");
    let client = UdsChatRuntimeClient::connect(&sock_path)
        .await
        .expect("connect");

    let hub = in_process.stream_hub();
    let mut reconciler: ClientStreamReconciler<ConversationSnapshot, ChatRuntimeEvent> =
        ClientStreamReconciler::new();
    let mut trace = Vec::new();
    let push_state =
        |trace: &mut Vec<serde_json::Value>,
         hub: &vertebrae_chat_runtime::stream::ConversationStreamHub<ChatRuntimeEvent>,
         rec: &ClientStreamReconciler<ConversationSnapshot, ChatRuntimeEvent>,
         overflowed: bool,
         needs_resnapshot: bool| {
            let host = hub.cursor("conform-conv");
            let c = rec.cursor();
            trace.push(json!({
                "state": {
                    "hostEpoch": host.epoch,
                    "hostSeq": host.seq,
                    "clientEpoch": c.epoch,
                    "clientSeq": c.seq,
                    "snapshotApplied": c.snapshot_applied,
                    "bufferOverflowed": overflowed,
                    "needsResnapshot": needs_resnapshot,
                    "dupApplied": false,
                    "gapDetected": false,
                }
            }));
        };

    // 1. Initial state before any events (hostSeq == 0)
    push_state(&mut trace, hub, &reconciler, false, false);

    client
        .send_command(ChatRuntimeCommand::CreateSession(create_session_input(
            "conform-conv",
            tmp.path(),
        )))
        .await
        .expect("create session");
    // CreateSession emits Init (hostSeq == 1)
    push_state(&mut trace, hub, &reconciler, false, false);

    let mut sub = client.subscribe_conversation_stream("conform-conv", Some(1));
    tokio::time::sleep(Duration::from_millis(50)).await;

    // 2. Snapshot over UDS
    let snap = client
        .snapshot_with_cursor("conform-conv")
        .await
        .expect("snapshot_with_cursor");
    reconciler.handle_frame(snap);
    push_state(&mut trace, hub, &reconciler, false, false);

    // 3. Overflow the 1-slot UDS subscriber (seq 2 fills buffer, seq 3 overflows it; stays within StreamCursor.cfg MAX_SEQ=3)
    let mk_event = |text: &str| {
        ChatRuntimeEvent::LocalChat(LocalChatEvent::Text(LocalChatTextEvent {
            backend_session_id: "conform-conv".to_owned(),
            harness: LocalChatHarnessKind::Claude,
            turn_id: None,
            thread_id: None,
            is_root: true,
            text: text.to_owned(),
            is_partial: false,
            completion_status: None,
            parent_tool_use_id: None,
            item_id: None,
        }))
    };
    hub.publish("conform-conv", mk_event("m2"));
    push_state(&mut trace, hub, &reconciler, false, false);
    hub.publish("conform-conv", mk_event("m3"));
    push_state(&mut trace, hub, &reconciler, false, false);

    let mut saw_overflow = false;
    for _ in 0..4 {
        if let Ok(Some(f)) = tokio::time::timeout(Duration::from_millis(300), sub.recv()).await {
            if matches!(
                reconciler.handle_frame(f),
                ReconcilerAction::ResnapshotRequired(ResnapshotReason::BufferOverflow)
            ) {
                saw_overflow = true;
                break;
            }
        }
    }
    assert!(saw_overflow, "expected BufferOverflow over UDS");
    push_state(&mut trace, hub, &reconciler, true, true);

    // 5. Resnapshot over UDS
    let resnap = client
        .snapshot_with_cursor("conform-conv")
        .await
        .expect("resnapshot");
    reconciler.handle_frame(resnap);
    push_state(&mut trace, hub, &reconciler, false, false);

    // Write trace JSONL and verify with `everystate conform` if available.
    let trace_path = tmp.path().join("uds_stream_cursor.jsonl");
    let jsonl = trace
        .iter()
        .map(|v| serde_json::to_string(v).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&trace_path, format!("{jsonl}\n")).unwrap();

    let status = Command::new("everystate")
        .args([
            "conform",
            "-stutter",
            "-trace",
            trace_path.to_str().unwrap(),
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../verification/stream-cursor/StreamCursor.tla"
            ),
        ])
        .status();
    match status {
        Ok(status) => assert!(
            status.success(),
            "everystate conform failed on UDS StreamCursor trace with status {status}"
        ),
        // Skip only when everystate is not installed, not when it fails to launch.
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => panic!("failed to launch everystate conform: {err}"),
    }

    server.shutdown().await;
}

#[test]
fn socket_path_guard_rejects_paths_exceeding_macos_sun_path_limit() {
    let long_path = PathBuf::from(format!("/tmp/{}/chat-runtime.sock", "a".repeat(100)));
    let err = uds::validate_socket_path(&long_path).expect_err("overlong path must fail");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
}

#[test]
fn prepare_socket_dir_rejects_symlink_directory() {
    let tmp = short_tempdir();
    let real_dir = tmp.path().join("real");
    let link_dir = tmp.path().join("link");
    std::fs::create_dir_all(&real_dir).unwrap();
    std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();

    let err = uds::prepare_socket_dir(&link_dir).expect_err("symlink dir must fail");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
}

#[tokio::test]
async fn readiness_requires_the_service_peer_and_compatible_chat_versions() {
    for mismatch in ["none", "protocol", "schema"] {
        let tmp = short_tempdir();
        let socket = uds::socket_path(tmp.path());
        let client = InProcessChatRuntimeClient::new(build_mock_manager());
        let mut config = UdsServerConfig::new(socket.clone());
        config.protocol_version += u32::from(mismatch == "protocol");
        config.storage_schema_version += u32::from(mismatch == "schema");
        let _server = UdsChatRuntimeServer::bind(client, config).expect("bind UDS server");

        for expected in [std::process::id(), u32::MAX] {
            let result = uds::client::probe_daemon(&socket, expected).await;
            if expected != std::process::id() {
                assert!(matches!(result, Err(UdsClientError::Protocol(_))));
            } else if mismatch == "none" {
                result.expect("compatible service");
            } else {
                assert!(matches!(
                    result,
                    Err(UdsClientError::IncompatibleVersion { .. })
                ));
            }
        }
    }
}

#[tokio::test]
async fn uds_interrupt_resume_and_close_preserves_provider_identity() {
    let tmp = short_tempdir();
    let socket = uds::socket_path(tmp.path());
    for kind in [
        LocalChatHarnessKind::Claude,
        LocalChatHarnessKind::Codex,
        LocalChatHarnessKind::Acp,
    ] {
        let harness = Arc::new(MockHarness::new(kind));
        let manager = Arc::new(LocalChatSessionManager::with_harnesses(vec![
            harness.clone()
        ]));
        let server = UdsChatRuntimeServer::bind(
            InProcessChatRuntimeClient::new(manager),
            UdsServerConfig::new(socket.clone()),
        )
        .unwrap();
        let client = UdsChatRuntimeClient::connect(&socket).await.unwrap();
        let mut events = client.subscribe_events();
        let mut input = create_session_input("first", tmp.path());
        input.harness = kind;
        let resume_id = format!("provider-{kind:?}");
        for sid in ["first", "resumed"] {
            input.backend_session_id = sid.into();
            client
                .send_command(ChatRuntimeCommand::CreateSession(input.clone()))
                .await
                .unwrap();
            let init = tokio::time::timeout(Duration::from_secs(3), events.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(
                matches!(init,ChatRuntimeEvent::LocalChat(LocalChatEvent::Init(e)) if e.backend_session_id == sid && e.harness == kind && e.provider_resume_id == input.provider_resume_id)
            );
            client
                .send_command(ChatRuntimeCommand::SendMessage {
                    backend_session_id: sid.into(),
                    content: sid.into(),
                    settings: LocalChatTurnSettings::default(),
                })
                .await
                .unwrap();
            let reply = tokio::time::timeout(Duration::from_secs(3), events.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(
                matches!(reply,ChatRuntimeEvent::LocalChat(LocalChatEvent::Text(e)) if e.backend_session_id == sid && e.text == format!("echo:{sid}"))
            );
            if sid == "first" {
                client
                    .send_command(ChatRuntimeCommand::InterruptTurn {
                        backend_session_id: sid.into(),
                        expected_turn_id: None,
                    })
                    .await
                    .unwrap();
                input.provider_resume_id = Some(resume_id.clone());
            }
            client
                .send_command(ChatRuntimeCommand::CloseSession {
                    backend_session_id: sid.into(),
                })
                .await
                .unwrap();
            assert!(!harness.has_session(sid).await);
        }
        server.shutdown().await;
    }
}
