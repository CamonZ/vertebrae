//! Trace conformance tests matching `LocalServerAuthMachine` against
//! `crates/daemon/model/LocalServerAuth.tla` via `everystate conform`.

use std::fs;
use std::path::PathBuf;

use vertebrae_daemon::local_server::{
    AuthMachineEvent, AuthStepOutcome, ConnectionState, LocalServerAuthMachine, SubscriptionTopic,
    TraceObservation,
};

fn write_trace(name: &str, observations: &[TraceObservation]) {
    let Ok(dir) = std::env::var("VTB_LOCAL_SERVER_TRACES") else {
        return;
    };
    let dir = PathBuf::from(dir);
    fs::create_dir_all(&dir).expect("create trace dir");
    let path = dir.join(format!("{name}.jsonl"));
    let mut out = String::new();
    for obs in observations {
        out.push_str(&serde_json::to_string(obs).expect("serialize observation"));
        out.push('\n');
    }
    fs::write(path, out).expect("write trace");
}

#[test]
fn authenticated_multiplex_and_shutdown() {
    let mut machine = LocalServerAuthMachine::new();
    let mut trace = vec![machine.initial_observation()];

    let events = vec![
        (AuthMachineEvent::StartServer, AuthStepOutcome::Accepted),
        (
            AuthMachineEvent::OpenConnection {
                conn_id: "c1".to_string(),
                origin_allowed: true,
            },
            AuthStepOutcome::Accepted,
        ),
        (
            AuthMachineEvent::Authenticate {
                conn_id: "c1".to_string(),
                token_epoch: 1,
            },
            AuthStepOutcome::Accepted,
        ),
        (
            AuthMachineEvent::Subscribe {
                conn_id: "c1".to_string(),
                topic: SubscriptionTopic::Chat,
            },
            AuthStepOutcome::Accepted,
        ),
        (
            AuthMachineEvent::Subscribe {
                conn_id: "c1".to_string(),
                topic: SubscriptionTopic::Realtime,
            },
            AuthStepOutcome::Accepted,
        ),
        (
            AuthMachineEvent::ServeRequest {
                conn_id: "c1".to_string(),
            },
            AuthStepOutcome::Accepted,
        ),
        (
            AuthMachineEvent::Unsubscribe {
                conn_id: "c1".to_string(),
                topic: SubscriptionTopic::Realtime,
            },
            AuthStepOutcome::Accepted,
        ),
        (AuthMachineEvent::ShutdownServer, AuthStepOutcome::Accepted),
    ];

    for (event, expected) in events {
        let (outcome, obs) = machine.step(event);
        assert_eq!(outcome, expected);
        trace.push(obs);
    }

    assert_eq!(machine.slot("c1").state, ConnectionState::Closed);
    assert!(machine.slot("c1").subscriptions.is_empty());
    write_trace("authenticated_multiplex_and_shutdown", &trace);
}

#[test]
fn rejects_stale_token_and_bad_origin() {
    let mut machine = LocalServerAuthMachine::new();
    let mut trace = vec![machine.initial_observation()];

    let events = vec![
        (AuthMachineEvent::StartServer, AuthStepOutcome::Accepted),
        (
            AuthMachineEvent::OpenConnection {
                conn_id: "c2".to_string(),
                origin_allowed: false,
            },
            AuthStepOutcome::Rejected,
        ),
        (
            AuthMachineEvent::CloseConnection {
                conn_id: "c2".to_string(),
            },
            AuthStepOutcome::Accepted,
        ),
        (AuthMachineEvent::ShutdownServer, AuthStepOutcome::Accepted),
        (AuthMachineEvent::StartServer, AuthStepOutcome::Accepted),
        (
            AuthMachineEvent::OpenConnection {
                conn_id: "c1".to_string(),
                origin_allowed: true,
            },
            AuthStepOutcome::Accepted,
        ),
        // Token from epoch 1 must be rejected after restart into epoch 2.
        (
            AuthMachineEvent::Authenticate {
                conn_id: "c1".to_string(),
                token_epoch: 1,
            },
            AuthStepOutcome::Rejected,
        ),
        (
            AuthMachineEvent::CloseConnection {
                conn_id: "c1".to_string(),
            },
            AuthStepOutcome::Accepted,
        ),
        (
            AuthMachineEvent::OpenConnection {
                conn_id: "c1".to_string(),
                origin_allowed: true,
            },
            AuthStepOutcome::Accepted,
        ),
        (
            AuthMachineEvent::Authenticate {
                conn_id: "c1".to_string(),
                token_epoch: 2,
            },
            AuthStepOutcome::Accepted,
        ),
        (
            AuthMachineEvent::ServeRequest {
                conn_id: "c1".to_string(),
            },
            AuthStepOutcome::Accepted,
        ),
        (AuthMachineEvent::ShutdownServer, AuthStepOutcome::Accepted),
    ];

    for (event, expected) in events {
        let (outcome, obs) = machine.step(event);
        assert_eq!(outcome, expected);
        trace.push(obs);
    }

    assert_eq!(machine.session_epoch(), 2);
    assert!(!machine.is_authenticated("c1"));
    write_trace("rejects_stale_token_and_bad_origin", &trace);
}

