//! Local Unix domain socket server exposing `InProcessChatRuntimeClient`.

use std::collections::HashMap;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

use crate::client::{ChatRuntimeClient, ChatRuntimeCommand, InProcessChatRuntimeClient};
use crate::harness::LocalChatSessionError;
use crate::uds::security::{peer_credentials, PathAuthorizer, ProcessAncestryGuard};
use crate::uds::wire::{
    read_frame, write_frame, ClientMessage, HandshakeResult, Hello, ResponsePayload, ServerMessage,
    PROTOCOL_VERSION,
};
use vertebrae_installer::daemon_probe::{
    ReadinessReply, ReadinessRequest, READINESS_PROBE_VERSION,
};
use vertebrae_installer::DaemonRelease;

use crate::uds::{prepare_socket_dir, validate_socket_path, DEFAULT_WRITE_TIMEOUT};

/// Answers what the daemon is once it is ready, or why it is not.
pub type ReadinessSource = Arc<dyn Fn() -> Result<DaemonRelease, String> + Send + Sync>;

/// First frame of a connection. The readiness probe comes first because it must
/// stay answerable whatever happens to the chat `Hello`.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum FirstFrame {
    Readiness(ReadinessRequest),
    Hello(Hello),
}

/// Configuration for [`UdsChatRuntimeServer`].
#[derive(Clone)]
pub struct UdsServerConfig {
    pub socket_path: PathBuf,
    pub protocol_version: u32,
    pub storage_schema_version: u32,
    pub daemon_version: String,
    pub write_timeout: Duration,
    pub ancestry_guard: ProcessAncestryGuard,
    pub path_authorizer: PathAuthorizer,
    /// Source for the updater's readiness probe. Never ready without one.
    pub readiness: Option<ReadinessSource>,
}

impl UdsServerConfig {
    /// Build a default server configuration for `socket_path`.
    pub fn new(socket_path: PathBuf) -> Self {
        Self {
            socket_path,
            protocol_version: PROTOCOL_VERSION,
            storage_schema_version: crate::store::CURRENT_SCHEMA_VERSION,
            daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
            write_timeout: DEFAULT_WRITE_TIMEOUT,
            ancestry_guard: ProcessAncestryGuard::new(),
            path_authorizer: PathAuthorizer::allow_all(),
            readiness: None,
        }
    }

    pub fn with_readiness(mut self, readiness: ReadinessSource) -> Self {
        self.readiness = Some(readiness);
        self
    }

    pub fn with_ancestry_guard(mut self, guard: ProcessAncestryGuard) -> Self {
        self.ancestry_guard = guard;
        self
    }

    pub fn with_path_authorizer(mut self, authorizer: PathAuthorizer) -> Self {
        self.path_authorizer = authorizer;
        self
    }
}

#[derive(Clone, Default)]
struct ServerMetrics {
    active_connections: Arc<AtomicUsize>,
    active_stream_subscriptions: Arc<AtomicUsize>,
}

/// Running local UDS server bound to a `0o600` socket inside a `0o700` symlink-checked dir.
pub struct UdsChatRuntimeServer {
    socket_path: PathBuf,
    ancestry_guard: ProcessAncestryGuard,
    metrics: ServerMetrics,
    shutdown_tx: watch::Sender<bool>,
    accept_task: tokio::task::JoinHandle<()>,
}

impl UdsChatRuntimeServer {
    /// Bind the UDS socket and start serving `client` in the background.
    pub fn bind(client: InProcessChatRuntimeClient, config: UdsServerConfig) -> io::Result<Self> {
        validate_socket_path(&config.socket_path)?;
        if let Some(parent) = config.socket_path.parent() {
            prepare_socket_dir(parent)?;
        }

        match std::fs::remove_file(&config.socket_path) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }

        let listener = UnixListener::bind(&config.socket_path)?;
        std::fs::set_permissions(&config.socket_path, std::fs::Permissions::from_mode(0o600))?;

        let socket_path = config.socket_path.clone();
        let ancestry_guard = config.ancestry_guard.clone();
        let metrics = ServerMetrics::default();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let accept_task = tokio::spawn(run_accept_loop(
            listener,
            client,
            config,
            shutdown_rx,
            metrics.clone(),
        ));

