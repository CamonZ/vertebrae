//! Reconnectable UDS `ChatRuntimeClient` bridge for the Tauri desktop shell.
//!
//! Connects exclusively to `vtb-daemon` over its local Unix domain socket.
//! Never falls back to an embedded `LocalChatSessionManager` or direct
//! `local-chat.db` writer when the daemon is unavailable or version-mismatched.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::Emitter;
use tauri_specta::Event;
use tokio::sync::{broadcast, Notify, RwLock};
use vertebrae_chat_runtime::actor::ConversationSnapshot;
use vertebrae_chat_runtime::stream::{StreamFrame, StreamSubscription};
use vertebrae_chat_runtime::uds::{resolve_socket_path, UdsChatRuntimeClient, UdsClientError};
use vertebrae_chat_runtime::{
    ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeCommandOutput, ChatRuntimeEvent,
    ChatRuntimeSnapshot, ChatRuntimeSnapshotQuery, LocalChatSessionError,
};

const INITIAL_RECONNECT_DELAY: Duration = Duration::from_millis(250);
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(2);
const VERSION_MISMATCH_RETRY_DELAY: Duration = Duration::from_secs(5);
const ENSURE_DAEMON_COOLDOWN: Duration = Duration::from_secs(5);
const POST_ENSURE_RETRY_DELAY: Duration = Duration::from_millis(150);
const EVENT_CHANNEL_CAPACITY: usize = 256;
const STATUS_CHANNEL_CAPACITY: usize = 32;

/// Callback invoked by the supervisor to ensure a local `vtb-daemon` is
/// running when the UDS socket is missing or refusing connections.
pub type EnsureDaemonHook = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

/// Frontend-visible daemon UDS connection state (discriminated union).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DaemonConnectionState {
    Connected {
        #[specta(type = f64)]
        epoch: u64,
    },
    Reconnecting {
        attempt: u32,
    },
    VersionMismatch {
        #[serde(rename = "guiVersion")]
        gui_version: String,
        #[serde(rename = "daemonVersion")]
        daemon_version: String,
    },
    Unavailable {
        reason: String,
    },
}

/// Tauri event emitted whenever the daemon UDS connection state transitions.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
#[serde(transparent)]
pub struct DaemonConnectionStateEvent(pub DaemonConnectionState);

/// Resolve the daemon's local control socket path, honoring
/// `VTB_WORKTREE_DAEMON_DIR` in worktree dev mode.
pub(crate) fn resolve_daemon_socket_path() -> Result<PathBuf, String> {
    if let Some(worktree_dir) = crate::local_daemon::worktree_directory() {
        return Ok(resolve_socket_path(&worktree_dir));
    }
    let data_dir = vertebrae_installer::data_dir().map_err(|error| error.to_string())?;
    Ok(resolve_socket_path(&data_dir))
}

struct ConnectionSlot {
    client: Option<UdsChatRuntimeClient>,
    status: DaemonConnectionState,
}

/// Reconnectable UDS client managed by Tauri.
///
/// Dropping or closing the desktop app merely drops the UDS connection while
/// active turns, queues, and permissions continue running in `vtb-daemon`.
#[derive(Clone)]
pub struct DaemonChatRuntimeClient {
    socket_path: PathBuf,
    slot: Arc<RwLock<ConnectionSlot>>,
    status_tx: broadcast::Sender<DaemonConnectionState>,
    events_tx: broadcast::Sender<ChatRuntimeEvent>,
    reconnect_notify: Arc<Notify>,
    epoch: Arc<AtomicU64>,
    ensure_daemon: Option<EnsureDaemonHook>,
}

impl DaemonChatRuntimeClient {
    /// Create a client targeting the default daemon socket (or
    /// `VTB_WORKTREE_DAEMON_DIR` in worktree dev mode).
    pub fn new_default() -> Self {
        let (socket_path, initial_status) = match resolve_daemon_socket_path() {
            Ok(path) => (path, DaemonConnectionState::Reconnecting { attempt: 0 }),
            Err(reason) => (
                PathBuf::new(),
                DaemonConnectionState::Unavailable { reason },
            ),
        };
        Self::with_initial_status(
            socket_path,
            initial_status,
            Some(Arc::new(crate::local_daemon::ensure_local_daemon_running)),
        )
    }

    /// Create a client targeting an explicit Unix domain socket path.
    pub fn for_socket(socket_path: PathBuf) -> Self {
        Self::with_initial_status(
            socket_path,
            DaemonConnectionState::Reconnecting { attempt: 0 },
            None,
        )
    }

