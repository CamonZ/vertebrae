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
    let catalog = host
        .local_host()
        .client()
        .query_snapshot(ChatRuntimeSnapshotQuery::Catalog)
        .await
        .unwrap();
    assert!(matches!(catalog, ChatRuntimeSnapshot::Catalog(_)));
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
            Arc::new(LocalHost::in_data_dir(data_dir.path())),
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
            Arc::new(LocalHost::in_data_dir(data_dir.path())),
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
            Arc::new(LocalHost::in_data_dir(data_dir.path())),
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
        Arc::new(LocalHost::in_data_dir(data_dir.path())),
    )
    .unwrap();
    let second = DaemonHost::boot_in(
        data_dir.path(),
        Arc::new(LocalHost::in_data_dir(data_dir.path())),
    );
    assert!(matches!(second, Err(HostLockError::AlreadyRunning { .. })));

    // Existing state in data_dir is untouched.
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "intact");

    first.shutdown().await;
}
