//! End-to-end loopback WebSocket integration tests that drive the production
//! `AccountRealtimeClient` (backed by `RealtimeStateMachine` and `PhoenixSocket`)
//! and emit JSONL traces verified by `everystate conform` against
//! `verification/sacrum-realtime/RealtimeReconnect.tla`.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use vertebrae_sacrum_realtime::{
    AccountRealtimeClient, ClientOptions, ConnectionState, PhoenixMessage, RealtimeUpdate,
    TraceObservation,
};

fn fast_trace_options() -> ClientOptions {
    ClientOptions {
        initial_backoff: Duration::from_millis(5),
        max_backoff: Duration::from_millis(20),
        max_backoff_steps: 2,
        join_reply_timeout: Duration::from_secs(2),
        record_trace: true,
    }
}

fn write_trace(name: &str, trace: &[TraceObservation]) {
    let Ok(dir) = std::env::var("VTB_REALTIME_TRACES") else {
        return;
    };
    let dir = PathBuf::from(dir);
    fs::create_dir_all(&dir).unwrap();
    let mut out = String::new();
    for obs in trace {
        out.push_str(&serde_json::to_string(obs).unwrap());
        out.push('\n');
    }
    fs::write(dir.join(format!("{name}.jsonl")), out).unwrap();
}

async fn accept_and_reply(
    listener: &TcpListener,
    status: &str,
) -> (
    tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    Value,
) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut peer = tokio_tungstenite::accept_async(stream).await.unwrap();
    let join: Value =
        serde_json::from_str(&peer.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(join[2], "accounts:me");
    assert_eq!(join[3], "phx_join");
    let reply = json!([join[0], join[1], join[2], "phx_reply", {"status": status}]);
    peer.send(Message::Text(reply.to_string().into()))
        .await
        .unwrap();
    (peer, join)
}

#[tokio::test]
async fn project_switch_drops_stale_frame() {
    let listener_a = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let listener_b = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url_a = format!("http://{}", listener_a.local_addr().unwrap());
    let url_b = format!("http://{}", listener_b.local_addr().unwrap());

    let mut client =
        AccountRealtimeClient::with_options(url_a, "tok_a".into(), fast_trace_options())
            .with_target_label("projA");
    let mut rx = client.subscribe();
    client.connect();

    timeout(Duration::from_secs(8), async {
        let (_peer_a, _join_a) = accept_and_reply(&listener_a, "ok").await;
        while !matches!(
            rx.recv().await.unwrap(),
            RealtimeUpdate::StateChanged {
                generation: 1,
                state: ConnectionState::Connected
            }
        ) {}

        // Mark an in-flight frame from projA before switching to projB.
        client.note_server_frame_in_flight();

        client
            .switch_backend_with_label(url_b, "tok_b".into(), "projB")
            .await;
        assert_eq!(client.generation(), 2);

        let (mut peer_b, join_b) = accept_and_reply(&listener_b, "ok").await;
        while !matches!(
            rx.recv().await.unwrap(),
            RealtimeUpdate::StateChanged {
                generation: 2,
                state: ConnectionState::Connected
            }
        ) {}

        // Late frame from gen 1 (projA) arriving after gen 2 (projB) is dropped.
        let stale_msg = PhoenixMessage {
            join_ref: Some("stale".into()),
            msg_ref: None,
            topic: "accounts:me".into(),
            event: "task_updated".into(),
            payload: json!({"project_id": "projA", "task_id": "stale"}),
        };
        assert!(!client.ingest_message_for_generation(1, "projA", "conn_a", stale_msg));

        // Fresh frame from gen 2 (projB) is delivered.
        let row = json!({"project_id": "projB", "task_id": "fresh"});
        let update = json!([join_b[0], null, join_b[2], "task_updated", row]);
        peer_b
            .send(Message::Text(update.to_string().into()))
            .await
            .unwrap();
        loop {
            if let RealtimeUpdate::Projected { generation, event } = rx.recv().await.unwrap() {
                assert_eq!(generation, 2);
                assert_eq!(event.event_name, "task-changed-event");
                break;
            }
        }

        client.shutdown().await;
    })
    .await
    .unwrap();

    write_trace("project_switch_drops_stale_frame", &client.trace());
}

#[tokio::test]
async fn disconnect_reconnect_resync() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());

    let mut client = AccountRealtimeClient::with_options(url, "tok".into(), fast_trace_options())
        .with_target_label("projA");
    let mut rx = client.subscribe();
    client.connect();

    timeout(Duration::from_secs(8), async {
        let (mut peer1, join1) = accept_and_reply(&listener, "ok").await;
        while !matches!(
            rx.recv().await.unwrap(),
            RealtimeUpdate::StateChanged {
                generation: 1,
                state: ConnectionState::Connected
            }
        ) {}

        let close = json!([join1[0], null, join1[2], "phx_close", {}]);
        peer1
            .send(Message::Text(close.to_string().into()))
            .await
            .unwrap();

        let (_peer2, _join2) = accept_and_reply(&listener, "ok").await;
        let mut saw_connected = false;
        let mut saw_resync = false;
        while !saw_connected || !saw_resync {
            match rx.recv().await.unwrap() {
                RealtimeUpdate::StateChanged {
                    generation: 2,
                    state: ConnectionState::Connected,
                } => saw_connected = true,
                RealtimeUpdate::ResyncRequired { generation: 2, .. } => saw_resync = true,
                _ => {}
            }
        }
        assert_eq!(client.generation(), 2);

        client.shutdown().await;
    })
    .await
    .unwrap();

    write_trace("disconnect_reconnect_resync", &client.trace());
}

#[tokio::test]
async fn bounded_backoff_and_shutdown() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());

    let mut client = AccountRealtimeClient::with_options(url, "tok".into(), fast_trace_options())
        .with_target_label("projA");
    let mut rx = client.subscribe();
    client.connect();

    timeout(Duration::from_secs(8), async {
        // Attempt 1: join rejected -> backoff 1 (no ResyncRequired)
        let (_peer1, _join1) = accept_and_reply(&listener, "error").await;
        // Attempt 2: join rejected -> backoff 2 (no ResyncRequired)
        let (_peer2, _join2) = accept_and_reply(&listener, "error").await;
        // Attempt 3: join accepted -> Connected at gen 3 with zero spurious ResyncRequired
        let (_peer3, _join3) = accept_and_reply(&listener, "ok").await;

        loop {
            match rx.recv().await.unwrap() {
                RealtimeUpdate::ResyncRequired { .. } => {
                    panic!("spurious ResyncRequired after initial JoinFailed retries");
                }
                RealtimeUpdate::StateChanged {
                    generation: 3,
                    state: ConnectionState::Connected,
                } => break,
                _ => {}
            }
        }
        assert_eq!(client.generation(), 3);

        client.shutdown().await;
    })
    .await
    .unwrap();

    write_trace("bounded_backoff_and_shutdown", &client.trace());
}