    /// Attach a custom hook that ensures the local daemon is running when the
    /// UDS socket is missing or refusing connections.
    #[must_use]
    pub fn with_ensure_daemon(mut self, hook: EnsureDaemonHook) -> Self {
        self.ensure_daemon = Some(hook);
        self
    }

    fn with_initial_status(
        socket_path: PathBuf,
        initial_status: DaemonConnectionState,
        ensure_daemon: Option<EnsureDaemonHook>,
    ) -> Self {
        let (status_tx, _) = broadcast::channel(STATUS_CHANNEL_CAPACITY);
        let (events_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Self {
            socket_path,
            slot: Arc::new(RwLock::new(ConnectionSlot {
                client: None,
                status: initial_status,
            })),
            status_tx,
            events_tx,
            reconnect_notify: Arc::new(Notify::new()),
            epoch: Arc::new(AtomicU64::new(0)),
            ensure_daemon,
        }
    }

    /// Path of the target Unix domain socket.
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Current daemon connection state snapshot.
    pub async fn connection_state(&self) -> DaemonConnectionState {
        self.slot.read().await.status.clone()
    }

    /// Subscribe to daemon connection state transitions.
    pub fn subscribe_connection_state(&self) -> broadcast::Receiver<DaemonConnectionState> {
        self.status_tx.subscribe()
    }

    /// Wake the background reconnect supervisor immediately.
    pub fn trigger_reconnect(&self) {
        self.reconnect_notify.notify_one();
    }

    /// Perform a single connection attempt and update the slot state.
    pub async fn connect_once(&self) -> Result<UdsChatRuntimeClient, DaemonConnectionState> {
        self.connect_attempt().await.map_err(|(status, _)| status)
    }

    async fn connect_attempt(&self) -> Result<UdsChatRuntimeClient, (DaemonConnectionState, bool)> {
        if self.socket_path.as_os_str().is_empty() {
            let status = self.connection_state().await;
            return Err((status, false));
        }

        match UdsChatRuntimeClient::connect(&self.socket_path).await {
            Ok(client) => {
                let epoch = self.epoch.fetch_add(1, Ordering::Relaxed) + 1;
                let status = DaemonConnectionState::Connected { epoch };
                {
                    let mut guard = self.slot.write().await;
                    guard.client = Some(client.clone());
                    guard.status = status.clone();
                }
                let _ = self.status_tx.send(status);
                Ok(client)
            }
            Err(error) => {
                let socket_missing_or_refused = matches!(
                    &error,
                    UdsClientError::Io(io_err)
                        if matches!(
                            io_err.kind(),
                            ErrorKind::NotFound | ErrorKind::ConnectionRefused
                        )
                );
                let status = map_connect_error(&error);
                {
                    let mut guard = self.slot.write().await;
                    guard.client = None;
                    guard.status = status.clone();
                }
                let _ = self.status_tx.send(status.clone());
                Err((status, socket_missing_or_refused))
            }
        }
    }

    /// Spawn the background supervisor that maintains the UDS connection,
    /// forwards daemon events to Tauri, and reconnects automatically on drop.
    #[allow(clippy::too_many_lines)]
    pub fn spawn_supervisor(
        &self,
        app_handle: Option<tauri::AppHandle>,
    ) -> tauri::async_runtime::JoinHandle<()> {
        let this = self.clone();
        tauri::async_runtime::spawn(async move {
            let mut attempt: u32 = 0;
            let mut ever_connected = false;
            let mut last_ensure_attempt: Option<Instant> = None;

            loop {
                match this.connect_attempt().await {
                    Ok(client) => {
                        ever_connected = true;
                        last_ensure_attempt = None;
                        let current_status = this.connection_state().await;
                        emit_connection_state(&app_handle, &current_status);

                        let mut rx = client.subscribe_events();
                        let closed = client.closed();
                        tokio::pin!(closed);
                        loop {
                            tokio::select! {
                                () = &mut closed => {
                                    break;
                                }
                                recv = rx.recv() => {
                                    match recv {
                                        Ok(event) => {
                                            let _ = this.events_tx.send(event.clone());
                                            if let Some(ref handle) = app_handle {
                                                forward_event_to_tauri(handle, &event);
                                            }
                                        }
                                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                                            log::warn!(
                                                "Daemon UDS event bridge lagged by {skipped} event(s)"
                                            );
                                        }
                                        Err(broadcast::error::RecvError::Closed) => break,
                                    }
                                }
                            }
                        }

                        // Connection dropped; clear client and transition to Reconnecting.
                        attempt = 1;
                        let reconnecting = DaemonConnectionState::Reconnecting { attempt };
                        this.set_disconnected_status(reconnecting.clone()).await;
                        emit_connection_state(&app_handle, &reconnecting);
                    }
                    Err((status, socket_missing_or_refused)) => {
                        let mut started_daemon = false;
                        if socket_missing_or_refused {
                            if let Some(ensure_hook) = this.ensure_daemon.clone() {
                                let cooldown_elapsed = last_ensure_attempt
                                    .is_none_or(|prev| prev.elapsed() >= ENSURE_DAEMON_COOLDOWN);
                                if cooldown_elapsed {
                                    last_ensure_attempt = Some(Instant::now());
                                    match tokio::task::spawn_blocking(move || ensure_hook()).await {
                                        Ok(Ok(())) => {
                                            started_daemon = true;
                                            log::info!(
                                                "Local vtb-daemon start requested after missing/refused UDS socket"
                                            );
                                        }
                                        Ok(Err(error)) => {
                                            log::warn!(
                                                "Could not auto-start local vtb-daemon: {error}"
                                            );
                                        }
                                        Err(join_error) => {
                                            log::warn!(
                                                "Local vtb-daemon auto-start task failed: {join_error}"
                                            );
                                        }
                                    }
                                }
                            }
                        }

                        let next_status = match status {
                            DaemonConnectionState::VersionMismatch { .. } => {
                                emit_connection_state(&app_handle, &status);
                                status
                            }
                            DaemonConnectionState::Unavailable { reason } => {
                                attempt = attempt.saturating_add(1);
                                let reported = if started_daemon || (ever_connected && attempt <= 3)
                                {
                                    DaemonConnectionState::Reconnecting { attempt }
                                } else {
                                    DaemonConnectionState::Unavailable { reason }
                                };
                                this.set_disconnected_status(reported.clone()).await;
                                emit_connection_state(&app_handle, &reported);
                                reported
                            }
                            other @ (DaemonConnectionState::Connected { .. }
                            | DaemonConnectionState::Reconnecting { .. }) => {
                                emit_connection_state(&app_handle, &other);
                                other
                            }
                        };

                        let delay = if started_daemon {
                            POST_ENSURE_RETRY_DELAY
                        } else {
                            match next_status {
                                DaemonConnectionState::VersionMismatch { .. } => {
                                    VERSION_MISMATCH_RETRY_DELAY
                                }
                                DaemonConnectionState::Connected { .. }
                                | DaemonConnectionState::Reconnecting { .. }
                                | DaemonConnectionState::Unavailable { .. } => {
                                    backoff_delay(attempt)
                                }
                            }
                        };
                        tokio::select! {
                            () = tokio::time::sleep(delay) => {}
                            () = this.reconnect_notify.notified() => {}
                        }
                    }
                }
            }
        })
    }

