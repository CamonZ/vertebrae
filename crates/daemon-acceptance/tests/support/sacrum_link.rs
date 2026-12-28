//! A TCP relay between a daemon and Sacrum that a scenario can cut.
//!
//! It cuts HTTP and WebSocket traffic together and records which catalog
//! entities the daemon wrote, never their payloads or credentials.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::{AbortHandle, JoinSet};

/// A catalog request the daemon sent, in the order Sacrum received it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogRequest {
    /// A chat or review thread write.
    Write { project: String, entity: String },
    /// A page of the project's review threads.
    ReadThreads { project: String },
}

struct Shared {
    up: watch::Sender<bool>,
    requests: Mutex<Vec<CatalogRequest>>,
    /// Cut the link instead of returning Sacrum's reply to a write of this entity.
    lose_reply_to: Mutex<Option<String>>,
}

/// Relays connections to Sacrum while up. Cutting it ends the open ones and
/// turns new ones away. Dropping it ends the relay.
pub struct SacrumLink {
    url: String,
    shared: Arc<Shared>,
    listener: AbortHandle,
}

impl SacrumLink {
    /// Relay to the host and port of `sacrum_url`.
    pub async fn open(sacrum_url: &str) -> Self {
        let upstream = sacrum_url
            .strip_prefix("http://")
            .expect("acceptance Sacrum uses HTTP")
            .trim_end_matches('/')
            .to_owned();
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind Sacrum relay");
        let address = listener.local_addr().expect("Sacrum relay address");
        let shared = Arc::new(Shared {
            up: watch::Sender::new(true),
            requests: Mutex::default(),
            lose_reply_to: Mutex::default(),
        });
        let task = tokio::spawn(accept(listener, upstream, shared.clone()));
        Self {
            url: format!("http://{address}"),
            shared,
            listener: task.abort_handle(),
        }
    }

    pub fn url(&self) -> String {
        self.url.clone()
    }

    pub fn cut(&self) {
        self.shared.up.send_replace(false);
    }

    pub fn restore(&self) {
        self.shared.up.send_replace(true);
    }

    pub fn is_up(&self) -> bool {
        *self.shared.up.borrow()
    }

    /// Let Sacrum process the next write of `entity`, but cut the link before
    /// its reply reaches the daemon.
    pub fn lose_reply_to(&self, entity: &str) {
        *self.shared.lose_reply_to.lock().expect("relay lock") = Some(entity.to_owned());
    }

    pub fn requests(&self) -> Vec<CatalogRequest> {
        self.shared.requests.lock().expect("relay lock").clone()
    }
}

impl Drop for SacrumLink {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

async fn accept(listener: TcpListener, upstream: String, shared: Arc<Shared>) {
    let mut up = shared.up.subscribe();
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            _ = up.changed() => {
                if !*up.borrow_and_update() {
                    connections.abort_all();
                }
            }
            incoming = listener.accept() => {
                let (daemon, _) = incoming.expect("accept daemon connection");
                if *up.borrow() {
                    connections.spawn(relay(daemon, upstream.clone(), shared.clone()));
                }
            }
            _ = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

async fn relay(daemon: TcpStream, upstream: String, shared: Arc<Shared>) {
    let Ok(sacrum) = TcpStream::connect(upstream).await else {
        return;
    };
    let (daemon_rx, daemon_tx) = daemon.into_split();
    let (sacrum_rx, sacrum_tx) = sacrum.into_split();
    let lose_reply = AtomicBool::new(false);
    // An error on either side drops both sockets.
    let _ = tokio::try_join!(
        forward_requests(daemon_rx, sacrum_tx, &shared, &lose_reply),
        forward_replies(sacrum_rx, daemon_tx, &shared, &lose_reply),
    );
}

async fn forward_requests(
    mut daemon: OwnedReadHalf,
    mut sacrum: OwnedWriteHalf,
    shared: &Shared,
    lose_reply: &AtomicBool,
) -> io::Result<()> {
    let mut parser = RequestParser::default();
    let mut buffer = [0; 8192];
    loop {
        let count = daemon.read(&mut buffer).await?;
        if count == 0 {
            return sacrum.shutdown().await;
        }
        for request in parser.push(&buffer[..count]) {
            if let CatalogRequest::Write { entity, .. } = &request {
                let mut target = shared.lose_reply_to.lock().expect("relay lock");
                if target.as_ref() == Some(entity) {
                    *target = None;
                    lose_reply.store(true, Ordering::Release);
                }
            }
            shared.requests.lock().expect("relay lock").push(request);
        }
        sacrum.write_all(&buffer[..count]).await?;
    }
}

async fn forward_replies(
    mut sacrum: OwnedReadHalf,
    mut daemon: OwnedWriteHalf,
    shared: &Shared,
    lose_reply: &AtomicBool,
) -> io::Result<()> {
    let mut buffer = [0; 8192];
    loop {
        let count = sacrum.read(&mut buffer).await?;
        if count == 0 {
            return daemon.shutdown().await;
        }
        if lose_reply.load(Ordering::Acquire) {
            shared.up.send_replace(false);
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        daemon.write_all(&buffer[..count]).await?;
    }
}

/// Reads catalog requests out of one HTTP/1.1 connection's byte stream.
#[derive(Default)]
struct RequestParser {
    buffer: Vec<u8>,
    /// The connection became a WebSocket and carries no more HTTP requests.
    upgraded: bool,
}

impl RequestParser {
    fn push(&mut self, bytes: &[u8]) -> Vec<CatalogRequest> {
        if self.upgraded {
            return Vec::new();
        }
        self.buffer.extend_from_slice(bytes);
        let mut found = Vec::new();
        while let Some(head_len) = self.buffer.windows(4).position(|end| end == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&self.buffer[..head_len]).to_ascii_lowercase();
            let header = |name: &str| {
                head.lines()
                    .filter_map(|line| line.split_once(':'))
                    .find_map(|(key, value)| (key == name).then(|| value.trim()))
            };
            if header("upgrade").is_some() {
                self.upgraded = true;
                self.buffer.clear();
                break;
            }
            let body_len = header("content-length")
                .map_or(0, |length| length.parse().expect("valid content length"));
            let start = head_len + 4;
            let Some(body) = self.buffer.get(start..start + body_len) else {
                break;
            };
            found.extend(catalog_request(body));
            self.buffer.drain(..start + body_len);
        }
        found
    }
}

fn catalog_request(body: &[u8]) -> Option<CatalogRequest> {
    let body: Value = serde_json::from_slice(body).ok()?;
    let query = body["query"].as_str()?;
    let variable = |name: &str| body["variables"][name].as_str().map(str::to_owned);
    if query.contains("putChatCatalog(") || query.contains("putReviewThread(") {
        return Some(CatalogRequest::Write {
            project: variable("p")?,
            entity: variable("c")?,
        });
    }
    query
        .contains("reviewThreads(")
        .then(|| variable("p"))
        .flatten()
        .map(|project| CatalogRequest::ReadThreads { project })
}
