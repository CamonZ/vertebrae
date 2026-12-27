//! End-to-end integration tests for `vertebrae_daemon::local_server`.
//!
//! Covers:
//! - Loopback-only binding & `0o600` discovery descriptor lifecycle
//! - Per-boot bearer authentication & Origin/CSRF rejection (401/403)
//! - Sacrum CRUD parity via in-memory `GraphqlClient`
//! - Redacted settings/config status
//! - `PathAuthorizer`-guarded workspace access
//! - WebSocket auth (first-frame & header), multiplexed subscriptions, RPC, events
//! - TypeScript schema export via `specta`

use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
use vertebrae_chat_runtime::{LocalChatSessionManager, PathAuthorizer};
use vertebrae_daemon::host::{LocalHost, WorkflowHostState};
use vertebrae_daemon::local_server::{
    ArtifactAttachmentDto, AuthPolicyError, CreateTaskRequest, CreateWorkflowRequest, LocalServer,
    LocalServerConfig, LocalServerRequest, LocalServerResponse, LocalServerResult,
    LocalServerState, UpdateTaskRequest, WsClientFrame, WsEventPayload, WsServerFrame, WsTopic,
    export_typescript_bindings, resolve_discovery_path,
};
use vertebrae_sacrum_client::test_support::mock_services;

async fn spawn_test_server(
    data_dir: &std::path::Path,
    workspace_dir: &std::path::Path,
) -> (
    LocalServer,
    watch::Sender<WorkflowHostState>,
    Arc<LocalServerState>,
) {
    let manager = Arc::new(LocalChatSessionManager::with_harnesses(Vec::new()));
    let local_host = Arc::new(LocalHost::with_manager(manager));
    let (wf_tx, wf_rx) = watch::channel(WorkflowHostState::Unenrolled);
    let config = LocalServerConfig::new().with_data_dir(data_dir);
    let authorizer = PathAuthorizer::with_roots(vec![workspace_dir.to_path_buf()]);
    let sacrum = Arc::new(mock_services());
    let state = Arc::new(
        LocalServerState::new(config, local_host, wf_rx, authorizer)
            .with_sacrum_client(sacrum)
            .await,
    );
    let server = LocalServer::bind(Arc::clone(&state))
        .await
        .expect("bind local-server");
    (server, wf_tx, state)
}

async fn post_rpc(
    http: &reqwest::Client,
    server: &LocalServer,
    req: &LocalServerRequest,
) -> LocalServerResponse {
    let resp = http
        .post(format!("{}/api/v1/rpc", server.http_url()))
        .bearer_auth(server.bearer_token())
        .json(req)
        .send()
        .await
        .expect("POST /api/v1/rpc");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    resp.json().await.expect("decode LocalServerResponse")
}

#[test]
fn config_refuses_non_loopback_bind_address() {
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 9999);
    let err = LocalServerConfig::new()
        .with_bind_addr(addr)
        .expect_err("0.0.0.0 must be rejected");
    assert!(matches!(err, AuthPolicyError::NonLoopbackBind(_)));
}

#[tokio::test]
async fn discovery_descriptor_is_private_and_removed_on_shutdown() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let (server, _wf_tx, _state) = spawn_test_server(data_dir.path(), workspace.path()).await;

    let path = resolve_discovery_path(data_dir.path());
    assert!(path.exists(), "discovery descriptor should exist");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "descriptor must be owner-only");
    }

    let raw = fs::read_to_string(&path).expect("read descriptor");
    assert!(raw.contains(server.bearer_token()));

    server.shutdown().await;
    assert!(!path.exists(), "descriptor must be removed on shutdown");
}