#[tokio::test]
async fn live_server_http_and_ws_trace_conforms_to_model() {
    use std::sync::Arc;

    use futures::{SinkExt, StreamExt};
    use tokio::sync::watch;
    use tokio_tungstenite::tungstenite::Message;
    use vertebrae_chat_runtime::{LocalChatSessionManager, PathAuthorizer};
    use vertebrae_daemon::host::{LocalHost, WorkflowHostState};
    use vertebrae_daemon::local_server::{
        LocalServer, LocalServerConfig, LocalServerRequest, LocalServerState, WsClientFrame,
        WsServerFrame, WsTopic,
    };

    let manager = Arc::new(LocalChatSessionManager::with_harnesses(Vec::new()));
    let local_host = Arc::new(LocalHost::with_manager(manager));
    let (_wf_tx, wf_rx) = watch::channel(WorkflowHostState::Unenrolled);
    let config = LocalServerConfig::new();
    let state = Arc::new(LocalServerState::new(
        config,
        local_host,
        wf_rx,
        PathAuthorizer::with_roots(Vec::new()),
    ));
    state.enable_auth_trace();

    let server = LocalServer::bind(Arc::clone(&state))
        .await
        .expect("bind local-server");
    let http = reqwest::Client::new();

    // Disallowed origin -> OpenConnection(false) -> CloseConnection
    let resp = http
        .post(format!("{}/api/v1/rpc", server.http_url()))
        .header("Origin", "http://localhost:8080")
        .bearer_auth(server.bearer_token())
        .json(&LocalServerRequest::Health)
        .send()
        .await
        .expect("disallowed origin rpc");
    assert_eq!(resp.status(), reqwest::StatusCode::FORBIDDEN);

    // Authenticated WS lifecycle: OpenConnection -> Authenticate -> Subscribe -> Rpc -> Unsubscribe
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
    let auth_ok: WsServerFrame = serde_json::from_str(
        ws.next()
            .await
            .expect("auth reply")
            .expect("ok")
            .to_text()
            .expect("text"),
    )
    .expect("parse auth reply");
    assert!(matches!(auth_ok, WsServerFrame::AuthOk { .. }));

    let sub = serde_json::to_string(&WsClientFrame::Subscribe {
        topic: WsTopic::Realtime,
    })
    .expect("serialize sub");
    ws.send(Message::Text(sub.into())).await.expect("send sub");
    let _ = ws.next().await.expect("sub reply").expect("ok");

    let rpc = serde_json::to_string(&WsClientFrame::Rpc {
        id: "r1".to_string(),
        request: Box::new(LocalServerRequest::Health),
    })
    .expect("serialize rpc");
    ws.send(Message::Text(rpc.into())).await.expect("send rpc");
    let _ = ws.next().await.expect("rpc reply").expect("ok");

    let unsub = serde_json::to_string(&WsClientFrame::Unsubscribe {
        topic: WsTopic::Realtime,
    })
    .expect("serialize unsub");
    ws.send(Message::Text(unsub.into()))
        .await
        .expect("send unsub");
    let _ = ws.next().await.expect("unsub reply").expect("ok");

    server.shutdown().await;

    let trace = state.take_auth_trace();
    assert!(
        trace.len() >= 8,
        "expected recorded live-server conformance trace, got {} observations",
        trace.len()
    );
    write_trace("live_server_http_and_ws_trace_conforms_to_model", &trace);
}
