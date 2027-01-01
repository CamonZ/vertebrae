//! Unified Phoenix V2 WebSocket channel transport for Sacrum.
//!
//! Shared by both `vtb-daemon` (enrolled `daemon:<id>` channel) and the
//! account realtime client (`accounts:me` channel).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures::sink::SinkExt;
use futures::stream::{SplitSink, SplitStream, StreamExt};
use tokio::sync::Mutex as AsyncMutex;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

/// Default heartbeat interval (30 seconds, matching Phoenix protocol).
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
/// Default initial reconnect backoff delay.
pub const INITIAL_RECONNECT_DELAY: Duration = Duration::from_millis(100);
/// Default maximum reconnect backoff delay.
pub const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);

/// Compute the next exponential backoff delay by doubling `current`, capped at `max`.
pub fn next_backoff(current: Duration, max: Duration) -> Duration {
    current.saturating_mul(2).min(max)
}

/// A parsed Phoenix V2 channel message: `[join_ref, ref, topic, event, payload]`.
#[derive(Debug, Clone, PartialEq)]
pub struct PhoenixMessage {
    /// The `join_ref` field (may be null).
    pub join_ref: Option<String>,
    /// The `ref` field (may be null).
    pub msg_ref: Option<String>,
    /// The channel topic (e.g. `daemon:<id>` or `accounts:me`).
    pub topic: String,
    /// The event name (e.g. `run_step`, `task_updated`, `phx_reply`).
    pub event: String,
    /// The JSON payload.
    pub payload: serde_json::Value,
}

impl PhoenixMessage {
    /// Parse a raw JSON text frame into a `PhoenixMessage`.
    pub fn parse(text: &str) -> Result<Self, PhoenixError> {
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|e| PhoenixError::Protocol(e.to_string()))?;

        let arr = value
            .as_array()
            .ok_or_else(|| PhoenixError::Protocol("expected JSON array".to_string()))?;

        if arr.len() < 5 {
            return Err(PhoenixError::Protocol(format!(
                "expected 5 elements, got {}",
                arr.len()
            )));
        }

        Ok(Self {
            join_ref: arr[0].as_str().map(String::from),
            msg_ref: arr[1].as_str().map(String::from),
            topic: arr[2]
                .as_str()
                .ok_or_else(|| PhoenixError::Protocol("missing topic".to_string()))?
                .to_string(),
            event: arr[3]
                .as_str()
                .ok_or_else(|| PhoenixError::Protocol("missing event".to_string()))?
                .to_string(),
            payload: arr[4].clone(),
        })
    }

    /// Returns true if this is a Phoenix internal event (`phx_reply`, `phx_error`, `phx_close`).
    pub fn is_phoenix_internal(&self) -> bool {
        matches!(self.event.as_str(), "phx_reply" | "phx_error" | "phx_close")
    }

    /// Extract the daemon ID if this message targets `daemon:<id>`.
    pub fn daemon_id(&self) -> Option<&str> {
        self.topic.strip_prefix("daemon:")
    }
}

/// Errors from the Phoenix WebSocket transport layer.
#[derive(Debug, thiserror::Error)]
pub enum PhoenixError {
    #[error("WebSocket error: {0}")]
    WebSocket(Box<tokio_tungstenite::tungstenite::Error>),

    #[error("Protocol error: {0}")]
    Protocol(String),

    #[error("WebSocket connection timed out")]
    ConnectionTimeout,

    #[error("Connection closed")]
    ConnectionClosed,