    /// Return the set of currently live `chat_session_id`s from the daemon,
    /// or an empty set when the daemon is not connected.
    pub async fn live_chat_session_ids(&self) -> HashSet<String> {
        match self
            .query_snapshot(ChatRuntimeSnapshotQuery::ActiveConversations)
            .await
        {
            Ok(ChatRuntimeSnapshot::ActiveConversations(conversations)) => conversations
                .into_iter()
                .map(|conv| conv.session_id)
                .collect(),
            _ => HashSet::new(),
        }
    }

    async fn set_disconnected_status(&self, status: DaemonConnectionState) {
        {
            let mut guard = self.slot.write().await;
            guard.client = None;
            guard.status = status.clone();
        }
        let _ = self.status_tx.send(status);
    }

    async fn connected_client(&self) -> Result<UdsChatRuntimeClient, LocalChatSessionError> {
        let guard = self.slot.read().await;
        if let Some(client) = &guard.client {
            if !client.is_disconnected() {
                return Ok(client.clone());
            }
        }
        Err(disconnected_error(&guard.status))
    }

    async fn clear_if_disconnected(&self, client: &UdsChatRuntimeClient) {
        if !client.is_disconnected() {
            return;
        }
        let transitioned = {
            let mut guard = self.slot.write().await;
            if guard
                .client
                .as_ref()
                .is_some_and(UdsChatRuntimeClient::is_disconnected)
            {
                guard.client = None;
                let next = DaemonConnectionState::Reconnecting { attempt: 1 };
                guard.status = next.clone();
                Some(next)
            } else {
                None
            }
        };
        if let Some(status) = transitioned {
            let _ = self.status_tx.send(status);
        }
        self.reconnect_notify.notify_one();
    }
}

#[async_trait]
impl ChatRuntimeClient for DaemonChatRuntimeClient {
    async fn send_command(
        &self,
        command: ChatRuntimeCommand,
    ) -> Result<ChatRuntimeCommandOutput, LocalChatSessionError> {
        let client = self.connected_client().await?;
        let result = client.send_command(command).await;
        if result.is_err() {
            self.clear_if_disconnected(&client).await;
        }
        result
    }

