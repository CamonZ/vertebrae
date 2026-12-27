//! Client for the daemon's authenticated loopback API, speaking the same
//! WebSocket protocol as the GUI.
//!
//! Every wait is bounded. Errors carry only frame types, topics, IDs, and error
//! codes, never payloads, the discovery descriptor, or its bearer token.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::path::Path;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::time::{Instant, timeout_at};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};
use vertebrae_daemon::local_server::{
    LocalServerDescriptor, LocalServerRequest, LocalServerResponse, LocalServerResult,
    WsClientFrame, WsEventPayload, WsServerFrame, WsTopic, resolve_discovery_path,
};
use vertebrae_sacrum_realtime::RealtimeUpdate;

const CONNECT_LIMIT: Duration = Duration::from_secs(10);
const REPLY_LIMIT: Duration = Duration::from_secs(30);
/// Frame summaries kept for diagnostics.
const TRACE_LEN: usize = 40;

/// Where one daemon process serves its API, and the credential for it.
#[derive(Clone)]
pub struct LocalApiEndpoint(LocalServerDescriptor);

impl fmt::Debug for LocalApiEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalApiEndpoint")
            .field("pid", &self.0.pid)
            .field("port", &self.0.port)
            .field("boot_epoch", &self.0.boot_epoch)
            .finish_non_exhaustive()
    }
}

