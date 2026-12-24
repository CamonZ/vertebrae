//! Integration tests for the dual-peer `DaemonHost` (`LocalHost` + `WorkflowHost`).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use tempfile::tempdir;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use vertebrae_chat_runtime::{ChatRuntimeClient, ChatRuntimeSnapshot, ChatRuntimeSnapshotQuery};
use vertebrae_daemon::renewal::{
    CredentialRenewer, RenewalError, RenewalPolicy, RenewedCredential,
};
use vertebrae_daemon::{
    ConfigError, DaemonCapabilities, DaemonHost, DaemonIdentity, HostLockError, LocalHost,
    WorkflowHostHooks, WorkflowHostState, run_workflow_host,
};

fn test_capabilities() -> Arc<DaemonCapabilities> {
    Arc::new(DaemonCapabilities::new(
        String::new(),
        Default::default(),
        Default::default(),
        std::path::Path::new("."),
    ))
}

fn test_identity(
    endpoint: &str,
    daemon_id: &str,
    access_token: &str,
    access_expires_at: chrono::DateTime<chrono::Utc>,
    refresh_expires_at: chrono::DateTime<chrono::Utc>,
) -> DaemonIdentity {
    DaemonIdentity {
        endpoint: endpoint.to_string(),
        daemon_id: daemon_id.to_string(),
        access_token: access_token.to_string(),
        refresh_token: format!("refresh-{access_token}"),
        access_token_expires_at: access_expires_at.to_rfc3339(),
        refresh_token_expires_at: refresh_expires_at.to_rfc3339(),
    }
}

async fn assert_local_host_serves_chats(host: &DaemonHost) {
    let snapshot = host
        .local_host()
        .client()
        .query_snapshot(ChatRuntimeSnapshotQuery::ActiveConversations)
        .await
        .unwrap();
    assert!(matches!(
        snapshot,
        ChatRuntimeSnapshot::ActiveConversations(_)
    ));
    let permissions = host
        .local_host()
        .client()
        .query_snapshot(ChatRuntimeSnapshotQuery::PendingPermissions {
            conversation_id: "chat".into(),
        })
        .await
        .unwrap();
    assert!(matches!(
        permissions,
        ChatRuntimeSnapshot::PendingPermissions(_)
    ));
}

async fn wait_for_workflow_state(
    host: &DaemonHost,
    predicate: impl Fn(&WorkflowHostState) -> bool,
) -> WorkflowHostState {
    let mut rx = host.subscribe_workflow_state();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let current = rx.borrow().clone();
            if predicate(&current) {
                return current;
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .expect("timed out waiting for WorkflowHostState transition")
}

/// Minimal mock Phoenix WebSocket server that accepts `phx_join` on `daemon:*`.
/// Replies with `status: "ok"` on the first join and `daemon_not_found` (identity
/// retired) on the second join after credential refresh reconnects.
async fn spawn_mock_phoenix_server() -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let joins = Arc::new(AtomicUsize::new(0));
    let handle = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let joins = Arc::clone(&joins);
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                    return;
                };
                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    let Ok(arr) = serde_json::from_str::<serde_json::Value>(&text) else {
                        continue;
                    };
                    let Some(items) = arr.as_array() else {
                        continue;
                    };
                    if items.len() == 5 && items[3].as_str() == Some("phx_join") {
                        let join_num = joins.fetch_add(1, Ordering::SeqCst);
                        let reply = if join_num == 0 {
                            serde_json::json!([
                                items[0],
                                items[1],
                                items[2],
                                "phx_reply",
                                { "status": "ok", "response": {} }
                            ])
                        } else {
                            serde_json::json!([
                                items[0],
                                items[1],
                                items[2],
                                "phx_reply",
                                { "status": "error", "response": { "reason": "daemon_not_found" } }
                            ])
                        };
                        let _ = ws.send(Message::Text(reply.to_string().into())).await;
                    }
                }
            });
        }
    });
    (format!("http://{addr}"), handle)
}

