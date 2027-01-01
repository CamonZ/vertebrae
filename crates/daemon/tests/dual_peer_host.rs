//! Integration tests for the dual-peer `DaemonHost` (`LocalHost` + `WorkflowHost`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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

    let (looked, mut looks) = tokio::sync::mpsc::unbounded_channel();
    let hooks = WorkflowHostHooks {
        load_identity: Arc::new(move || {
            let _ = looked.send(());
            Ok(None)
        }),
        load_retired_id: Arc::new(|| "unknown".to_string()),
        load_projects: Arc::new(|| Ok(Vec::new())),
        capabilities: test_capabilities(),
        poll_interval: Duration::from_millis(25),
        customize_config: None,
    };

    let wf_handle = tokio::spawn(run_workflow_host(Arc::clone(&host), hooks, shutdown_rx));
    // By the third look it has acted on the first two, at startup and after.
    tokio::time::timeout(Duration::from_secs(10), async {
        for _ in 0..3 {
            looks.recv().await.unwrap();
        }
    })
    .await
    .expect("the workflow host stopped looking for an enrollment");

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
        load_projects: Arc::new(|| Ok(Vec::new())),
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
    let scripts_reach_reviews = Arc::new(AtomicBool::new(false));
    let reviews_given = Arc::clone(&scripts_reach_reviews);
    let allow_renew = Arc::new(tokio::sync::Notify::new());
    let renewer = Arc::new(ScriptedRenewer {
        calls: Arc::clone(&renew_calls),
        allow_renew: Arc::clone(&allow_renew),
    });
    let hooks = WorkflowHostHooks {
        load_identity: Arc::new(move || Ok(Some(identity.clone()))),
        load_retired_id: Arc::new(|| "33333333-3333-3333-3333-333333333333".to_string()),
        load_projects: Arc::new(|| Ok(Vec::new())),
        capabilities: test_capabilities(),
        poll_interval: Duration::from_millis(25),
        customize_config: Some(Arc::new(move |cfg| {
            reviews_given.store(cfg.reviews.is_some(), Ordering::SeqCst);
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
    assert!(scripts_reach_reviews.load(Ordering::SeqCst));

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
    // Isolate SacrumConfig discovery from developer credentials and parallel tests.
    if std::env::var_os("VTB_LOOPBACK_CHAT_CHILD").is_none() {
        let home = tempdir().unwrap();
        let status = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "concurrent_sacrum_workflow_and_interactive_chat_with_gui_closed",
                "--nocapture",
            ])
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path().join(".config"))
            .env_remove("VTB_URL")
            .env_remove("VTB_TOKEN")
            .env("VTB_LOOPBACK_CHAT_CHILD", home.path())
            .status()
            .await
            .unwrap();
        assert!(status.success());
        return;
    }
    exercise_closed_gui(None).await;
}

/// Run with a disposable local Sacrum project containing a waiting approval
/// gate. The fixture's vtb binary and config must point at that same project.
#[tokio::test]
#[ignore = "consumes a waiting gate on a disposable loopback Sacrum fixture"]
async fn live_sacrum_gate_during_headless_chat() {
    let url = vertebrae_sacrum_client::SacrumConfig::load_account()
        .unwrap()
        .base_url;
    assert!(
        url.strip_prefix("http://127.0.0.1:")
            .is_some_and(|port| port.parse::<u16>().is_ok())
    );
    let gate: vertebrae_chat_runtime::LocalChatGateBinding =
        serde_json::from_str(&std::env::var("VTB_CHAT_TEST_GATE").unwrap()).unwrap();
    assert_eq!(gate.artifact, "approval");
    exercise_closed_gui(Some(gate)).await;
}