    #[error("URL error: {0}")]
    Url(#[from] url::ParseError),

    #[error("Phoenix authentication was rejected")]
    AuthenticationRejected,

    #[error("standalone daemon identity was not found or deregistered")]
    StandaloneDaemonNotFound,

    #[error("standalone daemon channel is not joined")]
    DaemonChannelNotJoined,
}

impl From<tokio_tungstenite::tungstenite::Error> for PhoenixError {
    fn from(err: tokio_tungstenite::tungstenite::Error) -> Self {
        Self::WebSocket(Box::new(err))
    }
}

pub type WsStream = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;
pub type WsSink = SplitSink<WsStream, Message>;
pub type WsReader = SplitStream<WsStream>;

#[derive(Debug, Clone)]
struct JoinedChannel {
    join_ref: String,
}

type JoinedChannels = Arc<AsyncMutex<HashMap<String, JoinedChannel>>>;

/// A connected Phoenix WebSocket that can join/leave channels and read messages.
pub struct PhoenixSocket {
    writer: Arc<AsyncMutex<WsSink>>,
    reader: AsyncMutex<Option<WsReader>>,
    joined_channels: JoinedChannels,
    heartbeat_handle: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl PhoenixSocket {
    /// Connect using Sacrum's stable daemon identity and reconnect credential.
    pub async fn connect_daemon(
        base_url: &str,
        daemon_id: &str,
        access_token: &str,
    ) -> Result<Self, PhoenixError> {
        let ws_url = socket_url(
            base_url,
            [("daemon_id", daemon_id), ("access_token", access_token)],
        )?;
        Self::connect_url(ws_url).await
    }

    /// Connect using an account API token (for `accounts:me` realtime streams).
    pub async fn connect_account(base_url: &str, api_token: &str) -> Result<Self, PhoenixError> {
        let ws_url = socket_url(base_url, [("token", api_token)])?;
        Self::connect_url(ws_url).await
    }

    async fn connect_url(ws_url: url::Url) -> Result<Self, PhoenixError> {
        let mut safe_url = ws_url.clone();
        safe_url.set_query(None);
        tracing::info!("Connecting to Phoenix WebSocket at {}", safe_url);

        let (socket, _response) = tokio::time::timeout(
            Duration::from_secs(15),
            tokio_tungstenite::connect_async(ws_url.as_str()),
        )
        .await
        .map_err(|_| PhoenixError::ConnectionTimeout)?
        .map_err(map_handshake_error)?;
        let (write, read) = socket.split();

        let writer = Arc::new(AsyncMutex::new(write));
        let joined_channels: JoinedChannels = Arc::new(AsyncMutex::new(HashMap::new()));
        let heartbeat_handle = spawn_heartbeat_task(Arc::clone(&writer));

        Ok(Self {
            writer,
            reader: AsyncMutex::new(Some(read)),
            joined_channels,
            heartbeat_handle: std::sync::Mutex::new(Some(heartbeat_handle)),
        })
    }

    /// Join the standalone daemon identity channel.
    pub async fn join_daemon(
        &self,
        daemon_id: &str,
        join_payload: serde_json::Value,
    ) -> Result<String, PhoenixError> {
        self.send_join(&format!("daemon:{daemon_id}"), join_payload)
            .await
    }

    /// Join any Phoenix channel topic with the given join payload.
    pub async fn join_topic(
        &self,
        topic: &str,
        join_payload: serde_json::Value,
    ) -> Result<(String, String), PhoenixError> {
        let join_ref = next_ref();
        let msg_ref = next_ref();
        let join_msg = serde_json::json!([join_ref, msg_ref, topic, "phx_join", join_payload]);
        tracing::info!("Joining channel: {}", topic);
        self.writer
            .lock()
            .await
            .send(Message::Text(join_msg.to_string().into()))
            .await?;
        self.joined_channels.lock().await.insert(
            topic.to_string(),
            JoinedChannel {
                join_ref: join_ref.clone(),
            },
        );
        Ok((join_ref, msg_ref))
    }

    /// Leave a previously joined Phoenix channel topic.
    pub async fn leave_topic(&self, topic: &str) -> Result<(), PhoenixError> {
        let Some(joined) = self.joined_channels.lock().await.remove(topic) else {
            return Ok(());
        };
        let msg_ref = next_ref();
        let leave_msg = serde_json::json!([joined.join_ref, msg_ref, topic, "phx_leave", {}]);
        self.writer
            .lock()
            .await
            .send(Message::Text(leave_msg.to_string().into()))
            .await?;
        Ok(())
    }

    async fn send_join(
        &self,
        topic: &str,
        join_payload: serde_json::Value,
    ) -> Result<String, PhoenixError> {
        let (_join_ref, msg_ref) = self.join_topic(topic, join_payload).await?;
        Ok(msg_ref)
    }

    /// Publish a daemon event without logging its potentially sensitive payload.
    /// Returns the message reference its reply carries.
    pub async fn send_daemon_event(
        &self,
        event: &str,
        payload: serde_json::Value,
    ) -> Result<String, PhoenixError> {
        if !matches!(
            event,
            "report"
                | "heartbeat"
                | "project_locations"
                | "checkout_report"
                | "inventory_open"
                | "checkout_inventory"
                | "workspace_read_result"
        ) {
            return Err(PhoenixError::Protocol(format!(
                "unsupported daemon event: {event}"
            )));
        }

        let topic = self
            .joined_channels
            .lock()
            .await
            .keys()
            .find(|topic| topic.starts_with("daemon:"))
            .cloned()
            .ok_or(PhoenixError::DaemonChannelNotJoined)?;
        self.push(&topic, event, payload).await
    }

    /// Push an event on a joined topic without logging its payload. Returns the
    /// message reference its reply carries.
    pub async fn push(
        &self,
        topic: &str,
        event: &str,
        payload: serde_json::Value,
    ) -> Result<String, PhoenixError> {
        let join_ref = self
            .joined_channels
            .lock()
            .await
            .get(topic)
            .map(|channel| channel.join_ref.clone())
            .ok_or_else(|| PhoenixError::Protocol(format!("{topic} is not joined")))?;
        let msg_ref = next_ref();
        let message = serde_json::json!([join_ref, msg_ref, topic, event, payload]);

        self.writer
            .lock()
            .await
            .send(Message::Text(message.to_string().into()))
            .await?;

        Ok(msg_ref)
    }

    pub async fn send_daemon_report(
        &self,
        payload: serde_json::Value,
    ) -> Result<String, PhoenixError> {
        self.send_daemon_event("report", payload).await
    }

    pub async fn send_daemon_heartbeat(
        &self,
        payload: serde_json::Value,
    ) -> Result<String, PhoenixError> {
        self.send_daemon_event("heartbeat", payload).await
    }

    /// Take the reader half of the WebSocket stream for the message pump loop.
    pub async fn take_reader(&self) -> Option<WsReader> {
        self.reader.lock().await.take()
    }

    /// Close the WebSocket connection and stop the heartbeat.
    pub async fn close(&self) {
        if let Some(handle) = self
            .heartbeat_handle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
        let _ = self.writer.lock().await.close().await;
    }
}

/// A reference no other message of this process has, on any connection, so that
/// a reply left over from an earlier connection matches nothing on the next.
fn next_ref() -> String {
    static NEXT_REF: AtomicU64 = AtomicU64::new(1);

    NEXT_REF.fetch_add(1, Ordering::Relaxed).to_string()
}

/// Read the next valid Phoenix V2 text frame from a split WebSocket reader.
///
/// Ignores ping/pong/binary frames and malformed JSON frames (logging a
/// warning) until a valid `PhoenixMessage` arrives or the stream closes.
pub async fn read_message(reader: &mut WsReader) -> Result<PhoenixMessage, PhoenixError> {
    while let Some(message) = reader.next().await {
        match message? {
            Message::Text(text) => match PhoenixMessage::parse(&text) {
                Ok(parsed) => return Ok(parsed),
                Err(error) => tracing::warn!("[WebSocket] Invalid Phoenix frame: {error}"),
            },
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_) => {}
        }
    }
    Err(PhoenixError::ConnectionClosed)
}

fn spawn_heartbeat_task(writer: Arc<AsyncMutex<WsSink>>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval_at(
            tokio::time::Instant::now() + HEARTBEAT_INTERVAL,
            HEARTBEAT_INTERVAL,
        );
        loop {
            interval.tick().await;
            let heartbeat = serde_json::json!([null, "phx_heartbeat", "phoenix", "heartbeat", {}]);
            let msg = Message::Text(heartbeat.to_string().into());
            if writer.lock().await.send(msg).await.is_err() {
                tracing::warn!("Heartbeat send failed, connection likely dropped");
                break;
            }
            tracing::debug!("Sent heartbeat");
        }
    })
}