struct ScriptedRenewer {
    calls: Arc<AtomicUsize>,
    allow_renew: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl CredentialRenewer for ScriptedRenewer {
    async fn renew(&self, _current: &DaemonIdentity) -> Result<RenewedCredential, RenewalError> {
        self.allow_renew.notified().await;
        self.calls.fetch_add(1, Ordering::SeqCst);
        let now = chrono::Utc::now();
        Ok(RenewedCredential {
            access_token: "renewed-access-token".to_string(),
            refresh_token: "renewed-refresh-token".to_string(),
            access_token_expires_at: (now + chrono::Duration::days(30)).to_rfc3339(),
            refresh_token_expires_at: (now + chrono::Duration::days(30)).to_rfc3339(),
        })
    }

    fn persist(
        &self,
        _previous: &DaemonIdentity,
        _renewed: &DaemonIdentity,
    ) -> Result<(), ConfigError> {
        Ok(())
    }
}

#[tokio::test]
async fn workflow_host_unenrolled_keeps_local_host_serving_chats() {
    let data_dir = tempdir().unwrap();
    let host = Arc::new(
        DaemonHost::boot_in(
            data_dir.path(),
            Arc::new(LocalHost::in_data_dir(data_dir.path()).expect("boot local host")),
        )
        .unwrap(),
    );
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);

    let hooks = WorkflowHostHooks {
        load_identity: Arc::new(|| Ok(None)),
        load_retired_id: Arc::new(|| "unknown".to_string()),
        projects: Vec::new(),
        capabilities: test_capabilities(),
        poll_interval: Duration::from_millis(25),
        customize_config: None,
    };

    let wf_handle = tokio::spawn(run_workflow_host(Arc::clone(&host), hooks, shutdown_rx));
    tokio::time::sleep(Duration::from_millis(60)).await;

    assert_eq!(host.workflow_state(), WorkflowHostState::Unenrolled);
    assert!(!host.workflow_state().can_execute_workflows());
    assert_local_host_serves_chats(&host).await;

    let _ = shutdown_tx.send(true);
    wf_handle.await.unwrap().unwrap();
    Arc::try_unwrap(host).ok().unwrap().shutdown().await;
}

#[tokio::test]
async fn workflow_host_unreachable_sacrum_retries_while_local_host_serves_chats() {
    let data_dir = tempdir().unwrap();
    let host = Arc::new(
        DaemonHost::boot_in(
            data_dir.path(),
            Arc::new(LocalHost::in_data_dir(data_dir.path()).expect("boot local host")),
        )
        .unwrap(),
    );
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);

    // Bind and immediately drop a TCP listener to get an unreachable port.
    let closed_port = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    let now = chrono::Utc::now();
    let identity = test_identity(
        &format!("http://127.0.0.1:{closed_port}"),
        "33333333-3333-3333-3333-333333333333",
        "valid-token",
        now + chrono::Duration::days(30),
        now + chrono::Duration::days(30),
    );
    let hooks = WorkflowHostHooks {
        load_identity: Arc::new(move || Ok(Some(identity.clone()))),
        load_retired_id: Arc::new(|| "unknown".to_string()),
        projects: Vec::new(),
        capabilities: test_capabilities(),
        poll_interval: Duration::from_millis(25),
        customize_config: None,
    };

    let wf_handle = tokio::spawn(run_workflow_host(Arc::clone(&host), hooks, shutdown_rx));

    let state =
        wait_for_workflow_state(&host, |s| matches!(s, WorkflowHostState::Connecting { .. })).await;
    assert!(state.has_active_connection());
    assert!(!state.can_execute_workflows());

    // LocalHost serves chats while WorkflowHost retries the unreachable Sacrum endpoint.
    assert_local_host_serves_chats(&host).await;

    let _ = shutdown_tx.send(true);
    wf_handle.await.unwrap().unwrap();
    assert_eq!(host.workflow_state(), WorkflowHostState::Unenrolled);
    Arc::try_unwrap(host).ok().unwrap().shutdown().await;
}