#[tokio::test]
async fn rejects_unauthenticated_wrong_token_and_cross_origin_requests() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let (server, _wf_tx, _state) = spawn_test_server(data_dir.path(), workspace.path()).await;
    let http = reqwest::Client::new();

    // Missing token -> 401
    let r = http
        .get(format!("{}/api/v1/session", server.http_url()))
        .send()
        .await
        .expect("unauth session");
    assert_eq!(r.status(), reqwest::StatusCode::UNAUTHORIZED);

    // Wrong token -> 401
    let r = http
        .post(format!("{}/api/v1/rpc", server.http_url()))
        .bearer_auth("not-the-real-token")
        .json(&LocalServerRequest::ListTasks)
        .send()
        .await
        .expect("bad token rpc");
    assert_eq!(r.status(), reqwest::StatusCode::UNAUTHORIZED);

    // Disallowed local webpage Origin -> 403 even with valid token
    let r = http
        .post(format!("{}/api/v1/rpc", server.http_url()))
        .header("Origin", "http://localhost:8080")
        .bearer_auth(server.bearer_token())
        .json(&LocalServerRequest::ListTasks)
        .send()
        .await
        .expect("cross-origin rpc");
    assert_eq!(r.status(), reqwest::StatusCode::FORBIDDEN);

    // Disallowed Origin on /health -> 403
    let r = http
        .get(format!("{}/health", server.http_url()))
        .header("Origin", "https://evil.example.com")
        .send()
        .await
        .expect("cross-origin health");
    assert_eq!(r.status(), reqwest::StatusCode::FORBIDDEN);

    // Allowed Tauri Origin OPTIONS preflight -> 204 with CORS + Vary headers
    let r = http
        .request(
            reqwest::Method::OPTIONS,
            format!("{}/api/v1/rpc", server.http_url()),
        )
        .header("Origin", "tauri://localhost")
        .header("Access-Control-Request-Method", "POST")
        .send()
        .await
        .expect("tauri preflight");
    assert_eq!(r.status(), reqwest::StatusCode::NO_CONTENT);
    assert_eq!(
        r.headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("tauri://localhost")
    );
    assert_eq!(
        r.headers().get("vary").and_then(|v| v.to_str().ok()),
        Some("Origin")
    );
    assert!(r.headers().contains_key("access-control-allow-methods"));
    assert!(r.headers().contains_key("access-control-allow-headers"));

    // Allowed Tauri Origin with valid token on GET /api/v1/session -> 200 with CORS headers
    let r = http
        .get(format!("{}/api/v1/session", server.http_url()))
        .header("Origin", "tauri://localhost")
        .bearer_auth(server.bearer_token())
        .send()
        .await
        .expect("tauri session");
    assert_eq!(r.status(), reqwest::StatusCode::OK);
    assert_eq!(
        r.headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("tauri://localhost")
    );
    assert_eq!(
        r.headers().get("vary").and_then(|v| v.to_str().ok()),
        Some("Origin")
    );

    // Allowed Tauri Origin with valid token on POST /api/v1/rpc -> 200 with CORS headers
    let r = http
        .post(format!("{}/api/v1/rpc", server.http_url()))
        .header("Origin", "tauri://localhost")
        .bearer_auth(server.bearer_token())
        .json(&LocalServerRequest::Health)
        .send()
        .await
        .expect("tauri rpc");
    assert_eq!(r.status(), reqwest::StatusCode::OK);
    assert_eq!(
        r.headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("tauri://localhost")
    );
    assert_eq!(
        r.headers().get("vary").and_then(|v| v.to_str().ok()),
        Some("Origin")
    );

    // Disallowed Origin on WebSocket upgrade -> 403
    let mut ws_req = server.ws_url().into_client_request().expect("ws request");
    ws_req.headers_mut().insert(
        "Origin",
        "http://localhost:3000".parse().expect("header value"),
    );
    let err = tokio_tungstenite::connect_async(ws_req)
        .await
        .expect_err("cross-origin ws upgrade must be rejected");
    let err_str = err.to_string();
    assert!(
        err_str.contains("403"),
        "expected 403 Forbidden for cross-origin WS upgrade, got: {err_str}"
    );

    server.shutdown().await;
}

