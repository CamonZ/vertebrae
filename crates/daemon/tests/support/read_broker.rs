//! The part of Sacrum that brokers workspace reads, with the rules of its
//! `WorkspaceReads` and `WorkspaceReadChannel`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::Request;
use uuid::Uuid;

pub const CORES: [&str; 2] = [
    "33333333-3333-3333-3333-333333333333",
    "44444444-4444-4444-4444-444444444444",
];
pub const PROJECT: &str = "11111111-1111-1111-1111-111111111111";
pub const TASK: &str = "55555555-5555-5555-5555-555555555555";
pub const USER: &str = "66666666-6666-6666-6666-666666666666";
const WAIT: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct Workspace {
    pub daemon: String,
    pub path: Option<PathBuf>,
}

struct Membership {
    location: Uuid,
    generation: String,
}

struct Connection {
    number: usize,
    offers_reads: bool,
    frames: mpsc::UnboundedSender<Option<Value>>,
}

#[derive(Default)]
pub struct State {
    memberships: BTreeMap<String, Membership>,
    connections: BTreeMap<String, Connection>,
    connected: usize,
    pub workspace: Workspace,
    /// Account event streams daemons joined.
    pub account_joins: usize,
    /// Leave sockets connecting for as long as the client waits.
    pub holds_handshakes: bool,
    pub handshakes_held: usize,
    /// Held handshakes whose client hung up.
    pub handshakes_abandoned: usize,
    /// Keep daemons waiting for the task they look up.
    pub holds_tasks: bool,
    pub lookups_held: usize,
    /// Held lookups whose daemon hung up.
    pub lookups_abandoned: usize,
    /// Reads pushed for a user, and those later cancelled.
    pub pushed: Vec<String>,
    pub cancelled: Vec<String>,
    /// Reads Sacrum no longer waits for. Tests expire them; no clock does.
    pub expired: BTreeSet<String>,
    /// Record cancellations without telling the owner.
    pub withholds_cancellations: bool,
    /// Every answer a daemon sent, by request.
    pub results: BTreeMap<String, Vec<Value>>,
}

impl State {
    pub fn enable(&mut self, core: &str, location: Uuid) {
        let generation = Uuid::new_v4().to_string();
        let membership = Membership {
            location,
            generation,
        };
        self.memberships.insert(core.into(), membership);
    }

    pub fn offers_reads(&self, core: &str) -> bool {
        self.connections
            .get(core)
            .is_some_and(|connection| connection.offers_reads)
    }

    fn cancel(&self, core: &str, id: &str) {
        let cancel = json!({"version": 1, "request_id": id});
        self.push(core, "workspace_read_cancel", cancel);
    }

    fn push(&self, core: &str, event: &str, payload: Value) {
        let frame = json!([null, null, format!("daemon:{core}"), event, payload]);
        self.connections[core].frames.send(Some(frame)).unwrap();
    }

    fn request(&self, core: &str, location: Uuid, operation: &str) -> Value {
        json!({
            "version": 1, "request_id": Uuid::new_v4(), "operation": operation,
            "user_id": USER, "project_id": PROJECT, "task_id": TASK,
            "location_id": location, "daemon_id": core,
            "generation": self.memberships[core].generation,
        })
    }

    /// The request to push for a user's `read`, if its location owns the task.
    fn resolve(&self, read: &Value) -> Option<(String, Value)> {
        let core = self.workspace.daemon.clone();
        let location = self.memberships.get(&core)?.location;
        let is_owner = read["location_id"] == json!(location)
            && read["project_id"] == PROJECT
            && read["task_id"] == TASK
            && read["version"] == 1
            && read.as_object()?.len() == 5;
        if !is_owner || !self.offers_reads(&core) {
            return None;
        }
        let request = self.request(&core, location, read["operation"].as_str()?);
        Some((core, request))
    }

    fn answer_daemon(&mut self, core: &str, event: &str, payload: &Value) -> Value {
        let response = match event {
            "phx_join" => {
                let connection = self.connections.get_mut(core).unwrap();
                connection.offers_reads = payload["workspace_read_version"] == 1;
                json!({})
            }
            "project_locations" => {
                let membership = &self.memberships[core];
                json!({"locations": [{
                    "project_id": PROJECT, "generation": membership.generation, "sequence": null,
                }]})
            }
            "workspace_read_result" => {
                assert_eq!(payload["version"], 1);
                assert!(payload["data"].is_object());
                let id = payload["request_id"].as_str().unwrap().to_owned();
                let answers = self.results.entry(id).or_default();
                answers.push(payload["data"].clone());
                json!({})
            }
            _ => json!({}),
        };
        json!({"status": "ok", "response": response})
    }
}

#[derive(Clone)]
pub struct Broker {
    pub url: String,
    state: watch::Sender<Arc<Mutex<State>>>,
}