    async fn query_snapshot(
        &self,
        query: ChatRuntimeSnapshotQuery,
    ) -> Result<ChatRuntimeSnapshot, LocalChatSessionError> {
        let client = self.connected_client().await?;
        let result = client.query_snapshot(query).await;
        if result.is_err() {
            self.clear_if_disconnected(&client).await;
        }
        result
    }

    fn subscribe_events(&self) -> broadcast::Receiver<ChatRuntimeEvent> {
        self.events_tx.subscribe()
    }

    fn subscribe_conversation_stream(
        &self,
        conversation_id: &str,
        capacity: Option<usize>,
    ) -> StreamSubscription<ChatRuntimeEvent> {
        if let Ok(guard) = self.slot.try_read() {
            if let Some(client) = &guard.client {
                return client.subscribe_conversation_stream(conversation_id, capacity);
            }
        }
        StreamSubscription::closed()
    }

    async fn snapshot_with_cursor(
        &self,
        backend_session_id: &str,
    ) -> Option<StreamFrame<ConversationSnapshot, ChatRuntimeEvent>> {
        let client = self.connected_client().await.ok()?;
        client.snapshot_with_cursor(backend_session_id).await
    }
}

fn map_connect_error(error: &UdsClientError) -> DaemonConnectionState {
    match error {
        UdsClientError::IncompatibleVersion {
            expected_protocol,
            actual_protocol,
            storage_schema_version,
        } => DaemonConnectionState::VersionMismatch {
            gui_version: format!(
                "{} (protocol {expected_protocol})",
                env!("CARGO_PKG_VERSION")
            ),
            daemon_version: format!("protocol {actual_protocol} (schema {storage_schema_version})"),
        },
        UdsClientError::Rejected { reason } => DaemonConnectionState::Unavailable {
            reason: format!("Daemon rejected connection: {reason}"),
        },
        UdsClientError::Io(io_err) => DaemonConnectionState::Unavailable {
            reason: format!("Daemon unavailable: {io_err}"),
        },
        UdsClientError::Protocol(msg) => DaemonConnectionState::Unavailable {
            reason: format!("Daemon protocol error: {msg}"),
        },
    }
}

fn disconnected_error(status: &DaemonConnectionState) -> LocalChatSessionError {
    match status {
        DaemonConnectionState::VersionMismatch {
            gui_version,
            daemon_version,
        } => LocalChatSessionError::StartFailed(format!(
            "Vertebrae daemon version mismatch (GUI {gui_version}, daemon {daemon_version}). Relaunch or refresh the daemon to continue."
        )),
        DaemonConnectionState::Reconnecting { attempt } => LocalChatSessionError::StartFailed(
            format!("Reconnecting to Vertebrae daemon (attempt {attempt})..."),
        ),
        DaemonConnectionState::Unavailable { reason } => {
            LocalChatSessionError::StartFailed(reason.clone())
        }
        DaemonConnectionState::Connected { .. } => {
            LocalChatSessionError::StartFailed("Daemon connection lost; reconnecting...".into())
        }
    }
}

fn backoff_delay(attempt: u32) -> Duration {
    let shift = attempt.saturating_sub(1).min(4);
    let millis = INITIAL_RECONNECT_DELAY
        .as_millis()
        .saturating_mul(1u128 << shift);
    Duration::from_millis(millis.min(MAX_RECONNECT_DELAY.as_millis()) as u64)
}

fn emit_connection_state(app_handle: &Option<tauri::AppHandle>, status: &DaemonConnectionState) {
    if let Some(handle) = app_handle {
        if let Err(error) = DaemonConnectionStateEvent(status.clone()).emit(handle) {
            log::warn!("Failed to emit daemon connection state event: {error}");
        }
    }
}

fn forward_event_to_tauri(app_handle: &tauri::AppHandle, event: &ChatRuntimeEvent) {
    match event {
        ChatRuntimeEvent::LocalChat(local_event) => {
            if let Err(error) = super::emit_local_chat_event(app_handle, local_event) {
                log::warn!("Failed to forward local chat event to Tauri: {error}");
            }
        }
        ChatRuntimeEvent::PermissionRequest(req) => {
            if let Err(error) = app_handle.emit("permission-request-event", req) {
                log::warn!(
                    "Failed to forward permission request '{}' to Tauri: {error}",
                    req.request_id
                );
            }
        }
        ChatRuntimeEvent::PermissionDismissed(dismissed) => {
            if let Err(error) = app_handle.emit("permission-dismissed-event", dismissed) {
                log::warn!(
                    "Failed to forward permission dismissal '{}' to Tauri: {error}",
                    dismissed.request_id
                );
            }
        }
    }
}