#[tokio::test]
async fn workflow_host_connects_refreshes_credentials_and_retires_while_local_host_serves_chats() {
    let data_dir = tempdir().unwrap();
    let host = Arc::new(
        DaemonHost::boot_in(
            data_dir.path(),
            Arc::new(LocalHost::in_data_dir(data_dir.path()).expect("boot local host")),
        )
        .unwrap(),
    );
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let (endpoint, server_handle) = spawn_mock_phoenix_server().await;

    let now = chrono::Utc::now();
    // Access token is already within renewal lead so DaemonSupervisor triggers a live refresh
    // right after joining, then retires on the second check.
    let identity = test_identity(
        &endpoint,
        "33333333-3333-3333-3333-333333333333",
        "initial-access-token",
        now + chrono::Duration::seconds(1),
        now + chrono::Duration::days(30),
    );
    let renew_calls = Arc::new(AtomicUsize::new(0));
    let allow_renew = Arc::new(tokio::sync::Notify::new());
    let renewer = Arc::new(ScriptedRenewer {
        calls: Arc::clone(&renew_calls),
        allow_renew: Arc::clone(&allow_renew),
    });
    let hooks = WorkflowHostHooks {
        load_identity: Arc::new(move || Ok(Some(identity.clone()))),
        load_retired_id: Arc::new(|| "33333333-3333-3333-3333-333333333333".to_string()),
        projects: Vec::new(),
        capabilities: test_capabilities(),
        poll_interval: Duration::from_millis(25),
        customize_config: Some(Arc::new(move |cfg| {
            cfg.renewer = renewer.clone();
            cfg.renewal = RenewalPolicy {
                lead: Duration::from_secs(60),
                check_interval: Duration::from_millis(50),
                initial_retry_delay: Duration::from_millis(10),
                max_retry_delay: Duration::from_millis(20),
            };
        })),
    };

    let wf_handle = tokio::spawn(run_workflow_host(Arc::clone(&host), hooks, shutdown_rx));

    // 1. DaemonSupervisor connects and joins -> WorkflowHostState::Connected is emitted.
    let connected = wait_for_workflow_state(&host, |s| s.can_execute_workflows()).await;
    assert_eq!(
        connected,
        WorkflowHostState::Connected {
            daemon_id: "33333333-3333-3333-3333-333333333333".to_string(),
            endpoint: endpoint.clone(),
        }
    );
    assert_local_host_serves_chats(&host).await;

    // 2. Allow live credential refresh to complete -> triggers reconnect;
    // the second join returns daemon_not_found -> identity retires.
    allow_renew.notify_one();
    let retired = wait_for_workflow_state(&host, |s| s.is_retired()).await;
    assert!(retired.is_retired());
    assert!(!retired.has_active_connection());
    assert!(!retired.can_execute_workflows());
    assert!(
        renew_calls.load(Ordering::SeqCst) >= 1,
        "expected live credential refresh before identity retirement"
    );

    // 3. WorkflowHost has stopped cleanly on retirement; LocalHost continues serving chats.
    wf_handle.await.unwrap().unwrap();
    assert_local_host_serves_chats(&host).await;

    let _ = shutdown_tx.send(true);
    server_handle.abort();
    Arc::try_unwrap(host).ok().unwrap().shutdown().await;
}

#[tokio::test]
async fn second_daemon_against_same_data_dir_fails_cleanly_on_lock() {
    let data_dir = tempdir().unwrap();
    let sentinel = data_dir.path().join("state.txt");
    std::fs::write(&sentinel, "intact").unwrap();

    let first = DaemonHost::boot_in(
        data_dir.path(),
        Arc::new(LocalHost::in_data_dir(data_dir.path()).expect("boot local host")),
    )
    .unwrap();
    let second = DaemonHost::boot_in(
        data_dir.path(),
        Arc::new(LocalHost::in_data_dir(data_dir.path()).expect("boot local host")),
    );
    assert!(matches!(second, Err(HostLockError::AlreadyRunning { .. })));

    // Existing state in data_dir is untouched.
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "intact");

    first.shutdown().await;
}

