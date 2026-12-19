//! Phoenix WebSocket channel protocol for Sacrum.
//!
//! Provides the daemon's Phoenix channel client. It connects to Sacrum's
//! WebSocket endpoint, joins the enrolled daemon channel, and delivers
//! incoming messages to the actor system.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures::sink::SinkExt;
use futures::stream::{SplitSink, SplitStream, StreamExt};
use tokio::sync::Mutex as AsyncMutex;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

/// A parsed Phoenix channel message.
#[derive(Debug, Clone)]
pub struct PhoenixMessage {
    /// The join_ref field (may be null).
    pub join_ref: Option<String>,
    /// The ref field (may be null).
    pub msg_ref: Option<String>,
    /// The channel topic (normally `daemon:<id>` for daemon traffic).
    pub topic: String,
    /// The event name (e.g. "run_step", "phx_reply").
    pub event: String,
    /// The JSON payload.
    pub payload: serde_json::Value,
}

impl PhoenixMessage {
    /// Parse a raw JSON text frame into a PhoenixMessage.
    ///
    /// Phoenix V2 wire format: `[join_ref, ref, topic, event, payload]`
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

        Ok(PhoenixMessage {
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

    /// Returns true if this is a Phoenix internal event (phx_reply, phx_error, phx_close).
    pub fn is_phoenix_internal(&self) -> bool {
        matches!(self.event.as_str(), "phx_reply" | "phx_error" | "phx_close")
    }

    pub fn daemon_id(&self) -> Option<&str> {
        self.topic.strip_prefix("daemon:")
    }
}

/// Errors from the Phoenix WebSocket layer.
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
        PhoenixError::WebSocket(Box::new(err))
    }
}

type WsStream = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;
type WsSink = SplitSink<WsStream, Message>;
type WsReader = SplitStream<WsStream>;

/// Default heartbeat interval (30 seconds, matching Phoenix protocol).
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);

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
    ref_counter: std::sync::atomic::AtomicU64,
    heartbeat_handle: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl PhoenixSocket {
    /// Connect using Sacrum's stable daemon identity and reconnect credential.
    ///
    /// This path deliberately does not send an account token. The daemon must
    /// join its own `daemon:{id}` channel before any project work is considered.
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
        .map_err(|error| {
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
        })?;
        let (write, read) = socket.split();

        let writer = Arc::new(AsyncMutex::new(write));
        let joined_channels: JoinedChannels = Arc::new(AsyncMutex::new(HashMap::new()));

        // Start heartbeat task
        let heartbeat_writer = Arc::clone(&writer);
        let heartbeat_handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(HEARTBEAT_INTERVAL);
            loop {
                interval.tick().await;
                let heartbeat =
                    serde_json::json!([null, "phx_heartbeat", "phoenix", "heartbeat", {}]);
                let msg = Message::Text(heartbeat.to_string().into());
                if heartbeat_writer.lock().await.send(msg).await.is_err() {
                    tracing::warn!("Heartbeat send failed, connection likely dropped");
                    break;
                }
                tracing::debug!("Sent heartbeat");
            }
        });

        Ok(PhoenixSocket {
            writer,
            reader: AsyncMutex::new(Some(read)),
            joined_channels,
            ref_counter: std::sync::atomic::AtomicU64::new(1),
            heartbeat_handle: std::sync::Mutex::new(Some(heartbeat_handle)),
        })
    }

    /// Join the standalone identity channel without sending a broad account
    /// token. Authentication was established at socket connect time.
    pub async fn join_daemon(&self, daemon_id: &str) -> Result<String, PhoenixError> {
        self.send_join(&format!("daemon:{daemon_id}"), serde_json::json!({}))
            .await
    }

    async fn send_join(
        &self,
        topic: &str,
        join_payload: serde_json::Value,
    ) -> Result<String, PhoenixError> {
        let join_ref = self.next_ref();
        let msg_ref = self.next_ref();

        let join_msg = serde_json::json!([join_ref, msg_ref, topic, "phx_join", join_payload]);

        tracing::info!("Joining channel: {}", topic);

        self.writer
            .lock()
            .await
            .send(Message::Text(join_msg.to_string().into()))
            .await?;

        self.joined_channels
            .lock()
            .await
            .insert(topic.to_string(), JoinedChannel { join_ref });

        Ok(msg_ref)
    }

    /// Publish telemetry without logging its potentially sensitive payload.
    pub async fn send_daemon_event(
        &self,
        event: &str,
        payload: serde_json::Value,
    ) -> Result<String, PhoenixError> {
        if !matches!(event, "report" | "heartbeat") {
            return Err(PhoenixError::Protocol(format!(
                "unsupported daemon event: {event}"
            )));
        }

        let (topic, join_ref) = self
            .joined_channels
            .lock()
            .await
            .iter()
            .find(|(topic, _)| topic.starts_with("daemon:"))
            .map(|(topic, channel)| (topic.clone(), channel.join_ref.clone()))
            .ok_or(PhoenixError::DaemonChannelNotJoined)?;
        let msg_ref = self.next_ref();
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

    pub async fn send_daemon_heartbeat(&self) -> Result<String, PhoenixError> {
        self.send_daemon_event("heartbeat", serde_json::json!({}))
            .await
    }

    /// Take the reader half of the WebSocket stream for the message pump loop.
    ///
    /// This can only be called once. Returns `None` if the reader was already taken.
    pub async fn take_reader(&self) -> Option<WsReader> {
        self.reader.lock().await.take()
    }

    /// Close the WebSocket connection and stop the heartbeat.
    pub async fn close(&self) {
        // Stop heartbeat (sync lock — safe because we only take the handle)
        if let Some(handle) = self
            .heartbeat_handle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }

        // Send close frame
        let _ = self.writer.lock().await.close().await;
    }

    /// Generate the next unique ref string for Phoenix protocol messages.
    fn next_ref(&self) -> String {
        self.ref_counter
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .to_string()
    }
}