fn map_handshake_error(error: tokio_tungstenite::tungstenite::Error) -> PhoenixError {
    if let tokio_tungstenite::tungstenite::Error::Http(response) = &error {
        if response.status().as_u16() == 404
            || response_has_terminal_daemon_reason(response.body().as_deref())
        {
            return PhoenixError::StandaloneDaemonNotFound;
        }
        if matches!(response.status().as_u16(), 401 | 403) {
            return PhoenixError::AuthenticationRejected;
        }
    }
    PhoenixError::from(error)
}

/// Build a Phoenix V2 WebSocket URL from an HTTP(S) base URL and query parameters.
pub fn socket_url<'a, I>(base_url: &str, query: I) -> Result<url::Url, PhoenixError>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let mut url = url::Url::parse(base_url)?;
    if url.scheme() == "http" && !endpoint_allows_cleartext(&url) {
        return Err(PhoenixError::Protocol(
            "unencrypted WebSocket endpoints are permitted only for loopback hosts".to_string(),
        ));
    }
    let scheme = match url.scheme() {
        "https" => "wss",
        "http" => "ws",
        other => {
            return Err(PhoenixError::Protocol(format!(
                "unsupported WebSocket endpoint scheme: {other}"
            )));
        }
    };
    url.set_scheme(scheme).map_err(|()| {
        PhoenixError::Protocol("failed to set WebSocket endpoint scheme".to_string())
    })?;
    let path = url.path().trim_end_matches('/');
    url.set_path(&format!("{path}/socket/websocket"));
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("vsn", "2.0.0");
        for (key, value) in query {
            pairs.append_pair(key, value);
        }
    }
    Ok(url)
}