impl Broker {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let broker = Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            state: watch::Sender::new(Arc::default()),
        };
        let serving = broker.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serving.clone().serve(stream));
            }
        });
        broker
    }

    pub fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let mut changed = None;
        self.state
            .send_modify(|state| changed = Some(change(&mut state.lock().unwrap())));
        changed.unwrap()
    }

    pub async fn until(&self, what: &str, done: impl Fn(&State) -> bool) {
        let mut changes = self.state.subscribe();
        let reached = changes.wait_for(|state| done(&state.lock().unwrap()));
        let reached = tokio::time::timeout(WAIT, reached).await.is_ok();
        assert!(reached, "timed out waiting for {what}");
    }

    pub fn assign(&self, core: &str, path: Option<&Path>) {
        self.change(|state| {
            state.workspace = Workspace {
                daemon: core.into(),
                path: path.map(Path::to_path_buf),
            }
        });
    }

    /// Keep daemons waiting for the task they look up.
    pub fn hold_tasks(&self, held: bool) {
        self.change(|state| state.holds_tasks = held);
    }

    pub fn request(&self, core: &str, location: Uuid, operation: &str) -> Value {
        self.change(|state| state.request(core, location, operation))
    }

    pub fn push(&self, core: &str, event: &str, payload: Value) {
        self.change(|state| state.push(core, event, payload));
    }

    /// Push `request` unchecked and return the daemon's answer.
    pub async fn ask(&self, core: &str, request: Value) -> Value {
        let id = request["request_id"].as_str().unwrap().to_owned();
        self.push(core, "workspace_read", request);
        self.until("an answer", |state| state.results.contains_key(&id))
            .await;
        self.change(|state| state.results[&id][0].clone())
    }

    pub fn cancel(&self, core: &str, id: &str) {
        self.change(|state| state.cancel(core, id));
    }

    /// Wait until the daemon handled everything pushed to it so far.
    ///
    /// It handles its messages in order and refuses a read meant for another
    /// daemon on the spot, so that refusal follows all earlier messages.
    pub async fn settle(&self, core: &str) {
        let mut probe = self.change(|state| {
            let location = state.memberships[core].location;
            state.request(core, location, "changes")
        });
        probe["daemon_id"] = json!(Uuid::nil());
        let id = probe["request_id"].as_str().unwrap().to_owned();

        let answer = self.ask(core, probe).await;
        assert_eq!(answer["outcome"]["value"], "out_of_scope", "{answer}");
        self.change(|state| state.results.remove(&id));
    }

    pub async fn reconnect(&self, core: &str) {
        let before = self.change(|state| {
            let connection = &state.connections[core];
            connection.frames.send(None).unwrap();
            connection.number
        });
        self.until("the core to reconnect", |state| {
            state.offers_reads(core) && state.connections[core].number > before
        })
        .await;
    }

    async fn serve(self, stream: TcpStream) {
        let mut head = [0; 1024];
        let read = stream.peek(&mut head).await.unwrap_or(0);
        if String::from_utf8_lossy(&head[..read]).starts_with("GET /socket") {
            self.serve_socket(stream).await;
        } else {
            self.serve_graphql(stream).await;
        }
    }

    #[expect(
        clippy::result_large_err,
        reason = "tungstenite fixes the handshake callback's error type"
    )]
    async fn serve_socket(self, mut stream: TcpStream) {
        let is_held = self.change(|state| {
            state.handshakes_held += usize::from(state.holds_handshakes);
            state.holds_handshakes
        });
        if is_held {
            hung_up(&mut stream).await;
            self.change(|state| state.handshakes_abandoned += 1);
            return;
        }

        let mut core = None;
        let accepted =
            tokio_tungstenite::accept_hdr_async(stream, |request: &Request, response| {
                let query = request.uri().query().unwrap();
                core = CORES.into_iter().find(|core| query.contains(core));
                Ok(response)
            });
        let Ok(mut socket) = accepted.await else {
            return;
        };

        let (frames, mut outgoing) = mpsc::unbounded_channel();
        let number = self.change(|state| {
            state.connected += 1;
            if let Some(core) = core {
                let connection = Connection {
                    number: state.connected,
                    offers_reads: false,
                    frames: frames.clone(),
                };
                state.connections.insert(core.into(), connection);
            }
            state.connected
        });

        // Dropping the socket's tasks cancels its reads, as leaving would.
        let mut reads = tokio::task::JoinSet::new();
        loop {
            let frame = tokio::select! {
                frame = outgoing.recv() => frame.flatten(),
                frame = socket.next() => match frame {
                    Some(Ok(Message::Text(text))) => {
                        let message: Value = serde_json::from_str(&text).unwrap();
                        let event = message[3].as_str().unwrap().to_owned();
                        if message[2] == "phoenix" {
                            continue;
                        }
                        if event == "read" {
                            reads.spawn(self.clone().broker_read(message, frames.clone()));
                            continue;
                        }
                        let reply = match core {
                            Some(core) => self.change(|state| {
                                state.answer_daemon(core, &event, &message[4])
                            }),
                            None => self.change(|state| {
                                let is_account_join =
                                    event == "phx_join" && message[2] == "accounts:me";
                                state.account_joins += usize::from(is_account_join);
                                json!({"status": "ok", "response": {}})
                            }),
                        };
                        Some(json!([message[0], message[1], message[2], "phx_reply", reply]))
                    }
                    Some(Ok(Message::Close(_)) | Err(_)) | None => None,
                    Some(Ok(_)) => continue,
                },
            };
            let Some(frame) = frame else { break };
            if socket.send(Message::text(frame.to_string())).await.is_err() {
                break;
            }
        }
        if let Some(core) = core {
            self.change(|state| {
                if state.connections[core].number == number {
                    state.connections.remove(core);
                }
            });
        }
    }

    async fn broker_read(self, message: Value, frames: mpsc::UnboundedSender<Option<Value>>) {
        let reply =
            |payload: Value| json!([message[0], message[1], message[2], "phx_reply", payload]);
        let refusal =
            |reason: &str| reply(json!({"status": "error", "response": {"reason": reason}}));
        let Some((core, request)) = self.change(|state| state.resolve(&message[4])) else {
            let _ = frames.send(Some(refusal("unavailable")));
            return;
        };

        let id = request["request_id"].as_str().unwrap().to_owned();
        self.change(|state| {
            state.push(&core, "workspace_read", request);
            state.pushed.push(id.clone());
        });
        let mut pending = Pending {
            broker: &self,
            core: &core,
            id: &id,
            answered: false,
        };
        let mut changes = self.state.subscribe();
        let _ = changes
            .wait_for(|state| {
                let state = state.lock().unwrap();
                state.expired.contains(&id) || state.results.contains_key(&id)
            })
            .await;

        let is_expired = self.change(|state| state.expired.contains(&id));
        let frame = if is_expired {
            refusal("timeout")
        } else {
            pending.answered = true;
            let data = self.change(|state| state.results[&id][0].clone());
            reply(json!({"status": "ok", "response": {"data": data}}))
        };
        let _ = frames.send(Some(frame));
    }

    /// Wait while lookups are held. False once the daemon gave this one up.
    async fn may_look_up(&self, stream: &mut TcpStream) -> bool {
        let is_held = self.change(|state| {
            state.lookups_held += usize::from(state.holds_tasks);
            state.holds_tasks
        });
        if !is_held {
            return true;
        }

        let mut changes = self.state.subscribe();
        tokio::select! {
            _ = changes.wait_for(|state| !state.lock().unwrap().holds_tasks) => true,
            () = hung_up(stream) => {
                self.change(|state| state.lookups_abandoned += 1);
                false
            }
        }
    }

    async fn serve_graphql(self, mut stream: TcpStream) {
        let mut request = Vec::new();
        let body = loop {
            if stream.read_buf(&mut request).await.unwrap_or(0) == 0 {
                return;
            }
            let text = String::from_utf8_lossy(&request);
            let Some((_, body)) = text.split_once("\r\n\r\n") else {
                continue;
            };
            if let Ok(body) = serde_json::from_str::<Value>(body) {
                break body;
            }
        };

        let query = body["query"].as_str().unwrap();
        let answer = if query.contains("query GetTaskWorkspace") {
            if !self.may_look_up(&mut stream).await {
                return;
            }
            self.change(|state| {
                json!({"data": {"task": {
                    "project_id": PROJECT,
                    "workspace": {
                        "daemon_id": state.workspace.daemon,
                        "worktree_path": state.workspace.path,
                    },
                }}})
            })
        } else {
            json!({"errors": [{"message": "not served here"}]})
        }
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
            answer.len()
        );
        let _ = stream.write_all(response.as_bytes()).await;
    }
}

/// Wait until the other side closes `stream`, ignoring what it still sends.
async fn hung_up(stream: &mut TcpStream) {
    let mut ignored = [0; 1024];
    while stream.read(&mut ignored).await.unwrap_or(0) > 0 {}
}

/// A read a user waits for. Ending without an answer cancels it at the owner.
struct Pending<'a> {
    broker: &'a Broker,
    core: &'a str,
    id: &'a str,
    answered: bool,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if self.answered {
            return;
        }
        self.broker.change(|state| {
            state.cancelled.push(self.id.to_owned());
            if state.connections.contains_key(self.core) && !state.withholds_cancellations {
                state.cancel(self.core, self.id);
            }
        });
    }
}
