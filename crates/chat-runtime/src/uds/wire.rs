//! Framed JSON wire protocol for the local `ChatRuntimeClient` UDS transport.
//!
//! Every frame is a big-endian `u32` byte length followed by that many bytes of
//! UTF-8 JSON, capped at [`MAX_FRAME_BYTES`].

use std::io;
use std::time::Duration;

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::actor::ConversationSnapshot;
use crate::client::{
    ChatRuntimeCommand, ChatRuntimeCommandOutput, ChatRuntimeEvent, ChatRuntimeSnapshot,
    ChatRuntimeSnapshotQuery,
};
use crate::harness::LocalChatSessionError;
use crate::stream::StreamFrame;

/// Current UDS wire protocol version.
pub const PROTOCOL_VERSION: u32 = 2;

/// Maximum allowed frame payload size (32 MiB, matching `vtb-scorer`).
pub const MAX_FRAME_BYTES: u32 = 32 * 1024 * 1024;

/// Initial handshake frame sent by a connecting client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol_version: u32,
    pub storage_schema_version: u32,
    pub daemon_version: String,
}

impl Hello {
    /// Construct a `Hello` matching this build's protocol, storage schema, and crate version.
    pub fn current() -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            storage_schema_version: crate::store::CURRENT_SCHEMA_VERSION,
            daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
        }
    }
}

/// Tagged union response to a client `Hello` handshake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum HandshakeResult {
    Accepted {
        daemon_version: String,
        protocol_version: u32,
        storage_schema_version: u32,
    },
    IncompatibleVersion {
        expected_protocol: u32,
        actual_protocol: u32,
        storage_schema_version: u32,
    },
    Rejected {
        reason: String,
    },
}

/// Request envelope sent from client to server after a successful handshake.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    SendCommand {
        request_id: u64,
        command: Box<ChatRuntimeCommand>,
    },
    QuerySnapshot {
        request_id: u64,
        query: ChatRuntimeSnapshotQuery,
    },
    SnapshotWithCursor {
        request_id: u64,
        backend_session_id: String,
    },
    SubscribeEvents,
    SubscribeConversationStream {
        subscription_id: u64,
        conversation_id: String,
        capacity: Option<usize>,
    },
    UnsubscribeConversationStream {
        subscription_id: u64,
    },
}

/// Response payload for a `ClientMessage` request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum ResponsePayload {
    Command(Result<ChatRuntimeCommandOutput, LocalChatSessionError>),
    Snapshot(Result<ChatRuntimeSnapshot, LocalChatSessionError>),
    SnapshotWithCursor(Option<Box<StreamFrame<ConversationSnapshot, ChatRuntimeEvent>>>),
}

/// Frame sent from server to client after a successful handshake.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Response {
        request_id: u64,
        payload: ResponsePayload,
    },
    EventsLagged,
    RuntimeEvent {
        cursor: Option<crate::stream::StreamCursor>,
        event: Box<ChatRuntimeEvent>,
    },
    ConversationStreamFrame {
        subscription_id: u64,
        frame: Box<StreamFrame<ConversationSnapshot, ChatRuntimeEvent>>,
    },
}

/// Read one length-prefixed JSON frame from `reader`, enforcing [`MAX_FRAME_BYTES`].
///
/// Returns `Ok(None)` on clean EOF before the length header starts.
pub async fn read_frame<R, T>(reader: &mut R) -> io::Result<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0_u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err),
    }

    let len = u32::from_be_bytes(len_buf);
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame length {len} out of bounds (1..={MAX_FRAME_BYTES})"),
        ));
    }

    let mut payload = vec![0_u8; len as usize];
    reader.read_exact(&mut payload).await?;

    serde_json::from_slice(&payload).map(Some).map_err(|err| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid JSON frame: {err}"),
        )
    })
}

/// Write one length-prefixed JSON frame to `writer` within `timeout`, enforcing [`MAX_FRAME_BYTES`].
pub async fn write_frame<W, T>(writer: &mut W, value: &T, timeout: Duration) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let payload = serde_json::to_vec(value).map_err(|err| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("failed to serialize frame: {err}"),
        )
    })?;

    let len = u32::try_from(payload.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "frame payload exceeds u32 length",
        )
    })?;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame length {len} out of bounds (1..={MAX_FRAME_BYTES})"),
        ));
    }

    tokio::time::timeout(timeout, async {
        writer.write_all(&len.to_be_bytes()).await?;
        writer.write_all(&payload).await?;
        writer.flush().await
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "UDS frame write timed out"))?
}