async fn wait_for_gate_status(
    store: &vertebrae_chat_runtime::store::LocalChatStore,
    chat: &str,
    expected: &str,
) {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let engine = vertebrae_chat_runtime::CatalogSyncEngine::new(Arc::new(store.clone()));
            let row = engine.get_record(chat).unwrap();
            let payload: serde_json::Value = serde_json::from_str(&row.payload_json).unwrap();
            let status = &payload["gate_sync_status"];
            if status["kind"] == expected {
                if expected == "blocked" {
                    assert_eq!(status["reason"]["kind"], "execution_advanced");
                }
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("daemon observed Sacrum gate transition");
}

/// Seed the same durable edit a disconnected desktop would leave behind.
/// No GUI or delivery command runs after the daemon starts its listener.
async fn verify_automatic_delivery(
    host: &DaemonHost,
    store: &vertebrae_chat_runtime::store::LocalChatStore,
    project: &str,
    chat: &str,
) {
    use serde_json::{Value, json};
    use vertebrae_chat_runtime::{
        account_catalog::{Catalog, entity},
        uds::PathAuthorizer,
    };
    use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};
    let root = store.path().parent().unwrap();
    let client = GraphqlClient::new(SacrumConfig::load_account().unwrap());
    let machine = store.installation_id().unwrap().to_string();
    client.execute::<Value>("mutation RegisterChatInstallation($id:Uuid4!){registerChatInstallation(installationId:$id){id userId}}",json!({"id":machine}),"registerChatInstallation").await.unwrap();
    let scope = "a".repeat(64);
    store
        .save_catalog_document("accounts", &json!({(client.connection_identity()):scope}))
        .unwrap();
    let mut catalog = Catalog::default();
    let payload = json!({
        "status":"idle","metadata":{"label":"Gate chat","harness":"claude","titleUserMessageCount":0,
        "createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:00:00Z",
        "messageCount":1,"lifecycle":"idle","status":"open"},
        "task_id":null,"parent_chat_id":null,"gate_execution_id":null,"gate_task_run_id":null,
        "review_thread_id":null,"classifications":[],"deleted":false
    });
    let _ = entity::enqueue(&mut catalog, project, chat, payload.clone());
    let mut document = serde_json::to_value(catalog).unwrap();
    document["version"] = json!(3);
    store.save_catalog_document(&scope, &document).unwrap();
    let server = host
        .local_host()
        .bind_uds(root, PathAuthorizer::allow_all())
        .unwrap();
    tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            let state = store.catalog_document(&scope).unwrap().unwrap();
            let record = &state["projects"][project][format!("chat:{chat}")];
            if record["remote"]["revision"] == 1 {
                assert!(record["desired"].is_null());
                assert_eq!(record["remote"]["payload"], payload);
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("daemon acknowledged offline edit");
    let rows = entity::fetch_snapshot(&client, project, &machine, entity::EntityKind::Chat)
        .await
        .unwrap();
    assert_eq!(rows[&entity::EntityKey::chat(chat)].payload, payload);
    server.shutdown().await;
}

const RUN: &str = "55555555-5555-5555-5555-555555555555";
const STEP: &str = "66666666-6666-6666-6666-666666666666";
const GATE_EXEC: &str = "77777777-7777-7777-7777-777777777777";

#[derive(Default)]
struct Loopback {
    completed: std::sync::atomic::AtomicBool,
    writes: AtomicUsize,
    entry: std::sync::Mutex<Option<serde_json::Value>>,
    pause: std::sync::atomic::AtomicBool,
    started: tokio::sync::Notify,
    resume: tokio::sync::Notify,
}

impl Loopback {
    fn gate_fixture(&self, project: &str, task: &str) -> (serde_json::Value, serde_json::Value) {
        use serde_json::json;
        use vertebrae_core::{HumanInputConfig, StepConfig, StepExecution};
        let mut execution =
            StepExecution::new(task.parse().unwrap(), STEP.parse().unwrap(), "approve");
        execution.id = Some(GATE_EXEC.parse().unwrap());
        execution.step_id = Some(STEP.parse().unwrap());
        execution.task_run_id = Some(RUN.parse().unwrap());
        execution.step_type = Some("human_input".into());
        execution.config = Some(StepConfig::HumanInput(HumanInputConfig {
            artifact: Some("approval".into()),
            ..Default::default()
        }));
        let status = if self.completed.load(Ordering::SeqCst) {
            "completed"
        } else {
            "waiting"
        };
        let task_run = json!({
            "id": RUN,
            "task_id": task,
            "project_id": project,
            "status": status,
            "latest_step_execution_id": GATE_EXEC
        });
        (task_run, json!(execution))
    }

    async fn respond(&self, body: &str, project: &str, task: &str) -> serde_json::Value {
        use serde_json::{Value, json};
        let request: Value = serde_json::from_str(body.split_once("\r\n\r\n").unwrap().1).unwrap();
        let query = request["query"].as_str().unwrap();
        let vars = &request["variables"];
        if vars.get("root_task_run_id").is_some() {
            let (task_run, execution) = self.gate_fixture(project, task);
            return json!({"task_run_trace":{"root_task_run_id":RUN,"task_runs":[task_run],"step_executions":[execution]}});
        }
        if query.contains("task_run(") {
            let (task_run, _) = self.gate_fixture(project, task);
            return json!({"task_run": task_run});
        }
        if query.contains("step_executions(") {
            let (_, execution) = self.gate_fixture(project, task);
            return json!({"step_executions": [execution]});
        }
        if query.contains("registerChatInstallation") {
            return json!({"registerChatInstallation":{"id":vars["id"],"userId":task}});
        }
        if query.contains("putChatCatalog") {
            let payload: Value = serde_json::from_str(vars["v"].as_str().unwrap()).unwrap();
            let revision = self.writes.fetch_add(1, Ordering::SeqCst) + 1;
            let entry = json!({"chatId":vars["c"],"revision":revision,"payload":payload});
            *self.entry.lock().unwrap() = Some(entry.clone());
            return json!({"putChatCatalog":{"status":"accepted","entry":entry}});
        }
        if query.contains("chatCatalog(") {
            let mut rows: Vec<_> = self.entry.lock().unwrap().clone().into_iter().collect();
            if self.pause.swap(false, Ordering::SeqCst) {
                self.started.notify_one();
                self.resume.notified().await;
                rows.push(json!({"chatId":"remote","revision":1,"payload":{"deleted":true}}));
            }
            return json!({"chatCatalog":{"entries":rows,"nextCursor":null}});
        }
        json!({"reviewThreads":{"entries":[],"nextCursor":null}})
    }
}

async fn reconnect_and_race(
    host: &DaemonHost,
    store: &vertebrae_chat_runtime::store::LocalChatStore,
    fixture: &Loopback,
    backend: &str,
    chat: &str,
    project: &str,
) {
    use vertebrae_chat_runtime::{
        CatalogSyncEngine, ChatRuntimeCommand as Command, StreamCursor, StreamFrame,
        UdsChatRuntimeClient,
        account_catalog::entity::{EntityKey, Entry},
        uds::{PathAuthorizer, resolve_socket_path},
    };
    let root = store.path().parent().unwrap();
    let socket = resolve_socket_path(root);
    let server = host
        .local_host()
        .bind_uds(root, PathAuthorizer::allow_all())
        .unwrap();
    let engine = CatalogSyncEngine::new(Arc::new(store.clone()));
    let before = engine.get_record(chat).unwrap();
    let key = "a".repeat(64);
    let original = store.catalog_document(&key).unwrap();
    let first = UdsChatRuntimeClient::connect(&socket).await.unwrap();
    let Some(StreamFrame::Snapshot { epoch, seq, .. }) = first.snapshot_with_cursor(backend).await
    else {
        panic!("missing headless snapshot")
    };
    drop(first);
    let peer = UdsChatRuntimeClient::connect(&socket).await.unwrap();
    let replay = peer
        .query_snapshot(ChatRuntimeSnapshotQuery::Replay {
            backend_session_id: backend.into(),
            after: StreamCursor { epoch, seq },
        })
        .await
        .unwrap();
    assert!(
        matches!(replay,ChatRuntimeSnapshot::Replay{cursor,events} if cursor==StreamCursor{epoch,seq} && events.is_empty())
    );
    let after = CatalogSyncEngine::new(Arc::new(store.clone()))
        .get_record(chat)
        .unwrap();
    assert_eq!(before.revision, after.revision);
    assert_eq!(before.payload_json, after.payload_json);
    assert_eq!(original, store.catalog_document(&key).unwrap());
    assert_eq!(fixture.writes.load(Ordering::SeqCst), 1);

    // Hold a snapshot response until both kinds of UDS edits have committed.
    fixture.pause.store(true, Ordering::SeqCst);
    let edit = async {
        fixture.started.notified().await;
        let mut value = original.unwrap();
        value["unmapped"] = serde_json::json!(["offline"]);
        peer.send_command(Command::SaveCatalog {
            key: key.clone(),
            value,
        })
        .await
        .unwrap();
        peer.send_command(Command::MergeCatalog {
            key: key.clone(),
            project: project.into(),
            entry: Entry {
                id: EntityKey::chat("cdc"),
                revision: 2,
                payload: serde_json::json!({"deleted":true}),
            },
        })
        .await
        .unwrap();
        fixture.resume.notify_one();
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(engine.background_pass(), edit);
    })
    .await
    .unwrap();
    let saved = store.catalog_document(&key).unwrap().unwrap();
    assert_eq!(saved["unmapped"][0], "offline");
    assert_eq!(
        saved["projects"][project]["chat:cdc"]["remote"]["revision"],
        2
    );
    assert!(saved["projects"][project]["chat:remote"].is_null());
    assert_eq!(fixture.writes.load(Ordering::SeqCst), 1);
    drop(peer);
    server.shutdown().await;
}