impl LocalApiEndpoint {
    /// Wait for the descriptor that process `pid` publishes in `data_dir`.
    pub async fn discover(
        data_dir: &Path,
        pid: u32,
        limit: Duration,
    ) -> Result<Self, LocalApiError> {
        let path = resolve_discovery_path(data_dir);
        let deadline = Instant::now() + limit;
        loop {
            // Parse errors can quote the file, so only the category is kept.
            let problem = match std::fs::read(&path) {
                Err(error) => format!("unreadable: {}", error.kind()),
                Ok(body) => match serde_json::from_slice::<LocalServerDescriptor>(&body) {
                    Err(error) => format!("malformed: {:?}", error.classify()),
                    Ok(descriptor) if descriptor.pid == pid => return Ok(Self(descriptor)),
                    Ok(_) => "left by another process".to_string(),
                },
            };
            if Instant::now() >= deadline {
                return Err(LocalApiError::Discovery { limit, problem });
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// This endpoint addressed with the credential of `other`.
    pub fn with_credential_of(&self, other: &Self) -> Self {
        let mut descriptor = self.0.clone();
        descriptor.bearer_token.clone_from(&other.0.bearer_token);
        Self(descriptor)
    }

    pub fn boot_epoch(&self) -> u64 {
        self.0.boot_epoch
    }

    pub fn protocol_version(&self) -> u32 {
        self.0.protocol_version
    }

    pub fn ws_url(&self) -> &str {
        &self.0.ws_url
    }

    /// Whether `text` contains this endpoint's bearer token.
    pub fn is_leaked_by(&self, text: &str) -> bool {
        text.contains(&self.0.bearer_token)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LocalApiError {
    #[error("no local API descriptor within {limit:?}: {problem}")]
    Discovery { limit: Duration, problem: String },
    #[error("could not connect to the local API: {0}")]
    Connect(String),
    #[error("the local API rejected the credential: {code}")]
    Unauthorized { code: String },
    #[error("local API request failed: {code}: {message}")]
    Rpc { code: String, message: String },
    #[error("the local API broke its protocol: {problem}\nframes: {frames:#?}")]
    Protocol {
        problem: String,
        frames: Vec<String>,
    },
    #[error("the local API closed the connection\nframes: {frames:#?}")]
    Closed { frames: Vec<String> },
    #[error("no {waiting_for} within {limit:?}\nframes: {frames:#?}")]
    Timeout {
        waiting_for: String,
        limit: Duration,
        frames: Vec<String>,
    },
}

/// Identifies one request sent on a connection.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RpcId(String);

struct Wait {
    waiting_for: String,
    limit: Duration,
    deadline: Instant,
}

impl Wait {
    fn new(waiting_for: impl Into<String>, limit: Duration) -> Self {
        Self {
            waiting_for: waiting_for.into(),
            limit,
            deadline: Instant::now() + limit,
        }
    }
}

/// An authenticated connection. Replies and events are buffered as they
/// arrive, so either can be awaited in any order.
pub struct LocalApiClient {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    /// `(boot_epoch, protocol_version)` from `AuthOk`.
    session: Option<(u64, u32)>,
    subscribed: HashSet<WsTopic>,
    next_id: u64,
    pending: HashSet<String>,
    replies: HashMap<String, LocalServerResponse>,
    events: VecDeque<WsEventPayload>,
    trace: VecDeque<String>,
}

impl LocalApiClient {
    /// Connect and authenticate, returning once the daemon sends `AuthOk`.
    pub async fn connect(endpoint: &LocalApiEndpoint) -> Result<Self, LocalApiError> {
        let wait = Wait::new("auth_ok", CONNECT_LIMIT);
        let (socket, _) = timeout_at(wait.deadline, connect_async(endpoint.ws_url()))
            .await
            .map_err(|_| LocalApiError::Connect("timed out".to_string()))?
            .map_err(|error| LocalApiError::Connect(error.to_string()))?;
        let mut client = Self {
            socket,
            session: None,
            subscribed: HashSet::new(),
            next_id: 0,
            pending: HashSet::new(),
            replies: HashMap::new(),
            events: VecDeque::new(),
            trace: VecDeque::new(),
        };
        client
            .send(&WsClientFrame::Auth {
                token: endpoint.0.bearer_token.clone(),
            })
            .await?;
        while client.session.is_none() {
            client.receive(&wait).await?;
        }
        Ok(client)
    }

    /// Boot epoch and protocol version the daemon acknowledged at sign-in.
    pub fn session(&self) -> (u64, u32) {
        self.session.expect("connected clients are authenticated")
    }

    /// Subscribe and wait for the daemon's acknowledgement.
    pub async fn subscribe(&mut self, topic: WsTopic) -> Result<(), LocalApiError> {
        let wait = Wait::new(format!("subscribed {topic:?}"), REPLY_LIMIT);
        self.send(&WsClientFrame::Subscribe { topic }).await?;
        while !self.subscribed.contains(&topic) {
            self.receive(&wait).await?;
        }
        Ok(())
    }

    /// Subscribe to realtime and wait until the daemon has joined Sacrum's
    /// account channel. Changes made after this returns produce events.
    pub async fn subscribe_realtime(&mut self) -> Result<(), LocalApiError> {
        self.subscribe(WsTopic::Realtime).await?;
        let wait = Wait::new("Sacrum realtime connection", REPLY_LIMIT);
        loop {
            let status = self.rpc(LocalServerRequest::RealtimeStatus).await?;
            if matches!(status, LocalServerResult::RealtimeStatus(status) if status.connected) {
                return Ok(());
            }
            if Instant::now() >= wait.deadline {
                return Err(self.timed_out(&wait));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Send a request without waiting for its reply.
    pub async fn send_rpc(&mut self, request: LocalServerRequest) -> Result<RpcId, LocalApiError> {
        self.next_id += 1;
        let id = format!("rpc-{}", self.next_id);
        self.pending.insert(id.clone());
        self.send(&WsClientFrame::Rpc {
            id: id.clone(),
            request: Box::new(request),
        })
        .await?;
        Ok(RpcId(id))
    }

    /// Wait for the reply to `id`, buffering whatever arrives before it.
    pub async fn reply(&mut self, id: RpcId) -> Result<LocalServerResult, LocalApiError> {
        let wait = Wait::new(format!("reply to {}", id.0), REPLY_LIMIT);
        loop {
            match self.replies.remove(&id.0) {
                Some(LocalServerResponse::Ok { data }) => return Ok(*data),
                Some(LocalServerResponse::Error { error }) => {
                    return Err(LocalApiError::Rpc {
                        code: error.code,
                        message: error.message,
                    });
                }
                None => self.receive(&wait).await?,
            }
        }
    }

    pub async fn rpc(
        &mut self,
        request: LocalServerRequest,
    ) -> Result<LocalServerResult, LocalApiError> {
        let id = self.send_rpc(request).await?;
        self.reply(id).await
    }

    /// Whether an event accepted by `matches` has arrived and is still unread.
    pub fn has_buffered_event<T>(&self, matches: impl FnMut(&WsEventPayload) -> Option<T>) -> bool {
        self.events.iter().find_map(matches).is_some()
    }

    /// Take the first event `matches` accepts, starting with those already
    /// buffered. Other events stay buffered in arrival order.
    ///
    /// `waiting_for` is printed when the wait fails; name the event and entity
    /// ID, not content.
    pub async fn wait_for_event<T>(
        &mut self,
        waiting_for: &str,
        limit: Duration,
        mut matches: impl FnMut(&WsEventPayload) -> Option<T>,
    ) -> Result<T, LocalApiError> {
        let wait = Wait::new(waiting_for, limit);
        let mut checked = 0;
        loop {
            while let Some(event) = self.events.get(checked) {
                if let Some(found) = matches(event) {
                    self.events.remove(checked);
                    return Ok(found);
                }
                checked += 1;
            }
            self.receive(&wait).await?;
        }
    }

    /// Wait for the daemon to end this connection.
    pub async fn wait_closed(&mut self, limit: Duration) -> Result<(), LocalApiError> {
        let wait = Wait::new("connection close", limit);
        loop {
            match self.receive(&wait).await {
                Ok(()) => {}
                Err(LocalApiError::Closed { .. }) => return Ok(()),
                Err(error) => return Err(error),
            }
        }
    }

    async fn send(&mut self, frame: &WsClientFrame) -> Result<(), LocalApiError> {
        let text = serde_json::to_string(frame).expect("client frames serialize");
        self.socket
            .send(Message::Text(text))
            .await
            .map_err(|_| self.closed())
    }

    /// Read one message before the deadline and file its content.
    async fn receive(&mut self, wait: &Wait) -> Result<(), LocalApiError> {
        let text = match timeout_at(wait.deadline, self.socket.next()).await {
            Err(_) => return Err(self.timed_out(wait)),
            Ok(None | Some(Err(_) | Ok(Message::Close(_)))) => return Err(self.closed()),
            Ok(Some(Ok(Message::Text(text)))) => text,
            Ok(Some(Ok(_))) => return Ok(()),
        };
        let summary = summarize(&text);
        if self.trace.len() == TRACE_LEN {
            self.trace.pop_front();
        }
        self.trace.push_back(summary);
        let Ok(frame) = serde_json::from_str::<WsServerFrame>(&text) else {
            return Err(self.protocol("undecodable frame"));
        };
        self.file(frame)
    }

    fn file(&mut self, frame: WsServerFrame) -> Result<(), LocalApiError> {
        match frame {
            WsServerFrame::AuthOk {
                boot_epoch,
                protocol_version,
            } => self.session = Some((boot_epoch, protocol_version)),
            WsServerFrame::AuthError { error } => {
                return Err(LocalApiError::Unauthorized { code: error.code });
            }
            WsServerFrame::Subscribed { topic } => {
                self.subscribed.insert(topic);
            }
            WsServerFrame::Unsubscribed { topic } => {
                self.subscribed.remove(&topic);
            }
            WsServerFrame::RpcResult { id, response } => {
                if !self.pending.remove(&id) {
                    return Err(self.protocol("reply to an unknown or answered request"));
                }
                self.replies.insert(id, *response);
            }
            WsServerFrame::Event { event } => self.events.push_back(event),
            WsServerFrame::Pong => {}
            WsServerFrame::Error { .. } => return Err(self.protocol("error frame")),
        }
        Ok(())
    }

    fn frames(&self) -> Vec<String> {
        self.trace.iter().cloned().collect()
    }

    fn closed(&self) -> LocalApiError {
        LocalApiError::Closed {
            frames: self.frames(),
        }
    }

    fn timed_out(&self, wait: &Wait) -> LocalApiError {
        LocalApiError::Timeout {
            waiting_for: wait.waiting_for.clone(),
            limit: wait.limit,
            frames: self.frames(),
        }
    }

    fn protocol(&self, problem: &str) -> LocalApiError {
        LocalApiError::Protocol {
            problem: problem.to_string(),
            frames: self.frames(),
        }
    }
}

/// Describe a frame by the fields that name its type, and nothing else.
fn summarize(text: &str) -> String {
    const NAMES: [&str; 11] = [
        "/type",
        "/topic",
        "/id",
        "/error/code",
        "/response/status",
        "/response/data/kind",
        "/response/error/code",
        "/event/topic",
        "/event/payload/kind",
        "/event/payload/data/event_kind",
        "/event/payload/event/event_name",
    ];
    let Ok(frame) = serde_json::from_str::<Value>(text) else {
        return format!("{} bytes that are not JSON", text.len());
    };
    NAMES
        .iter()
        .filter_map(|pointer| frame.pointer(pointer)?.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Decode the body of a Sacrum change event called `name`, such as
/// `task-changed-event`.
pub fn projected<T: DeserializeOwned>(event: &WsEventPayload, name: &str) -> Option<T> {
    let WsEventPayload::Realtime(RealtimeUpdate::Projected { event, .. }) = event else {
        return None;
    };
    if event.event_name != name {
        return None;
    }
    serde_json::from_str(&event.body).ok()
}