        Ok(Self {
            socket_path,
            ancestry_guard,
            metrics,
            shutdown_tx,
            accept_task,
        })
    }

    /// Number of currently active UDS client connections.
    pub fn active_connection_count(&self) -> usize {
        self.metrics.active_connections.load(Ordering::Acquire)
    }

    /// Number of currently active server-side conversation stream subscriptions.
    pub fn active_stream_subscription_count(&self) -> usize {
        self.metrics
            .active_stream_subscriptions
            .load(Ordering::Acquire)
    }

    /// Path to the bound Unix domain socket.
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Access the server's peer-PID ancestry guard (e.g., to register agent process groups).
    pub fn ancestry_guard(&self) -> &ProcessAncestryGuard {
        &self.ancestry_guard
    }

    /// Stop accepting new connections, abort active handlers, and remove the socket file.
    pub async fn shutdown(self) {
        let _ = self.shutdown_tx.send(true);
        let _ = self.accept_task.await;
        if let Err(err) = std::fs::remove_file(&self.socket_path) {
            if err.kind() != io::ErrorKind::NotFound {
                tracing::warn!(%err, path = %self.socket_path.display(), "failed to remove UDS socket");
            }
        }
    }
}

struct CounterGuard(Arc<AtomicUsize>);

impl CounterGuard {
    fn enter(counter: Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::AcqRel);
        Self(counter)
    }
}

impl Drop for CounterGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

async fn run_accept_loop(
    listener: UnixListener,
    client: InProcessChatRuntimeClient,
    config: UdsServerConfig,
    mut shutdown_rx: watch::Receiver<bool>,
    metrics: ServerMetrics,
) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _addr)) => {
                        let conn_client = client.clone();
                        let conn_config = config.clone();
                        let conn_shutdown = shutdown_rx.clone();
                        let conn_metrics = metrics.clone();
                        connections.spawn(async move {
                            handle_connection(
                                stream,
                                conn_client,
                                conn_config,
                                conn_shutdown,
                                conn_metrics,
                            )
                            .await;
                        });
                    }
                    Err(err) => {
                        tracing::warn!(%err, "UDS accept failed");
                    }
                }
            }
        }
    }
    connections.abort_all();
    while connections.join_next().await.is_some() {}
}

#[allow(clippy::too_many_lines)]
async fn handle_connection(
    stream: UnixStream,
    client: InProcessChatRuntimeClient,
    config: UdsServerConfig,
    mut shutdown_rx: watch::Receiver<bool>,
    metrics: ServerMetrics,
) {
    let _conn_guard = CounterGuard::enter(Arc::clone(&metrics.active_connections));
    let peer_check = peer_credentials(&stream)
        .map_err(|err| format!("failed to read peer credentials: {err}"))
        .and_then(|creds| config.ancestry_guard.verify_peer(creds));

    let (mut reader, mut writer) = stream.into_split();

    let Some(hello) = read_hello(&mut reader, &mut writer, &config, &peer_check).await else {
        return;
    };

    if let Err(reason) = peer_check {
        tracing::warn!(%reason, "rejected UDS connection by peer-PID ancestry guard");
        let _ = write_frame(
            &mut writer,
            &HandshakeResult::Rejected { reason },
            config.write_timeout,
        )
        .await;
        return;
    }

    if hello.protocol_version != config.protocol_version
        || hello.storage_schema_version != config.storage_schema_version
    {
        let _ = write_frame(
            &mut writer,
            &HandshakeResult::IncompatibleVersion {
                expected_protocol: config.protocol_version,
                actual_protocol: hello.protocol_version,
                storage_schema_version: config.storage_schema_version,
            },
            config.write_timeout,
        )
        .await;
        return;
    }

    if write_frame(
        &mut writer,
        &HandshakeResult::Accepted {
            daemon_version: config.daemon_version.clone(),
            protocol_version: config.protocol_version,
            storage_schema_version: config.storage_schema_version,
        },
        config.write_timeout,
    )
    .await
    .is_err()
    {
        return;
    }

    let (outbound_tx, mut outbound_rx) = mpsc::channel::<ServerMessage>(512);
    let write_timeout = config.write_timeout;
    let writer_task = tokio::spawn(async move {
        while let Some(msg) = outbound_rx.recv().await {
            if write_frame(&mut writer, &msg, write_timeout).await.is_err() {
                break;
            }
        }
    });

    let mut sub_tasks = JoinSet::new();
    let mut stream_sub_handles: HashMap<u64, tokio::task::AbortHandle> = HashMap::new();
    let authorizer = Arc::new(config.path_authorizer);

    loop {
        let next_frame = tokio::select! {
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    break;
                }
                continue;
            }
            frame = read_frame::<_, ClientMessage>(&mut reader) => frame,
        };

        let Ok(Some(msg)) = next_frame else {
            break;
        };

        dispatch_client_message(
            msg,
            &client,
            &outbound_tx,
            &authorizer,
            &metrics,
            &mut sub_tasks,
            &mut stream_sub_handles,
        );
    }

    sub_tasks.abort_all();
    drop(outbound_tx);
    let _ = writer_task.await;
}