fn socket_url<'a, I>(base_url: &str, query: I) -> Result<url::Url, PhoenixError>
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
    url.set_scheme(scheme).map_err(|_| {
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

pub(crate) fn is_terminal_daemon_reason(reason: &str) -> bool {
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

fn response_has_terminal_daemon_reason(body: Option<&[u8]>) -> bool {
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

pub(crate) fn endpoint_allows_cleartext(url: &url::Url) -> bool {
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

#[derive(Debug, PartialEq)]
pub enum ChannelAction {
    DaemonJoinConfirmed(String),
    DaemonJoinFailed(String, Option<String>),
    DaemonMessageAcknowledged,
    DaemonChannelInterrupted,
    NonProjectTopic,
    RouteDaemonToProject(String),
    RejectedDaemonMessage(String),
    UnknownProject(String),
}

pub(crate) fn classify_channel_message_with_join_ref<V>(
    msg: &PhoenixMessage,
    known_projects: &HashMap<String, V>,
    daemon_join_message_ref: Option<&str>,
    authenticated_daemon_id: Option<&str>,
) -> ChannelAction {
    let Some(daemon_id) = msg.daemon_id() else {
        return ChannelAction::NonProjectTopic;
    };
    let daemon_id = daemon_id.to_string();
    if authenticated_daemon_id.is_some_and(|expected| expected != daemon_id) {
        return ChannelAction::RejectedDaemonMessage(format!(
            "message received for unauthenticated daemon {daemon_id}"
        ));
    }
    match msg.event.as_str() {
        "phx_reply"
            if daemon_join_message_ref.is_some()
                && msg.msg_ref.as_deref() != daemon_join_message_ref =>
        {
            ChannelAction::DaemonMessageAcknowledged
        }
        "phx_reply" if msg.payload.get("status").and_then(|v| v.as_str()) == Some("ok") => {
            ChannelAction::DaemonJoinConfirmed(daemon_id)
        }
        "phx_reply" => ChannelAction::DaemonJoinFailed(
            daemon_id,
            msg.payload
                .get("response")
                .and_then(|r| r.get("reason"))
                .and_then(|r| r.as_str())
                .map(str::to_string),
        ),
        "phx_error" | "phx_close" => ChannelAction::DaemonChannelInterrupted,
        "run_step" => classify_project_route(
            crate::step_dispatch::parse_run_step_payload(&msg.payload).map(|p| p.project_id),
            "run_step",
            known_projects,
        ),
        "cancel_step" => classify_project_route(
            crate::step_dispatch::parse_cancel_step_payload(&msg.payload).map(|p| p.project_id),
            "cancel_step",
            known_projects,
        ),
        _ => ChannelAction::NonProjectTopic,
    }
}

fn classify_project_route<V>(
    parsed: Result<String, String>,
    event_name: &str,
    known_projects: &HashMap<String, V>,
) -> ChannelAction {
    match parsed {
        Ok(project_id) if !project_id.is_empty() => {
            if known_projects.contains_key(&project_id) {
                ChannelAction::RouteDaemonToProject(project_id)
            } else {
                ChannelAction::UnknownProject(project_id)
            }
        }
        Ok(_) => ChannelAction::RejectedDaemonMessage(format!(
            "{event_name} payload is missing project_id"
        )),
        Err(error) => ChannelAction::RejectedDaemonMessage(error),
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum ChannelRecovery {
    Reconnect,
    Stop(String),
    Reenroll(crate::renewal::ReenrollmentReason),
}

pub(crate) fn daemon_join_recovery(reason: Option<&str>) -> ChannelRecovery {
    use crate::renewal::ReenrollmentReason;
    match reason {
        Some(reason) if is_terminal_daemon_reason(reason) => {
            ChannelRecovery::Reenroll(ReenrollmentReason::IdentityRetired)
        }
        Some("invalid_credentials") => {
            ChannelRecovery::Reenroll(ReenrollmentReason::CredentialRejected)
        }
        Some("identity_mismatch" | "invalid_registration" | "unsupported_operation") => {
            ChannelRecovery::Stop(
                "daemon registration configuration is incompatible with the backend".to_string(),
            )
        }
        _ => ChannelRecovery::Reconnect,
    }
}

pub(crate) fn reenrollment_reason_for(
    error: &PhoenixError,
) -> Option<crate::renewal::ReenrollmentReason> {
    use crate::renewal::ReenrollmentReason;
    match error {
        PhoenixError::AuthenticationRejected => Some(ReenrollmentReason::CredentialRejected),
        PhoenixError::StandaloneDaemonNotFound => Some(ReenrollmentReason::IdentityRetired),
        PhoenixError::WebSocket(_)
        | PhoenixError::Protocol(_)
        | PhoenixError::ConnectionTimeout
        | PhoenixError::ConnectionClosed
        | PhoenixError::Url(_)
        | PhoenixError::DaemonChannelNotJoined => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ===== PhoenixMessage parsing tests =====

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
    fn parse_message_with_null_refs() {
        let raw = r#"[null, null, "phoenix", "heartbeat", {}]"#;
        let msg = PhoenixMessage::parse(raw).unwrap();

        assert!(msg.join_ref.is_none());
        assert!(msg.msg_ref.is_none());
        assert_eq!(msg.topic, "phoenix");
        assert_eq!(msg.event, "heartbeat");
    }

    #[test]
    fn parse_rejects_too_short_array() {
        let raw = r#"["ref1", "1", "topic"]"#;
        let err = PhoenixMessage::parse(raw).unwrap_err();
        assert!(matches!(err, PhoenixError::Protocol(_)));
    }

    #[test]
    fn parse_rejects_non_array() {
        let raw = r#"{"event": "task_created"}"#;
        let err = PhoenixMessage::parse(raw).unwrap_err();
        assert!(matches!(err, PhoenixError::Protocol(_)));
    }

    #[test]
    fn parse_rejects_invalid_json() {
        let err = PhoenixMessage::parse("not json at all").unwrap_err();
        assert!(matches!(err, PhoenixError::Protocol(_)));
    }

    #[test]
    fn parse_rejects_missing_topic() {
        let raw = r#"["ref1", "1", null, "event", {}]"#;
        let err = PhoenixMessage::parse(raw).unwrap_err();
        assert!(matches!(err, PhoenixError::Protocol(_)));
    }

    #[test]
    fn parse_rejects_missing_event() {
        let raw = r#"["ref1", "1", "topic", null, {}]"#;
        let err = PhoenixMessage::parse(raw).unwrap_err();
        assert!(matches!(err, PhoenixError::Protocol(_)));
    }

    // ===== PhoenixMessage helper method tests =====

    #[test]
    fn is_phoenix_internal_returns_true_for_phx_events() {
        for event in ["phx_reply", "phx_error", "phx_close"] {
            let msg = PhoenixMessage {
                join_ref: None,
                msg_ref: None,
                topic: "any".to_string(),
                event: event.to_string(),
                payload: serde_json::Value::Null,
            };
            assert!(
                msg.is_phoenix_internal(),
                "expected {} to be internal",
                event
            );
        }
    }

    #[test]
    fn is_phoenix_internal_returns_false_for_app_events() {
        for event in ["task_created", "workflow_updated", "heartbeat"] {
            let msg = PhoenixMessage {
                join_ref: None,
                msg_ref: None,
                topic: "any".to_string(),
                event: event.to_string(),
                payload: serde_json::Value::Null,
            };
            assert!(
                !msg.is_phoenix_internal(),
                "expected {} to not be internal",
                event
            );
        }
    }

    // ===== PhoenixError tests =====

    #[test]
    fn phoenix_error_display_protocol() {
        let err = PhoenixError::Protocol("bad format".to_string());
        assert_eq!(err.to_string(), "Protocol error: bad format");
    }

    #[test]
    fn phoenix_error_display_connection_closed() {
        let err = PhoenixError::ConnectionClosed;
        assert_eq!(err.to_string(), "Connection closed");
    }

    #[test]
    fn handshake_only_classifies_machine_readable_terminal_daemon_rejections() {
        assert!(response_has_terminal_daemon_reason(Some(
            br#"{"reason":"not_found"}"#
        )));
        assert!(response_has_terminal_daemon_reason(Some(
            br#"{"error":{"code":"deregistered"}}"#
        )));
        assert!(!response_has_terminal_daemon_reason(Some(
            br#"{"reason":"temporarily_unavailable"}"#
        )));
        assert!(!response_has_terminal_daemon_reason(Some(
            br#"{"message":"daemon not found"}"#
        )));
        assert!(!response_has_terminal_daemon_reason(None));
    }

    #[test]
    fn socket_urls_encode_credentials_and_preserve_proxy_paths() {
        let account =
            socket_url("https://sacrum.example.test/proxy", [("token", "a/b?c")]).unwrap();
        assert_eq!(
            account.as_str(),
            "wss://sacrum.example.test/proxy/socket/websocket?vsn=2.0.0&token=a%2Fb%3Fc"
        );

        let daemon = socket_url(
            "http://127.0.0.1:4000",
            [("daemon_id", "id"), ("access_token", "secret")],
        )
        .unwrap();
        let mut safe = daemon.clone();
        safe.set_query(None);
        assert_eq!(safe.as_str(), "ws://127.0.0.1:4000/socket/websocket");
    }
}
