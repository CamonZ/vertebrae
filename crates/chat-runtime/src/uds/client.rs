//! Unix domain socket `ChatRuntimeClient` implementation.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::net::UnixStream;
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::actor::ConversationSnapshot;
use crate::client::{
    ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeCommandOutput, ChatRuntimeEvent,
    ChatRuntimeSnapshot, ChatRuntimeSnapshotQuery,
};
use crate::harness::LocalChatSessionError;
use crate::stream::{
    ResnapshotReason, StreamFrame, StreamSubscription, DEFAULT_SUBSCRIBER_BUFFER_CAPACITY,
};
use crate::uds::wire::{
    read_frame, write_frame, ClientMessage, HandshakeResult, Hello, ResponsePayload, ServerMessage,
};
use crate::uds::{validate_socket_path, DEFAULT_WRITE_TIMEOUT};

/// Typed errors returned when establishing a UDS `ChatRuntimeClient` connection.
#[derive(Debug, thiserror::Error)]
pub enum UdsClientError {
    #[error(
        "incompatible daemon version (expected protocol {expected_protocol}, actual {actual_protocol}, storage schema {storage_schema_version})"
    )]
    IncompatibleVersion {
        expected_protocol: u32,
        actual_protocol: u32,
        storage_schema_version: u32,
    },
    #[error("daemon rejected UDS connection: {reason}")]
    Rejected { reason: String },
    #[error("UDS I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("UDS protocol error: {0}")]
    Protocol(String),
}

struct StreamSubEntry {
    tx: mpsc::Sender<StreamFrame<ConversationSnapshot, ChatRuntimeEvent>>,
    overflowed: Arc<std::sync::atomic::AtomicBool>,
}

/// None signals a gap in the server broadcast. Unscoped events have no cursor.
pub type OrderedEvent = Option<(Option<crate::stream::StreamCursor>, ChatRuntimeEvent)>;

struct ReaderShared {
    ordered: broadcast::Sender<OrderedEvent>,
    pending: Mutex<HashMap<u64, oneshot::Sender<ResponsePayload>>>,
    stream_subs: Mutex<HashMap<u64, StreamSubEntry>>,
    events_tx: broadcast::Sender<ChatRuntimeEvent>,
}

struct ClientInner {
    outbound_tx: mpsc::Sender<ClientMessage>,
    next_request_id: AtomicU64,
    next_subscription_id: AtomicU64,
    shared: Arc<ReaderShared>,
    handshake: HandshakeResult,
    disconnected_rx: watch::Receiver<bool>,
}

/// `ChatRuntimeClient` communicating with `vtb-daemon` over a local Unix domain socket.
#[derive(Clone)]
pub struct UdsChatRuntimeClient {
    inner: Arc<ClientInner>,
}

async fn exchange_hello(
    stream: &mut UnixStream,
    hello: Hello,
    write_timeout: Duration,
) -> Result<HandshakeResult, UdsClientError> {
    write_frame(&mut *stream, &hello, write_timeout).await?;

    let Some(handshake) = read_frame::<_, HandshakeResult>(&mut *stream).await? else {
        return Err(UdsClientError::Protocol(
            "daemon closed connection before completing handshake".to_owned(),
        ));
    };

    match &handshake {
        HandshakeResult::Accepted { .. } => {}
        HandshakeResult::IncompatibleVersion {
            expected_protocol,
            actual_protocol,
            storage_schema_version,
        } => {
            return Err(UdsClientError::IncompatibleVersion {
                expected_protocol: *expected_protocol,
                actual_protocol: *actual_protocol,
                storage_schema_version: *storage_schema_version,
            });
        }
        HandshakeResult::Rejected { reason } => {
            return Err(UdsClientError::Rejected {
                reason: reason.clone(),
            });
        }
    }

    Ok(handshake)
}

pub async fn probe_daemon(socket_path: &Path, expected_pid: u32) -> Result<(), UdsClientError> {
    validate_socket_path(socket_path)?;
    let mut stream = UnixStream::connect(socket_path).await?;
    let peer = crate::uds::security::peer_credentials(&stream)?;
    if peer.pid != expected_pid {
        return Err(UdsClientError::Protocol(format!(
            "chat socket belongs to PID {}, expected PID {expected_pid}",
            peer.pid
        )));
    }

    exchange_hello(&mut stream, Hello::current(), DEFAULT_WRITE_TIMEOUT).await?;
    Ok(())
}

/// Connect to `socket_path`, extract kernel-verified peer credentials, and
/// confirm the peer speaks the Vertebrae UDS handshake protocol (accepting
/// both compatible and version-mismatched daemons so an older daemon can still
/// be identified during upgrades).
pub async fn identify_daemon_peer(
    socket_path: &Path,
) -> Result<crate::uds::security::PeerCredentials, UdsClientError> {
    validate_socket_path(socket_path)?;
    let mut stream = UnixStream::connect(socket_path).await?;
    let peer = crate::uds::security::peer_credentials(&stream)?;
    match exchange_hello(&mut stream, Hello::current(), DEFAULT_WRITE_TIMEOUT).await {
        Ok(_) | Err(UdsClientError::IncompatibleVersion { .. }) => Ok(peer),
        Err(error) => Err(error),
    }
}