#[tokio::test]
async fn sacrum_crud_workspace_catalog_and_settings_parity() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let outside = tempfile::tempdir().expect("outside");
    let allowed_file = workspace.path().join("hello.txt");
    fs::write(&allowed_file, "local-server ok").expect("write allowed file");
    let outside_file = outside.path().join("secret.txt");
    fs::write(&outside_file, "nope").expect("write outside file");

    let (server, _wf_tx, _state) = spawn_test_server(data_dir.path(), workspace.path()).await;
    let http = reqwest::Client::new();

    // Create task
    let created = post_rpc(
        &http,
        &server,
        &LocalServerRequest::CreateTask {
            request: CreateTaskRequest {
                title: "Unified local-server test task".to_string(),
                description: Some("Created through local-server".to_string()),
                ..Default::default()
            },
        },
    )
    .await;
    let task_id = match created {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::TaskId(id) => id,
            other => panic!("expected TaskId, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    };

    // Get task
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::GetTask {
            task_id: task_id.clone(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::Task(task) => {
                assert_eq!(task.title, "Unified local-server test task")
            }
            other => panic!("expected Task, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // Update task
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::UpdateTask {
            task_id: task_id.clone(),
            request: UpdateTaskRequest {
                title: Some("Updated title".to_string()),
                ..Default::default()
            },
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => assert!(matches!(*data, LocalServerResult::Unit)),
        other => panic!("expected Unit, got {other:?}"),
    }

    // Create & list workflow
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::CreateWorkflow {
            request: CreateWorkflowRequest {
                name: "Test workflow".to_string(),
                description: None,
                ..Default::default()
            },
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::Workflow(wf) => assert_eq!(wf.name, "Test workflow"),
            other => panic!("expected Workflow, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // Create & list artifact
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::CreateArtifact {
            filename: "note.md".to_string(),
            body: "hello artifact".to_string(),
            attachment: ArtifactAttachmentDto::Task {
                task_id: task_id.clone(),
            },
            metadata: None,
            logical_name: Some("note".to_string()),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::Artifact(art) => assert_eq!(art.filename, "note.md"),
            other => panic!("expected Artifact, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // Delete task
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::DeleteTask {
            task_id,
            cascade: false,
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => assert!(matches!(*data, LocalServerResult::Unit)),
        other => panic!("expected Unit, got {other:?}"),
    }

    // Workspace authorized read succeeds
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::WorkspaceReadFile {
            path: allowed_file.to_string_lossy().to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::WorkspaceFile(file) => assert_eq!(file.content, "local-server ok"),
            other => panic!("expected WorkspaceFile, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // Workspace outside root denied
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::WorkspaceReadFile {
            path: outside_file.to_string_lossy().to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Error { error } => assert_eq!(error.code, "forbidden"),
        other => panic!("expected forbidden error, got {other:?}"),
    }

    // Catalog status
    match post_rpc(&http, &server, &LocalServerRequest::CatalogStatus).await {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::CatalogStatus(status) => assert_eq!(status.active_conversations, 0),
            other => panic!("expected CatalogStatus, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    server.shutdown().await;
}

#[tokio::test]
async fn websocket_first_frame_auth_multiplex_rpc_and_events() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let (server, wf_tx, _state) = spawn_test_server(data_dir.path(), workspace.path()).await;

    // Bad first-frame token is rejected
    let (mut bad_ws, _) = tokio_tungstenite::connect_async(server.ws_url())
        .await
        .expect("connect bad ws");
    let bad_auth = serde_json::to_string(&WsClientFrame::Auth {
        token: "wrong".to_string(),
    })
    .expect("serialize bad auth");
    bad_ws
        .send(Message::Text(bad_auth.into()))
        .await
        .expect("send bad auth");
    let reply = bad_ws.next().await.expect("auth error frame").expect("ok");
    let parsed: WsServerFrame =
        serde_json::from_str(reply.to_text().expect("text")).expect("parse frame");
    assert!(matches!(parsed, WsServerFrame::AuthError { .. }));

    // Valid first-frame auth succeeds and receives multiplexed events + RPC
    let (mut ws, _) = tokio_tungstenite::connect_async(server.ws_url())
        .await
        .expect("connect ws");
    let auth = serde_json::to_string(&WsClientFrame::Auth {
        token: server.bearer_token().to_string(),
    })
    .expect("serialize auth");
    ws.send(Message::Text(auth.into()))
        .await
        .expect("send auth");
    let reply = ws.next().await.expect("auth ok frame").expect("ok");
    let parsed: WsServerFrame =
        serde_json::from_str(reply.to_text().expect("text")).expect("parse frame");
    assert!(matches!(parsed, WsServerFrame::AuthOk { .. }));

    // Subscribe to workflow_host topic
    let sub = serde_json::to_string(&WsClientFrame::Subscribe {
        topic: WsTopic::WorkflowHost,
    })
    .expect("serialize sub");
    ws.send(Message::Text(sub.into())).await.expect("send sub");
    let reply = ws.next().await.expect("subscribed frame").expect("ok");
    let parsed: WsServerFrame =
        serde_json::from_str(reply.to_text().expect("text")).expect("parse frame");
    assert!(matches!(
        parsed,
        WsServerFrame::Subscribed {
            topic: WsTopic::WorkflowHost
        }
    ));

    // Emit WorkflowHost transition and verify WS delivery
    let _ = wf_tx.send(WorkflowHostState::Connecting {
        daemon_id: "d-42".to_string(),
    });
    let evt_msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .expect("timed out waiting for workflow_host event")
        .expect("stream open")
        .expect("ws msg");
    let evt_frame: WsServerFrame =
        serde_json::from_str(evt_msg.to_text().expect("text")).expect("parse evt");
    match evt_frame {
        WsServerFrame::Event {
            event: WsEventPayload::WorkflowHost { phase, daemon_id },
        } => {
            assert_eq!(phase, "connecting");
            assert_eq!(daemon_id.as_deref(), Some("d-42"));
        }
        other => panic!("expected WorkflowHost event, got {other:?}"),
    }

    // Multiplexed RPC over WS
    let rpc = serde_json::to_string(&WsClientFrame::Rpc {
        id: "req-1".to_string(),
        request: Box::new(LocalServerRequest::Health),
    })
    .expect("serialize rpc");
    ws.send(Message::Text(rpc.into())).await.expect("send rpc");
    let rpc_msg = ws.next().await.expect("rpc reply").expect("ok");
    let rpc_frame: WsServerFrame =
        serde_json::from_str(rpc_msg.to_text().expect("text")).expect("parse rpc reply");
    match rpc_frame {
        WsServerFrame::RpcResult { id, response } => {
            assert_eq!(id, "req-1");
            match *response {
                LocalServerResponse::Ok { data } => {
                    assert!(matches!(*data, LocalServerResult::Health(_)));
                }
                other => panic!("expected Ok, got {other:?}"),
            }
        }
        other => panic!("expected RpcResult, got {other:?}"),
    }

    server.shutdown().await;
}

#[tokio::test]
async fn initializes_and_reloads_sacrum_client_from_settings_and_project_selection() {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _env_guard = ENV_LOCK.lock().await;
    let fake_home = tempfile::tempdir().expect("fake home");
    let prev_home = std::env::var_os("HOME");
    let prev_xdg = std::env::var_os("XDG_CONFIG_HOME");
    let prev_vtb_url = std::env::var_os("VTB_URL");
    // SAFETY: local_server_api has only this test touching HOME/XDG_CONFIG_HOME/VTB_URL.
    unsafe {
        std::env::set_var("HOME", fake_home.path());
        std::env::set_var("XDG_CONFIG_HOME", fake_home.path().join(".config"));
        std::env::remove_var("VTB_URL");
    }

    let restore_env = || {
        // SAFETY: restoring env vars set above at test end.
        unsafe {
            match prev_home {
                Some(v) => std::env::set_var("HOME", v),
                None => std::env::remove_var("HOME"),
            }
            match prev_xdg {
                Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
            match prev_vtb_url {
                Some(v) => std::env::set_var("VTB_URL", v),
                None => std::env::remove_var("VTB_URL"),
            }
        }
    };

    let mock_sacrum = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(header("authorization", "Bearer test-api-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "projects": [
                    {
                        "id": "proj-1",
                        "name": "Demo Project",
                        "slug": "demo",
                        "keyPrefix": "DEMO",
                        "keyPrefixLocked": false
                    }
                ]
            }
        })))
        .mount(&mock_sacrum)
        .await;

    let data_dir = tempfile::tempdir().expect("data dir");
    let manager = Arc::new(LocalChatSessionManager::with_harnesses(Vec::new()));
    let local_host = Arc::new(LocalHost::with_manager(manager));
    let (_wf_tx, wf_rx) = watch::channel(WorkflowHostState::Unenrolled);
    let config = LocalServerConfig::new().with_data_dir(data_dir.path());
    // Start with sacrum_client = None, matching production vtb-daemon.
    let state = Arc::new(LocalServerState::new(
        config,
        local_host,
        wf_rx,
        PathAuthorizer::with_roots(Vec::new()),
    ));
    let server = LocalServer::bind(Arc::clone(&state))
        .await
        .expect("bind local-server");
    let http = reqwest::Client::new();

    // Before saving settings, Sacrum RPC returns no_project_selected.
    match post_rpc(&http, &server, &LocalServerRequest::ListBackendProjects).await {
        LocalServerResponse::Error { error } => assert_eq!(error.code, "no_project_selected"),
        other => panic!("expected no_project_selected, got {other:?}"),
    }

    // First-run GetSacrumConfigStatus and GetSupportedLocalChatHarnesses work before Sacrum is configured.
    match post_rpc(&http, &server, &LocalServerRequest::GetSacrumConfigStatus).await {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::SacrumConfigStatus(status) => {
                assert!(!status.has_token);
            }
            other => panic!("expected SacrumConfigStatus, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::GetSupportedLocalChatHarnesses,
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::LocalChatHarnessCatalog(_) => {}
            other => panic!("expected LocalChatHarnessCatalog, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // SaveSacrumSettings rejects invalid URLs (empty, non-http, embedded credentials) and control-char tokens.
    for (url, token) in [
        ("", Some("tok")),
        ("ftp://evil.example", Some("tok")),
        ("https://user:pass@evil.example", Some("tok")),
        ("https://example.com", None),
        ("https://example.com", Some("bad\ntok")),
        ("https://example.com", Some("bad\x7ftok")),
    ] {
        match post_rpc(
            &http,
            &server,
            &LocalServerRequest::SaveSacrumSettings {
                url: url.to_string(),
                token: token.map(str::to_string),
            },
        )
        .await
        {
            LocalServerResponse::Error { error } => assert_eq!(error.code, "bad_request"),
            other => panic!("expected bad_request for ({url:?}, {token:?}), got {other:?}"),
        }
    }

    // Save Sacrum settings -> writes config and initializes state.sacrum_client.
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::SaveSacrumSettings {
            url: mock_sacrum.uri(),
            token: Some("test-api-token".to_string()),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::SacrumConfigStatus(status) => {
                assert!(status.has_token);
                assert_eq!(status.url, mock_sacrum.uri());
            }
            other => panic!("expected SacrumConfigStatus, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // Redacted shared settings reflect configured URL without leaking token.
    match post_rpc(&http, &server, &LocalServerRequest::GetSharedSettings).await {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::SharedSettingsDetail(settings) => {
                assert!(settings.has_connection_token);
                assert_eq!(settings.connection_url, mock_sacrum.uri());
                assert!(!settings.revision.is_empty());
            }
            other => panic!("expected SharedSettingsDetail, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // Select active project.
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::SetCurrentProject {
            project_id: "proj-1".to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::CurrentProject(_)));
        }
        other => panic!("expected Ok, got {other:?}"),
    }

    // Subsequent Sacrum RPC succeeds using the reloaded GraphqlClient.
    match post_rpc(&http, &server, &LocalServerRequest::ListBackendProjects).await {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::BackendProjects(projects) => {
                assert_eq!(projects.len(), 1);
                assert_eq!(projects[0].id, "proj-1");
                assert_eq!(projects[0].name, "Demo Project");
            }
            other => panic!("expected BackendProjects, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    server.shutdown().await;
    restore_env();
}

#[tokio::test]
async fn chat_rpc_and_ws_realtime_and_chat_delivery() {
    use vertebrae_chat_runtime::{
        ChatRuntimeCommand, ChatRuntimeSnapshotQuery, LocalChatAnnotation,
    };
    use vertebrae_sacrum_realtime::{ConnectionState, RealtimeUpdate};

    let data_dir = tempfile::tempdir().expect("data dir");
    let local_host = Arc::new(LocalHost::in_data_dir(data_dir.path()).expect("boot local host"));
    let (_wf_tx, wf_rx) = watch::channel(WorkflowHostState::Unenrolled);
    let config = LocalServerConfig::new().with_data_dir(data_dir.path());
    let state = Arc::new(LocalServerState::new(
        config,
        Arc::clone(&local_host),
        wf_rx,
        PathAuthorizer::with_roots(Vec::new()),
    ));
    let server = LocalServer::bind(Arc::clone(&state))
        .await
        .expect("bind local-server");
    let http = reqwest::Client::new();

    // ChatQuerySnapshot RPC
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::ChatQuerySnapshot {
            query: ChatRuntimeSnapshotQuery::ActiveConversations,
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::ChatSnapshot(_)));
        }
        other => panic!("expected ChatSnapshot, got {other:?}"),
    }

    // ChatCommand RPC
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::ChatCommand {
            command: Box::new(ChatRuntimeCommand::ReadCatalog {
                key: "missing".to_string(),
            }),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::ChatOutput(_)));
        }
        other => panic!("expected ChatOutput, got {other:?}"),
    }

    // Authenticate WS and subscribe to both realtime and chat topics.
    let (mut ws, _) = tokio_tungstenite::connect_async(server.ws_url())
        .await
        .expect("connect ws");
    let auth = serde_json::to_string(&WsClientFrame::Auth {
        token: server.bearer_token().to_string(),
    })
    .expect("serialize auth");
    ws.send(Message::Text(auth.into()))
        .await
        .expect("send auth");
    let _ = ws.next().await.expect("auth ok").expect("ok");

    for topic in [WsTopic::Realtime, WsTopic::Chat] {
        let sub =
            serde_json::to_string(&WsClientFrame::Subscribe { topic }).expect("serialize sub");
        ws.send(Message::Text(sub.into())).await.expect("send sub");
        let reply = ws.next().await.expect("sub reply").expect("ok");
        let frame: WsServerFrame =
            serde_json::from_str(reply.to_text().expect("text")).expect("parse");
        assert!(matches!(frame, WsServerFrame::Subscribed { topic: t } if t == topic));
    }

    // Emit RealtimeUpdate and verify WS delivery on WsTopic::Realtime.
    let _ = state.realtime_tx.send(RealtimeUpdate::StateChanged {
        generation: 7,
        state: ConnectionState::Connected,
    });
    let rt_msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .expect("timed out waiting for realtime event")
        .expect("stream open")
        .expect("ws msg");
    let rt_frame: WsServerFrame =
        serde_json::from_str(rt_msg.to_text().expect("text")).expect("parse rt frame");
    match rt_frame {
        WsServerFrame::Event {
            event: WsEventPayload::Realtime(update),
        } => match update {
            RealtimeUpdate::StateChanged { generation, state } => {
                assert_eq!(generation, 7);
                assert_eq!(state, ConnectionState::Connected);
            }
            other => panic!("expected StateChanged, got {other:?}"),
        },
        other => panic!("expected Realtime event, got {other:?}"),
    }

    // Emit a real ChatRuntimeEvent via LocalHost annotation store and verify WsTopic::Chat delivery.
    local_host
        .manager()
        .annotation_store()
        .expect("annotation store attached")
        .append(LocalChatAnnotation {
            session_id: "sess-ws-1".to_string(),
            tool_id: "tool-ws-1".to_string(),
            subject: None,
            kind: "worktree_delta".to_string(),
            payload: serde_json::json!({ "files": ["a.rs"] }),
            recorded_at: "2026-12-26T12:00:00Z".to_string(),
        })
        .expect("append annotation");
    let chat_msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .expect("timed out waiting for chat event")
        .expect("stream open")
        .expect("ws msg");
    let chat_frame: WsServerFrame =
        serde_json::from_str(chat_msg.to_text().expect("text")).expect("parse chat frame");
    assert!(matches!(
        chat_frame,
        WsServerFrame::Event {
            event: WsEventPayload::Chat(_)
        }
    ));

    server.shutdown().await;
}

#[tokio::test]
async fn shutdown_closes_active_websocket_clients_before_returning() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let (server, _wf_tx, _state) = spawn_test_server(data_dir.path(), workspace.path()).await;

    let (mut ws, _) = tokio_tungstenite::connect_async(server.ws_url())
        .await
        .expect("connect ws");
    let auth = serde_json::to_string(&WsClientFrame::Auth {
        token: server.bearer_token().to_string(),
    })
    .expect("serialize auth");
    ws.send(Message::Text(auth.into()))
        .await
        .expect("send auth");
    let reply = ws.next().await.expect("auth ok").expect("ok");
    let parsed: WsServerFrame =
        serde_json::from_str(reply.to_text().expect("text")).expect("parse");
    assert!(matches!(parsed, WsServerFrame::AuthOk { .. }));

    server.shutdown().await;

    // After shutdown() completes, the client must already observe close/EOF.
    let next = tokio::time::timeout(Duration::from_secs(1), ws.next())
        .await
        .expect("active WS client must be closed before shutdown completes");
    match next {
        Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {}
        Some(Ok(other)) => panic!("expected close/EOF after shutdown, got {other:?}"),
    }
}

#[test]
fn exports_typescript_bindings_for_frontend() {
    let ts = export_typescript_bindings().expect("specta TypeScript export");
    for expected in [
        "export type LocalServerDescriptor",
        "export type LocalServerRequest",
        "export type LocalServerResult",
        "export type LocalServerResponse",
        "export type WsClientFrame",
        "export type WsServerFrame",
        "export type WsEventPayload",
        "export type WsTopic",
    ] {
        assert!(
            ts.contains(expected),
            "exported TypeScript missing `{expected}`"
        );
    }
}