async fn exercise_closed_gui(gate: Option<vertebrae_chat_runtime::LocalChatGateBinding>) {
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use vertebrae_chat_runtime::permissions::PermissionResolution;
    use vertebrae_chat_runtime::store::LocalChatStore;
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
    let project_id = gate
        .as_ref()
        .and_then(|g| g.project_id.clone())
        .unwrap_or_else(|| "11111111-1111-1111-1111-111111111111".to_string());
    let execution_id = "22222222-2222-2222-2222-222222222222".to_string();
    let task_id = "33333333-3333-3333-3333-333333333333".to_string();

    let store = LocalChatStore::open_installation(data_dir.path()).unwrap();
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
    let loopback = Arc::new(Loopback::default());
    let fixture = loopback.clone();
    if gate.is_none() {
        let path = vertebrae_sacrum_client::config_path().unwrap();
        assert!(path.starts_with(std::env::var_os("VTB_LOOPBACK_CHAT_CHILD").unwrap()));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("[sacrum]\nurl='{endpoint}'\ntoken='test'\n[projects.chat]\nid='{project_id}'\npath='{}'\n",project_dir.display())).unwrap();
    }
    let graphql_requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let graphql_requests_srv = Arc::clone(&graphql_requests);
    let project_id_srv = project_id.clone();
    let execution_id_srv = execution_id.clone();
    let task_id_srv = task_id.clone();
    let server_handle = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let fixture = fixture.clone();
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
                    let mut buf = Vec::new();
                    loop {
                        if stream.read_buf(&mut buf).await.unwrap() == 0 {
                            return;
                        }
                        let text = String::from_utf8_lossy(&buf);
                        if let Some((headers, payload)) = text.split_once("\r\n\r\n") {
                            let len = headers
                                .lines()
                                .filter_map(|line| line.split_once(':'))
                                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                                .map_or(0, |(_, n)| n.trim().parse::<usize>().unwrap());
                            if payload.len() >= len {
                                break;
                            }
                        }
                    }
                    let body = String::from_utf8(buf).unwrap();
                    let data = fixture.respond(&body, &project_id, &task_id).await;
                    graphql_requests.lock().unwrap().push(body);
                    let resp_body = serde_json::json!({"data":data}).to_string();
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
    let project = ProjectEntry {
        slug: "closed-gui-proj".to_string(),
        project_id: project_id.clone(),
        path: project_dir.to_string_lossy().into_owned(),
    };
    let hooks = WorkflowHostHooks {
        load_identity: Arc::new(move || Ok(Some(identity.clone()))),
        load_retired_id: Arc::new(|| "unknown".to_string()),
        load_projects: Arc::new(move || Ok(vec![project.clone()])),
        capabilities: test_capabilities(),
        poll_interval: Duration::from_millis(25),
        customize_config: None,
    };

    // 1. Start WorkflowHost while zero GUI clients are connected.
    // The disposable fixture has its own connected WorkflowHost. Only the
    // hermetic test needs the scripted Phoenix peer.
    let wf_handle = if gate.is_none() {
        let handle = tokio::spawn(run_workflow_host(Arc::clone(&host), hooks, shutdown_rx));
        let connected =
            wait_for_workflow_state(&host, |s| matches!(s, WorkflowHostState::Connected { .. }))
                .await;
        assert!(connected.can_execute_workflows());
        Some(handle)
    } else {
        None
    };

    let binding = gate.clone().unwrap_or_else(|| {
        serde_json::from_value(serde_json::json!({
            "project_id":project_id,"task_run_id":RUN,"step_id":STEP,"step_name":"approve",
            "execution_id":GATE_EXEC,"artifact":"approval"
        }))
        .unwrap()
    });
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
                gate: Some(binding.clone()),
                review: None,
                edit: false,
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

    {
        wait_for_gate_status(&store, &chat_session_id, "active").await;
        verify_automatic_delivery(&host, &store, &project_id, &chat_session_id).await;
        if gate.is_none() {
            loopback.completed.store(true, Ordering::SeqCst);
        } else {
            let result = tokio::process::Command::new("vtb")
                .args([
                    "artifact",
                    "add",
                    "response.json",
                    "--body",
                    r#"{"approved":true}"#,
                    "--subject-type",
                    "step_execution",
                    "--subject-id",
                    &binding.execution_id,
                    "--logical-name",
                    &binding.artifact,
                ])
                .output()
                .await
                .unwrap();
            assert!(
                result.status.success(),
                "fixture submission failed: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        wait_for_gate_status(&store, &chat_session_id, "blocked").await;
        let service = vertebrae_sacrum_client::GraphqlClient::new(
            vertebrae_sacrum_client::SacrumConfig::load_account().unwrap(),
        );
        let run_id = binding.task_run_id.parse().unwrap();
        let trace = service.task_run_trace(run_id).await.unwrap();
        assert!(
            trace
                .task_runs
                .iter()
                .any(|r| r.id == run_id && r.status == vertebrae_core::TaskRunStatus::Completed)
        );
    }

    // 3. Exercise a provider permission that stays pending while GUI is closed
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
    let reopened = vertebrae_chat_runtime::CatalogSyncEngine::new(Arc::new(store.clone()));
    let record = reopened
        .get_record(&chat_session_id)
        .expect("automatic catalog projection");
    assert_eq!(record.project_id, project_id);
    assert!(!record.deleted);
    assert_eq!(store.list_turn_attempts(&chat_session_id).unwrap().len(), 1);
    assert_local_host_serves_chats(&host).await;

    if let Some(wf_handle) = wf_handle {
        reconnect_and_race(
            &host,
            &store,
            &loopback,
            &backend_session_id,
            &chat_session_id,
            &project_id,
        )
        .await;
        // 5. Verify WorkflowHost dispatched and reported the Sacrum `run_step` execution while GUI was closed.
        let wf_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < wf_deadline {
            if graphql_requests
                .lock()
                .unwrap()
                .iter()
                .any(|req| req.contains(&execution_id))
            {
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
    }
    server_handle.abort();
    Arc::try_unwrap(host).ok().unwrap().shutdown().await;
}