impl UdsChatRuntimeClient {
    /// Connect to the UDS at `socket_path` using the current build's [`Hello`] versions.
    pub async fn connect(socket_path: &Path) -> Result<Self, UdsClientError> {
        Self::connect_with_hello(socket_path, Hello::current(), DEFAULT_WRITE_TIMEOUT).await
    }

    /// Connect to the UDS at `socket_path` with an explicit [`Hello`] payload and write timeout.
    #[allow(clippy::too_many_lines)]
    pub async fn connect_with_hello(
        socket_path: &Path,
        hello: Hello,
        write_timeout: Duration,
    ) -> Result<Self, UdsClientError> {
        validate_socket_path(socket_path)?;
        let mut stream = UnixStream::connect(socket_path).await?;
        let handshake = exchange_hello(&mut stream, hello, write_timeout).await?;
        let (mut reader, mut writer) = stream.into_split();

        // Automatically subscribe to global runtime events so `subscribe_events()`
        // works identically to `InProcessChatRuntimeClient`.
        write_frame(&mut writer, &ClientMessage::SubscribeEvents, write_timeout).await?;

        let (outbound_tx, mut outbound_rx) = mpsc::channel::<ClientMessage>(256);
        let (events_tx, _) = broadcast::channel(1024);
        let (disconnected_tx, disconnected_rx) = watch::channel(false);
        let disconnected_tx = Arc::new(disconnected_tx);

        let shared = Arc::new(ReaderShared {
            ordered: broadcast::channel(256).0,
            pending: Mutex::new(HashMap::new()),
            stream_subs: Mutex::new(HashMap::new()),
            events_tx,
        });

        let inner = Arc::new(ClientInner {
            outbound_tx,
            next_request_id: AtomicU64::new(1),
            next_subscription_id: AtomicU64::new(1),
            shared: Arc::clone(&shared),
            handshake,
            disconnected_rx,
        });

        // Writer task: exits as soon as all `UdsChatRuntimeClient` handles drop `outbound_tx`
        // or the underlying socket write fails.
        let writer_disconnected_tx = Arc::clone(&disconnected_tx);
        tokio::spawn(async move {
            while let Some(msg) = outbound_rx.recv().await {
                if write_frame(&mut writer, &msg, write_timeout).await.is_err() {
                    let _ = writer_disconnected_tx.send(true);
                    break;
                }
            }
        });

        // Reader task: holds only `Arc<ReaderShared>` (no `outbound_tx` cycle).
        let reader_disconnected_tx = Arc::clone(&disconnected_tx);
        tokio::spawn(async move {
            while let Ok(Some(msg)) = read_frame::<_, ServerMessage>(&mut reader).await {
                match msg {
                    ServerMessage::Response {
                        request_id,
                        payload,
                    } => {
                        let tx = shared
                            .pending
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&request_id);
                        if let Some(tx) = tx {
                            let _ = tx.send(payload);
                        }
                    }
                    ServerMessage::EventsLagged => {
                        let _ = shared.ordered.send(None);
                    }
                    ServerMessage::RuntimeEvent { cursor, event } => {
                        let _ = shared.ordered.send(Some((cursor, (*event).clone())));
                        let _ = shared.events_tx.send(*event);
                    }
                    ServerMessage::ConversationStreamFrame {
                        subscription_id,
                        frame,
                    } => {
                        let mut subs = shared.stream_subs.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(entry) = subs.get(&subscription_id) {
                            match entry.tx.try_send(*frame) {
                                Ok(()) => {}
                                Err(mpsc::error::TrySendError::Full(_)) => {
                                    entry.overflowed.store(true, Ordering::Release);
                                }
                                Err(mpsc::error::TrySendError::Closed(_)) => {
                                    subs.remove(&subscription_id);
                                }
                            }
                        }
                    }
                }
            }
            // Connection closed: fail all pending requests cleanly by dropping senders
            // and signal disconnect to any supervisors watching this client.
            shared
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            shared
                .stream_subs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            let _ = reader_disconnected_tx.send(true);
        });

        Ok(Self { inner })
    }

    /// The `HandshakeResult::Accepted` returned by the daemon.
    pub fn handshake(&self) -> &HandshakeResult {
        &self.inner.handshake
    }

    /// Subscribe to cursor-stamped events and server overflow notifications.
    pub fn ordered_events(&self) -> broadcast::Receiver<OrderedEvent> {
        self.inner.shared.ordered.subscribe()
    }

    /// Returns `true` once the underlying UDS reader or writer task has exited.
    pub fn is_disconnected(&self) -> bool {
        *self.inner.disconnected_rx.borrow()
    }

    /// Resolves when the underlying UDS transport closes.
    pub async fn closed(&self) {
        let mut rx = self.inner.disconnected_rx.clone();
        while !*rx.borrow_and_update() {
            if rx.changed().await.is_err() {
                break;
            }
        }
    }

    async fn round_trip(
        &self,
        msg: ClientMessage,
        request_id: u64,
    ) -> Result<ResponsePayload, LocalChatSessionError> {
        let (tx, rx) = oneshot::channel();
        self.inner
            .shared
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(request_id, tx);

        if self.inner.outbound_tx.send(msg).await.is_err() {
            self.inner
                .shared
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&request_id);
            return Err(LocalChatSessionError::StartFailed(
                "UDS connection closed".to_owned(),
            ));
        }

        rx.await.map_err(|_| {
            LocalChatSessionError::StartFailed("UDS connection closed before response".to_owned())
        })
    }
}