/// Returns true if a machine-readable reason indicates a permanently retired daemon identity.
pub fn is_terminal_daemon_reason(reason: &str) -> bool {
    matches!(
        reason,
        "not_found"
            | "daemon_not_found"
            | "deregistered"
            | "daemon_deregistered"
            | "revoked"
            | "removed"
            | "retired"
            | "disabled"
    )
}

pub(crate) fn response_has_terminal_daemon_reason(body: Option<&[u8]>) -> bool {
    let Some(body) = body else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    machine_reason(&value).is_some_and(is_terminal_daemon_reason)
}

fn machine_reason(value: &serde_json::Value) -> Option<&str> {
    if let Some(reason) = value.as_str() {
        return Some(reason);
    }
    let object = value.as_object()?;
    for key in ["reason", "code", "status"] {
        if let Some(reason) = object.get(key).and_then(serde_json::Value::as_str) {
            return Some(reason);
        }
    }
    for key in ["error", "response"] {
        if let Some(reason) = object.get(key).and_then(machine_reason) {
            return Some(reason);
        }
    }
    None
}

/// Returns true if cleartext HTTP/WS is permitted for this URL (loopback only).
pub fn endpoint_allows_cleartext(url: &url::Url) -> bool {
    if url.scheme() != "http" {
        return true;
    }
    match url.host() {
        Some(url::Host::Ipv4(host)) => host.is_loopback(),
        Some(url::Host::Ipv6(host)) => host.is_loopback(),
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

impl std::fmt::Debug for PhoenixSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<PhoenixSocket>")
    }
}

impl Drop for PhoenixSocket {
    fn drop(&mut self) {
        if let Some(handle) = self
            .heartbeat_handle
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_valid_message() {
        let raw = r#"["join1", "1", "daemon:abc", "run_step", {"id": "t1"}]"#;
        let msg = PhoenixMessage::parse(raw).unwrap();
        assert_eq!(msg.join_ref.as_deref(), Some("join1"));
        assert_eq!(msg.msg_ref.as_deref(), Some("1"));
        assert_eq!(msg.topic, "daemon:abc");
        assert_eq!(msg.event, "run_step");
        assert_eq!(msg.payload["id"].as_str().unwrap(), "t1");
    }

    #[test]
    fn parse_rejects_malformed_frames() {
        for raw in [
            r#"["ref1", "1", "topic"]"#,
            r#"{"event": "task_created"}"#,
            "not json",
            r#"["ref1", "1", null, "event", {}]"#,
            r#"["ref1", "1", "topic", null, {}]"#,
        ] {
            assert!(matches!(
                PhoenixMessage::parse(raw),
                Err(PhoenixError::Protocol(_))
            ));
        }
    }

    #[test]
    fn socket_urls_encode_credentials_and_enforce_tls_for_non_loopback() {
        let account =
            socket_url("https://sacrum.example.test/proxy", [("token", "a/b?c")]).unwrap();
        assert_eq!(
            account.as_str(),
            "wss://sacrum.example.test/proxy/socket/websocket?vsn=2.0.0&token=a%2Fb%3Fc"
        );

        let local = socket_url("http://127.0.0.1:4000", [("token", "t")]).unwrap();
        assert_eq!(
            local.as_str(),
            "ws://127.0.0.1:4000/socket/websocket?vsn=2.0.0&token=t"
        );

        let err = socket_url("http://sacrum.example.test", [("token", "t")]).unwrap_err();
        assert!(matches!(err, PhoenixError::Protocol(_)));
    }

    #[test]
    fn next_backoff_doubles_and_caps() {
        let max = Duration::from_secs(30);
        assert_eq!(
            next_backoff(Duration::from_millis(100), max),
            Duration::from_millis(200)
        );
        assert_eq!(next_backoff(Duration::from_secs(20), max), max);
    }

    #[test]
    fn handshake_terminal_reason_detection() {
        assert!(response_has_terminal_daemon_reason(Some(
            br#"{"reason":"not_found"}"#
        )));
        assert!(response_has_terminal_daemon_reason(Some(
            br#"{"error":{"code":"deregistered"}}"#
        )));
        assert!(!response_has_terminal_daemon_reason(Some(
            br#"{"reason":"temporarily_unavailable"}"#
        )));
        assert!(!response_has_terminal_daemon_reason(None));
    }
}