#[tokio::test]
async fn concurrent_sacrum_workflow_and_interactive_chat_with_gui_closed() {
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use vertebrae_chat_runtime::permissions::PermissionResolution;
    use vertebrae_chat_runtime::store::{CatalogEntryRecord, LocalChatStore};
    use vertebrae_chat_runtime::{
        ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeSnapshot, ChatRuntimeSnapshotQuery,
        CreateLocalChatSessionInput, HarnessCreateSessionInput, LocalChatHarness,
        LocalChatHarnessInfo, LocalChatHarnessKind, LocalChatRuntime, LocalChatSessionError,
        LocalChatSessionManager, LocalChatTurnSettings,
    };
    use vertebrae_core::session::{
        ApprovalCategory, ApprovalRequest, ControlRequest, ControlRequestEnvelope,
        ControlRequestId, SessionId, ThreadId, TurnId,
    };
    use vertebrae_daemon::ProjectEntry;

    struct ClosedGuiChatHarness {
        sessions: Mutex<std::collections::HashMap<String, LocalChatRuntime>>,
        delivered: Mutex<Vec<(String, String)>>,
    }

    impl ClosedGuiChatHarness {
        fn new() -> Self {
            Self {
                sessions: Mutex::new(std::collections::HashMap::new()),
                delivered: Mutex::new(Vec::new()),
            }
        }

        fn delivered(&self) -> Vec<(String, String)> {
            self.delivered.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl LocalChatHarness for ClosedGuiChatHarness {
        fn kind(&self) -> LocalChatHarnessKind {
            LocalChatHarnessKind::Claude
        }

        async fn info(&self) -> LocalChatHarnessInfo {
            LocalChatHarnessInfo {
                harness: LocalChatHarnessKind::Claude,
                label: "Closed GUI Test Harness".into(),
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
            self.sessions
                .lock()
                .unwrap()
                .insert(input.backend_session_id, runtime);
            Ok(())
        }

        async fn send_message(
            &self,
            backend_session_id: &str,
            content: &str,
            _settings: LocalChatTurnSettings,
        ) -> Result<(), LocalChatSessionError> {
            self.delivered
                .lock()
                .unwrap()
                .push((backend_session_id.to_owned(), content.to_owned()));
            Ok(())
        }

        async fn interrupt_turn(
            &self,
            _backend_session_id: &str,
            _expected_turn_id: Option<&str>,
        ) -> Result<(), LocalChatSessionError> {
            Ok(())
        }

        async fn close_session(
            &self,
            backend_session_id: &str,
        ) -> Result<(), LocalChatSessionError> {
            self.sessions.lock().unwrap().remove(backend_session_id);
            Ok(())
        }

        async fn has_session(&self, backend_session_id: &str) -> bool {
            self.sessions
                .lock()
                .unwrap()
                .contains_key(backend_session_id)
        }
    }

    let data_dir = tempdir().unwrap();
    let project_dir = data_dir.path().join("workflow-project");
    std::fs::create_dir_all(&project_dir).unwrap();
    let project_id = "11111111-1111-1111-1111-111111111111".to_string();
    let execution_id = "22222222-2222-2222-2222-222222222222".to_string();
    let task_id = "33333333-3333-3333-3333-333333333333".to_string();

    let store = LocalChatStore::open(data_dir.path().join("local-chat.db")).unwrap();
    let harness = Arc::new(ClosedGuiChatHarness::new());
    let manager = Arc::new(
        LocalChatSessionManager::with_harnesses(vec![harness.clone() as Arc<dyn LocalChatHarness>])
            .with_store(store.clone()),
    );
    let host = Arc::new(
        DaemonHost::boot_in(
            data_dir.path(),
            Arc::new(LocalHost::with_manager(Arc::clone(&manager))),
        )
        .unwrap(),
    );

    // Mock Sacrum server: accepts Phoenix WebSocket `phx_join`, pushes a `run_step` execute payload,
    // and records GraphQL HTTP callbacks from WorkflowHost reporting step execution progress.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let endpoint = format!("http://{addr}");
    let graphql_requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let graphql_requests_srv = Arc::clone(&graphql_requests);
    let project_id_srv = project_id.clone();
    let execution_id_srv = execution_id.clone();
    let task_id_srv = task_id.clone();
    let server_handle = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let graphql_requests = Arc::clone(&graphql_requests_srv);
            let project_id = project_id_srv.clone();
            let execution_id = execution_id_srv.clone();
            let task_id = task_id_srv.clone();
            tokio::spawn(async move {
                let mut peek_buf = [0u8; 512];
                let Ok(n) = stream.peek(&mut peek_buf).await else {
                    return;
                };
                let head = String::from_utf8_lossy(&peek_buf[..n]).to_ascii_lowercase();
                if head.contains("upgrade: websocket") {
                    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                        return;
                    };
                    while let Some(Ok(Message::Text(text))) = ws.next().await {
                        let Ok(arr) = serde_json::from_str::<serde_json::Value>(&text) else {
                            continue;
                        };
                        let Some(items) = arr.as_array() else {
                            continue;
                        };
                        if items.len() == 5 && items[3].as_str() == Some("phx_join") {
                            let reply = serde_json::json!([
                                items[0],
                                items[1],
                                items[2],
                                "phx_reply",
                                { "status": "ok", "response": {} }
                            ]);
                            let _ = ws.send(Message::Text(reply.to_string().into())).await;

                            let run_step = serde_json::json!([
                                items[0],
                                "step-1",
                                items[2],
                                "run_step",
                                {
                                    "id": execution_id,
                                    "task_id": task_id,
                                    "project_id": project_id,
                                    "step_type": "execute",
                                    "version": 1,
                                    "script": "#{ name: execution.previous_output.name }",
                                    "context": {
                                        "task": {},
                                        "execution": { "previous_output": { "name": "closed-gui-ok" } },
                                        "inputs": {},
                                        "steps": {},
                                        "workflow": {},
                                        "artifacts": {}
                                    },
                                    "output_schema": { "type": "object", "required": ["name"] }
                                }
                            ]);
                            let _ = ws.send(Message::Text(run_step.to_string().into())).await;
                        }
                    }
                } else {
                    let mut buf = vec![0u8; 8192];
                    let Ok(read) = stream.read(&mut buf).await else {
                        return;
                    };
                    let body = String::from_utf8_lossy(&buf[..read]).into_owned();
                    graphql_requests.lock().unwrap().push(body);
                    let resp_body = r#"{"data":{}}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_body.len(),
                        resp_body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                }
            });
        }
    });

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let now = chrono::Utc::now();
    let identity = test_identity(
        &endpoint,
        "44444444-4444-4444-4444-444444444444",
        "valid-token",
        now + chrono::Duration::days(30),
        now + chrono::Duration::days(30),
    );
    let hooks = WorkflowHostHooks {
        load_identity: Arc::new(move || Ok(Some(identity.clone()))),
        load_retired_id: Arc::new(|| "unknown".to_string()),
        projects: vec![ProjectEntry {
            slug: "closed-gui-proj".to_string(),
            project_id: project_id.clone(),
            path: project_dir.to_string_lossy().into_owned(),
        }],
        capabilities: test_capabilities(),
        poll_interval: Duration::from_millis(25),
        customize_config: None,
    };

    // 1. Start WorkflowHost while zero GUI clients are connected.
    let wf_handle = tokio::spawn(run_workflow_host(Arc::clone(&host), hooks, shutdown_rx));
    let connected =
        wait_for_workflow_state(&host, |s| matches!(s, WorkflowHostState::Connected { .. })).await;
    assert!(
        connected.can_execute_workflows(),
        "WorkflowHost must be ready to execute Sacrum workflow steps with GUI closed"
    );

    // 2. Concurrently create a live interactive chat session on LocalHost and send a message.
    let client = host.local_host().client();
    let backend_session_id = "closed-gui-backend-1".to_string();
    let chat_session_id = "closed-gui-chat-1".to_string();
    client
        .send_command(ChatRuntimeCommand::CreateSession(
            CreateLocalChatSessionInput {
                backend_session_id: backend_session_id.clone(),
                chat_session_id: chat_session_id.clone(),
                harness: LocalChatHarnessKind::Claude,
                provider_id: None,
                project_id: Some(project_id.clone()),
                working_dir: Some(project_dir.to_string_lossy().into_owned()),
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
        .expect("create interactive chat session with GUI closed");

    client
        .send_command(ChatRuntimeCommand::SendMessage {
            backend_session_id: backend_session_id.clone(),
            content: "interactive prompt while GUI closed".into(),
            settings: LocalChatTurnSettings::default(),
        })
        .await
        .expect("send interactive chat prompt with GUI closed");
    assert_eq!(
        harness.delivered(),
        vec![(
            backend_session_id.clone(),
            "interactive prompt while GUI closed".to_string()
        )]
    );

    // 3. Exercise a human-input / permission gate that stays pending while GUI is closed
    //    and resolves once when a client reconnects and submits a decision.
    let request_id = "human-input-gate-1".to_string();
    let provider_rx = manager.permission_bridge().queue_harness_control_for_tests(
        &backend_session_id,
        ControlRequestEnvelope {
            request_id: ControlRequestId::from(request_id.clone()),
            session_id: Some(SessionId::from(backend_session_id.clone())),
            turn_id: Some(TurnId::from("turn-1".to_string())),
            thread_id: Some(ThreadId::from("thread-1".to_string())),
            is_root: Some(true),
            request: ControlRequest::Approval(ApprovalRequest {
                category: ApprovalCategory::CommandExecution,
                title: "Human input required".to_string(),
                details: Some(serde_json::json!({
                    "tool_name": "AskUserQuestion",
                    "tool_use_id": request_id,
                    "input": { "question": "Proceed?" }
                })),
                modification_supported: true,
            }),
            presentation: None,
            timeout_ms: None,
            automatic_resolution: None,
        },
    );

    let pending_perms = client
        .query_snapshot(ChatRuntimeSnapshotQuery::PendingPermissions {
            conversation_id: backend_session_id.clone(),
        })
        .await
        .expect("query pending human-input gates with GUI closed");
    match pending_perms {
        ChatRuntimeSnapshot::PendingPermissions(items) => {
            assert_eq!(
                items.len(),
                1,
                "human-input gate must remain pending while GUI is closed"
            );
            assert_eq!(items[0].permission_id, request_id);
            assert_eq!(items[0].generation, 1);
        }
        other => panic!("expected PendingPermissions, got {other:?}"),
    }

    // Reconnect / resolve the human-input gate once.
    client
        .send_command(ChatRuntimeCommand::ResolvePermissionDecision {
            request_id: request_id.clone(),
            expected_generation: Some(1),
            resolution: PermissionResolution::AllowOnce,
        })
        .await
        .expect("resolve human-input gate on reconnect");
    let resolved_decision = tokio::time::timeout(Duration::from_secs(2), provider_rx)
        .await
        .expect("gate should resolve")
        .expect("gate channel should receive decision");
    assert_eq!(resolved_decision.behavior, "allow");

    let pending_after = client
        .query_snapshot(ChatRuntimeSnapshotQuery::PendingPermissions {
            conversation_id: backend_session_id.clone(),
        })
        .await
        .expect("query pending permissions after resolve");
    assert!(matches!(
        pending_after,
        ChatRuntimeSnapshot::PendingPermissions(ref items) if items.is_empty()
    ));

    // 4. Verify catalog sync update in SQLite WAL and Catalog snapshot while GUI is closed.
    let now_rfc = chrono::Utc::now().to_rfc3339();
    store
        .upsert_catalog_entry(&CatalogEntryRecord {
            entity_key: chat_session_id.clone(),
            scope: "local-chat".to_string(),
            project_id: project_id.clone(),
            tombstone: false,
            updated_at: now_rfc,
            payload_json: serde_json::json!({
                "id": chat_session_id,
                "title": "Closed GUI Interactive Chat",
                "harness": "claude"
            }),
        })
        .expect("upsert catalog entry with GUI closed");
    let synced_entries = store
        .list_catalog_entries("local-chat")
        .expect("list synced catalog entries");
    assert!(
        synced_entries
            .iter()
            .any(|e| e.entity_key == chat_session_id),
        "catalog sync entry must be persisted while GUI is closed"
    );
    assert_local_host_serves_chats(&host).await;

    // 5. Verify WorkflowHost dispatched and reported the Sacrum `run_step` execution while GUI was closed.
    let wf_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < wf_deadline {
        if !graphql_requests.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let recorded_graphql = graphql_requests.lock().unwrap().clone();
    assert!(
        !recorded_graphql.is_empty(),
        "WorkflowHost must dispatch and report the Sacrum run_step execution while GUI is closed"
    );
    assert!(
        recorded_graphql
            .iter()
            .any(|req| req.contains(&execution_id)),
        "GraphQL callback must reference the dispatched execution_id ({execution_id})"
    );
    assert!(host.workflow_state().can_execute_workflows());

    let _ = shutdown_tx.send(true);
    wf_handle.await.unwrap().unwrap();
    server_handle.abort();
    Arc::try_unwrap(host).ok().unwrap().shutdown().await;
}