#[async_trait]
impl ChatRuntimeClient for UdsChatRuntimeClient {
    async fn send_command(
        &self,
        command: ChatRuntimeCommand,
    ) -> Result<ChatRuntimeCommandOutput, LocalChatSessionError> {
        let request_id = self.inner.next_request_id.fetch_add(1, Ordering::Relaxed);
        let payload = self
            .round_trip(
                ClientMessage::SendCommand {
                    request_id,
                    command: Box::new(command),
                },
                request_id,
            )
            .await?;
        match payload {
            ResponsePayload::Command(result) => result,
            ResponsePayload::Snapshot(_) | ResponsePayload::SnapshotWithCursor(_) => {
                Err(LocalChatSessionError::StartFailed(
                    "unexpected UDS response payload for command".to_owned(),
                ))
            }
        }
    }

    async fn query_snapshot(
        &self,
        query: ChatRuntimeSnapshotQuery,
    ) -> Result<ChatRuntimeSnapshot, LocalChatSessionError> {
        let request_id = self.inner.next_request_id.fetch_add(1, Ordering::Relaxed);
        let payload = self
            .round_trip(
                ClientMessage::QuerySnapshot { request_id, query },
                request_id,
            )
            .await?;
        match payload {
            ResponsePayload::Snapshot(result) => result,
            ResponsePayload::Command(_) | ResponsePayload::SnapshotWithCursor(_) => {
                Err(LocalChatSessionError::StartFailed(
                    "unexpected UDS response payload for snapshot query".to_owned(),
                ))
            }
        }
    }

    fn subscribe_events(&self) -> broadcast::Receiver<ChatRuntimeEvent> {
        self.inner.shared.events_tx.subscribe()
    }

    fn subscribe_conversation_stream(
        &self,
        conversation_id: &str,
        capacity: Option<usize>,
    ) -> StreamSubscription<ChatRuntimeEvent> {
        let bounded = capacity
            .unwrap_or(DEFAULT_SUBSCRIBER_BUFFER_CAPACITY)
            .max(1);
        let subscription_id = self
            .inner
            .next_subscription_id
            .fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel(bounded);
        let overflowed = Arc::new(std::sync::atomic::AtomicBool::new(false));

        self.inner
            .shared
            .stream_subs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                subscription_id,
                StreamSubEntry {
                    tx,
                    overflowed: Arc::clone(&overflowed),
                },
            );

        let subscribe_msg = ClientMessage::SubscribeConversationStream {
            subscription_id,
            conversation_id: conversation_id.to_owned(),
            capacity,
        };
        if let Err(mpsc::error::TrySendError::Full(msg)) =
            self.inner.outbound_tx.try_send(subscribe_msg)
        {
            let outbound_weak = self.inner.outbound_tx.downgrade();
            tokio::spawn(async move {
                if let Some(tx) = outbound_weak.upgrade() {
                    let _ = tx.send(msg).await;
                }
            });
        }

        let shared_weak = Arc::downgrade(&self.inner.shared);
        let outbound_weak = self.inner.outbound_tx.downgrade();
        StreamSubscription::from_parts_with_drop(
            rx,
            overflowed,
            Box::new(move || {
                if let Some(shared) = shared_weak.upgrade() {
                    shared
                        .stream_subs
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&subscription_id);
                }
                if let Some(tx) = outbound_weak.upgrade() {
                    let msg = ClientMessage::UnsubscribeConversationStream { subscription_id };
                    if let Err(mpsc::error::TrySendError::Full(msg)) = tx.try_send(msg) {
                        tokio::spawn(async move {
                            let _ = tx.send(msg).await;
                        });
                    }
                }
            }),
        )
    }

    async fn snapshot_with_cursor(
        &self,
        backend_session_id: &str,
    ) -> Option<StreamFrame<ConversationSnapshot, ChatRuntimeEvent>> {
        let request_id = self.inner.next_request_id.fetch_add(1, Ordering::Relaxed);
        let payload = self
            .round_trip(
                ClientMessage::SnapshotWithCursor {
                    request_id,
                    backend_session_id: backend_session_id.to_owned(),
                },
                request_id,
            )
            .await
            .ok()?;
        match payload {
            ResponsePayload::SnapshotWithCursor(frame) => frame.map(|boxed| *boxed),
            ResponsePayload::Command(_) | ResponsePayload::Snapshot(_) => None,
        }
    }
}

/// Ensure `ResnapshotReason` is reachable for tests if needed.
#[allow(dead_code)]
fn _assert_resnapshot_reason(_: ResnapshotReason) {}