/// Read the client's first frame, bounded by the write timeout. A readiness
/// probe is answered here and ends the connection.
async fn read_hello<T>(
    reader: &mut OwnedReadHalf,
    writer: &mut OwnedWriteHalf,
    config: &UdsServerConfig,
    peer_check: &Result<T, String>,
) -> Option<Hello> {
    let first_frame =
        tokio::time::timeout(config.write_timeout, read_frame::<_, FirstFrame>(reader)).await;
    let request = match first_frame {
        Ok(Ok(Some(FirstFrame::Hello(hello)))) => return Some(hello),
        Ok(Ok(Some(FirstFrame::Readiness(request)))) => request,
        _ => return None,
    };
    let reply = match peer_check {
        Ok(_) => readiness_reply(&request, config.readiness.clone()).await,
        Err(reason) => ReadinessReply::NotReady {
            reason: reason.clone(),
        },
    };
    let _ = write_frame(writer, &reply, config.write_timeout).await;
    None
}

async fn readiness_reply(
    request: &ReadinessRequest,
    source: Option<ReadinessSource>,
) -> ReadinessReply {
    if request.readiness_probe != READINESS_PROBE_VERSION {
        return ReadinessReply::Unsupported {
            newest: READINESS_PROBE_VERSION,
        };
    }
    let Some(source) = source else {
        return ReadinessReply::NotReady {
            reason: "this server reports no readiness".to_owned(),
        };
    };
    // The source reads the store, which other threads may hold.
    match tokio::task::spawn_blocking(move || source()).await {
        Ok(Ok(release)) => ReadinessReply::Ready { release },
        Ok(Err(reason)) => ReadinessReply::NotReady { reason },
        Err(error) => ReadinessReply::NotReady {
            reason: error.to_string(),
        },
    }
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn dispatch_client_message(
    msg: ClientMessage,
    client: &InProcessChatRuntimeClient,
    outbound_tx: &mpsc::Sender<ServerMessage>,
    authorizer: &Arc<PathAuthorizer>,
    metrics: &ServerMetrics,
    sub_tasks: &mut JoinSet<()>,
    stream_sub_handles: &mut HashMap<u64, tokio::task::AbortHandle>,
) {
    match msg {
        ClientMessage::SendCommand {
            request_id,
            command,
        } => {
            let conn_client = client.clone();
            let conn_tx = outbound_tx.clone();
            let conn_auth = Arc::clone(authorizer);
            sub_tasks.spawn(async move {
                let result = match validate_command_paths(&conn_auth, &command) {
                    Ok(()) => conn_client.send_command(*command).await,
                    Err(err) => Err(err),
                };
                let _ = conn_tx
                    .send(ServerMessage::Response {
                        request_id,
                        payload: ResponsePayload::Command(result),
                    })
                    .await;
            });
        }
        ClientMessage::QuerySnapshot { request_id, query } => {
            let conn_client = client.clone();
            let conn_tx = outbound_tx.clone();
            sub_tasks.spawn(async move {
                let result = conn_client.query_snapshot(query).await;
                let _ = conn_tx
                    .send(ServerMessage::Response {
                        request_id,
                        payload: ResponsePayload::Snapshot(result),
                    })
                    .await;
            });
        }
        ClientMessage::SnapshotWithCursor {
            request_id,
            backend_session_id,
        } => {
            let conn_client = client.clone();
            let conn_tx = outbound_tx.clone();
            sub_tasks.spawn(async move {
                let frame = conn_client.snapshot_with_cursor(&backend_session_id).await;
                let _ = conn_tx
                    .send(ServerMessage::Response {
                        request_id,
                        payload: ResponsePayload::SnapshotWithCursor(frame.map(Box::new)),
                    })
                    .await;
            });
        }
        ClientMessage::SubscribeEvents => {
            let mut rx = client.ordered_events();
            let conn_tx = outbound_tx.clone();
            sub_tasks.spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok((cursor, event)) => {
                            if conn_tx
                                .send(ServerMessage::RuntimeEvent {
                                    cursor,
                                    event: Box::new(event),
                                })
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            if conn_tx.send(ServerMessage::EventsLagged).await.is_err() {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        }
        ClientMessage::SubscribeConversationStream {
            subscription_id,
            conversation_id,
            capacity,
        } => {
            if let Some(prev) = stream_sub_handles.remove(&subscription_id) {
                prev.abort();
            }
            let mut sub = client.subscribe_conversation_stream(&conversation_id, capacity);
            let conn_tx = outbound_tx.clone();
            let sub_counter = Arc::clone(&metrics.active_stream_subscriptions);
            let abort_handle = sub_tasks.spawn(async move {
                let _sub_guard = CounterGuard::enter(sub_counter);
                while let Some(frame) = sub.recv().await {
                    if conn_tx
                        .send(ServerMessage::ConversationStreamFrame {
                            subscription_id,
                            frame: Box::new(frame),
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            });
            stream_sub_handles.insert(subscription_id, abort_handle);
        }
        ClientMessage::UnsubscribeConversationStream { subscription_id } => {
            if let Some(handle) = stream_sub_handles.remove(&subscription_id) {
                handle.abort();
            }
        }
    }
}

fn validate_command_paths(
    authorizer: &PathAuthorizer,
    command: &ChatRuntimeCommand,
) -> Result<(), LocalChatSessionError> {
    match command {
        ChatRuntimeCommand::CreateSession(input) | ChatRuntimeCommand::PrewarmSession(input) => {
            if let Some(working_dir) = &input.working_dir {
                authorizer
                    .authorize_path(Path::new(working_dir))
                    .map(|_| ())
                    .map_err(LocalChatSessionError::StartFailed)?;
            }
            if let Some(recording_worktree) = &input.recording_worktree {
                authorizer
                    .authorize_path(Path::new(recording_worktree))
                    .map(|_| ())
                    .map_err(LocalChatSessionError::StartFailed)?;
            }
            Ok(())
        }
        ChatRuntimeCommand::SetRecordingWorktree {
            worktree_path: Some(path),
            ..
        } => authorizer
            .authorize_path(Path::new(path))
            .map(|_| ())
            .map_err(LocalChatSessionError::StartFailed),
        ChatRuntimeCommand::MergeCatalog { .. }
        | ChatRuntimeCommand::DeliverCatalog { .. }
        | ChatRuntimeCommand::ReadCatalog { .. }
        | ChatRuntimeCommand::SaveCatalog { .. }
        | ChatRuntimeCommand::ReleaseStandby { .. }
        | ChatRuntimeCommand::SendMessage { .. }
        | ChatRuntimeCommand::SubmitTurn { .. }
        | ChatRuntimeCommand::Queue { .. }
        | ChatRuntimeCommand::DiscardQueued { .. }
        | ChatRuntimeCommand::CompactSession { .. }
        | ChatRuntimeCommand::InterruptTurn { .. }
        | ChatRuntimeCommand::SteerTurn { .. }
        | ChatRuntimeCommand::RefreshGate { .. }
        | ChatRuntimeCommand::SetRecordingWorktree {
            worktree_path: None,
            ..
        }
        | ChatRuntimeCommand::CloseSession { .. }
        | ChatRuntimeCommand::ResolvePermission { .. }
        | ChatRuntimeCommand::ResolvePermissionDecision { .. }
        | ChatRuntimeCommand::Shutdown => Ok(()),
    }
}
