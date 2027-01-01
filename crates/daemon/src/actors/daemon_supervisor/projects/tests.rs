use futures::{SinkExt, StreamExt};
use ractor::concurrency::JoinHandle;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::actors::daemon_supervisor::tests::sample_daemon_config;
use crate::actors::daemon_supervisor::{DaemonConfig, DaemonSupervisor};

const WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// A daemon without any project, and what it asks and tells Sacrum.
struct Connected {
    daemon: ActorRef<DaemonMessage>,
    stopped: JoinHandle<()>,
    requests: mpsc::UnboundedReceiver<Value>,
    answers: mpsc::UnboundedSender<Value>,
}

impl Connected {
    /// Returns once the memberships asked for on joining were dealt with.
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = DaemonConfig {
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            ..sample_daemon_config()
        };
        let (requested, requests) = mpsc::unbounded_channel();
        let (answers, answered) = mpsc::unbounded_channel();
        tokio::spawn(serve(listener, requested, answered));
        let (daemon, stopped) = Actor::spawn(None, DaemonSupervisor, config).await.unwrap();

        let mut connected = Self {
            daemon,
            stopped,
            requests,
            answers,
        };
        let list = connected.next(MEMBERSHIPS_EVENT).await;
        connected.list(&list, "other", None);
        connected.next(REPORT_EVENT).await;
        connected
    }

    /// The next request about checkouts, which must be `event`.
    async fn next(&mut self, event: &str) -> Value {
        let request = tokio::time::timeout(WAIT, self.requests.recv())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {event}"))
            .expect("the daemon is connected");
        assert_eq!(request[3], event, "{request}");
        request
    }

    fn list(&self, request: &Value, project_id: &str, sequence: Option<u64>) {
        let response = json!({"locations": [
            {"project_id": project_id, "generation": "g1", "sequence": sequence}
        ]});
        let answer = json!([
            request[0], request[1], request[2], "phx_reply",
            {"status": "ok", "response": response}
        ]);
        self.answers.send(answer).unwrap();
    }

    /// An observation of `p1` ends that was made when it was served at `root`.
    fn observed(&self, root: &str, sequence: u64) {
        let listed = json!({"locations": [
            {"project_id": "p1", "generation": "g1", "sequence": sequence}
        ]});
        let message = DaemonMessage::CheckoutObserved {
            membership: parse_memberships(&listed).unwrap().remove(0),
            root: Some(root.into()),
            observation: Ok("0123456789abcdef0123456789abcdef01234567".into()),
        };
        self.daemon.cast(message).unwrap();
    }

    fn heartbeat(&self) {
        self.daemon.cast(DaemonMessage::PublishHeartbeat).unwrap();
    }

    async fn stop(self) {
        self.daemon.cast(DaemonMessage::Shutdown).unwrap();
        tokio::time::timeout(WAIT, self.stopped)
            .await
            .expect("the daemon stops")
            .unwrap();
    }
}

/// Pass on what concerns checkouts, and accept everything else.
async fn serve(
    listener: tokio::net::TcpListener,
    requested: mpsc::UnboundedSender<Value>,
    mut answered: mpsc::UnboundedReceiver<Value>,
) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();

    loop {
        let answer = tokio::select! {
            answer = answered.recv() => match answer {
                Some(answer) => answer,
                None => return,
            },
            frame = socket.next() => {
                let Some(Ok(frame)) = frame else { return };
                let Ok(request) = serde_json::from_slice::<Value>(&frame.into_data()) else {
                    continue;
                };
                if request[3] == MEMBERSHIPS_EVENT || request[3] == REPORT_EVENT {
                    let _ = requested.send(request);
                    continue;
                }
                json!([request[0], request[1], request[2], "phx_reply", {"status": "ok"}])
            }
        };
        if socket
            .send(Message::text(answer.to_string()))
            .await
            .is_err()
        {
            return;
        }
    }
}

fn not_ready(sequence: u64) -> Value {
    json!({
        "project_id": "p1", "generation": "g1", "sequence": sequence,
        "ready": false, "revision": null,
    })
}

#[tokio::test]
async fn a_checkout_that_is_no_longer_served_is_not_reported() {
    let mut sacrum = Connected::start().await;

    sacrum.observed("/no/longer/served", 4);

    assert_eq!(sacrum.next(REPORT_EVENT).await[4], not_ready(5));
    sacrum.stop().await;
}

#[tokio::test]
async fn memberships_on_their_way_are_observed_instead() {
    let mut sacrum = Connected::start().await;
    sacrum.heartbeat();
    sacrum.next(MEMBERSHIPS_EVENT).await;

    // Nothing is reported between the two requests.
    sacrum.observed("/no/longer/served", 4);
    sacrum.heartbeat();
    let list = sacrum.next(MEMBERSHIPS_EVENT).await;

    sacrum.list(&list, "p1", Some(4));
    assert_eq!(sacrum.next(REPORT_EVENT).await[4], not_ready(5));
    sacrum.stop().await;
}
