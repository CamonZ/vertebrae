//! Transport-agnostic `ChatRuntimeClient` interface.
//!
//! Tauri calls `InProcessChatRuntimeClient` in-process now; Phase 4 swaps the
//! implementation to a UDS client without changing React or Tauri command shapes.

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::activity::{ChatActivity, ChatPause};
use crate::actor::ConversationSnapshot;
use crate::events::{
    LocalChatEvent, LocalChatEventSink, PermissionDismissedEvent, PermissionRequestEvent,
};
use crate::gate::LocalChatGateBinding;
use crate::harness::{
    CreateLocalChatSessionInput, LocalChatHarnessCatalog, LocalChatSessionError,
    LocalChatTurnSettings,
};
use crate::manager::LocalChatSessionManager;
use crate::permissions::{LocalPermissionDecision, PendingPermissionEntry, PermissionResolution};
use crate::stream::{
    ConversationStreamHub, StreamCursor, StreamFrame, StreamSubscription,
    DEFAULT_SUBSCRIBER_BUFFER_CAPACITY,
};

/// Unified runtime event stream delivered to subscribers.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum ChatRuntimeEvent {
    LocalChat(LocalChatEvent),
    PermissionRequest(PermissionRequestEvent),
    PermissionDismissed(PermissionDismissedEvent),
}

/// Commands accepted by `ChatRuntimeClient::send_command`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "command", content = "data", rename_all = "snake_case")]
pub enum ChatRuntimeCommand {
    MergeCatalog {
        key: String,
        project: String,
        entry: crate::account_catalog::entity::Entry,
    },
    DeliverCatalog {
        key: String,
        project: String,
    },
    ReadCatalog {
        key: String,
    },
    SaveCatalog {
        key: String,
        value: serde_json::Value,
    },
    CreateSession(CreateLocalChatSessionInput),
    PrewarmSession(CreateLocalChatSessionInput),
    ReleaseStandby {
        chat_session_id: String,
    },
    SendMessage {
        backend_session_id: String,
        content: String,
        settings: LocalChatTurnSettings,
    },
    SubmitTurn {
        backend_session_id: String,
        request_id: String,
        content: String,
        settings: LocalChatTurnSettings,
    },
    Queue {
        backend_session_id: String,
        action: crate::turn_delivery::QueueAction,
    },
    DiscardQueued {
        backend_session_id: String,
        request_id: String,
    },
    CompactSession {
        backend_session_id: String,
    },
    InterruptTurn {
        backend_session_id: String,
        expected_turn_id: Option<String>,
    },
    SteerTurn {
        backend_session_id: String,
        expected_turn_id: String,
        content: String,
    },
    RefreshGate {
        backend_session_id: String,
        gate: LocalChatGateBinding,
    },
    SetRecordingWorktree {
        backend_session_id: String,
        worktree_path: Option<String>,
        intended_branch: Option<String>,
    },
    CloseSession {
        backend_session_id: String,
    },
    ResolvePermission {
        request_id: String,
        decision: LocalPermissionDecision,
    },
    ResolvePermissionDecision {
        request_id: String,
        expected_generation: Option<u64>,
        resolution: PermissionResolution,
    },
    Shutdown,
}

/// Result returned by `ChatRuntimeClient::send_command`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum ChatRuntimeCommandOutput {
    Unit,
    Bool(bool),
    String(String),
    Queue(crate::turn_delivery::QueueView),
    Accepted(crate::turn_delivery::Accepted),
}

/// Snapshot queries accepted by `ChatRuntimeClient::query_snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "query", content = "data", rename_all = "snake_case")]
pub enum ChatRuntimeSnapshotQuery {
    Catalog,
    ActiveConversations,
    Replay {
        backend_session_id: String,
        after: StreamCursor,
    },
    Conversation {
        backend_session_id: String,
    },
    PendingPermissions {
        conversation_id: String,
    },
    AcpTranscript {
        conversation_id: String,
    },
}

/// Snapshot payloads returned by `ChatRuntimeClient::query_snapshot`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum ChatRuntimeSnapshot {
    Catalog(LocalChatHarnessCatalog),
    ActiveConversations(Vec<ConversationSnapshot>),
    /// One slot per sequence through cursor, with None for registry-only events.
    Replay {
        cursor: StreamCursor,
        events: Vec<Option<LocalChatEvent>>,
    },
    Conversation(Option<Box<ConversationSnapshot>>),
    PendingPermissions(Vec<PendingPermissionEntry>),
    AcpTranscript(Vec<serde_json::Value>),
}

/// Transport-agnostic client interface for interactive chat execution.
#[async_trait]
pub trait ChatRuntimeClient: Send + Sync {
    async fn send_command(
        &self,
        command: ChatRuntimeCommand,
    ) -> Result<ChatRuntimeCommandOutput, LocalChatSessionError>;

    async fn query_snapshot(
        &self,
        query: ChatRuntimeSnapshotQuery,
    ) -> Result<ChatRuntimeSnapshot, LocalChatSessionError>;

    fn subscribe_events(&self) -> broadcast::Receiver<ChatRuntimeEvent>;

    /// Subscribe to a conversation's bounded `(epoch, seq)` ordered event stream.
    fn subscribe_conversation_stream(
        &self,
        conversation_id: &str,
        capacity: Option<usize>,
    ) -> StreamSubscription<ChatRuntimeEvent>;

    /// Fetch a consistent `(epoch, seq)` snapshot frame for a conversation.
    async fn snapshot_with_cursor(
        &self,
        backend_session_id: &str,
    ) -> Option<StreamFrame<ConversationSnapshot, ChatRuntimeEvent>>;
}

/// In-process `ChatRuntimeClient` backed directly by `LocalChatSessionManager`.
#[derive(Clone)]
pub struct InProcessChatRuntimeClient {
    live: Option<Arc<crate::subscribers::live::LiveCatalog>>,
    manager: Arc<LocalChatSessionManager>,
    events_tx: broadcast::Sender<ChatRuntimeEvent>,
    ordered: broadcast::Sender<(Option<StreamCursor>, ChatRuntimeEvent)>,
    stream_hub: Arc<ConversationStreamHub<ChatRuntimeEvent>>,
    activity: Arc<std::sync::Mutex<ChatActivity>>,
}

fn lock(activity: &std::sync::Mutex<ChatActivity>) -> std::sync::MutexGuard<'_, ChatActivity> {
    activity
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl InProcessChatRuntimeClient {
    pub fn new(manager: Arc<LocalChatSessionManager>) -> Self {
        Self::with_epoch(manager, 1)
    }

    pub fn with_epoch(manager: Arc<LocalChatSessionManager>, epoch: u64) -> Self {
        let (events_tx, _) = broadcast::channel(1024);
        let stream_hub = Arc::new(ConversationStreamHub::recording(epoch));
        let (ordered, _) = broadcast::channel(1024);
        let dismissals = ordered.clone();
        let dismissal_tx = events_tx.clone();
        let dismissal_hub = Arc::clone(&stream_hub);
        manager
            .permission_bridge()
            .register_dismissal_listener(Arc::new(move |event| {
                let conv_id = event.conversation_id.clone();
                let runtime_event = ChatRuntimeEvent::PermissionDismissed(event);
                let cursor = dismissal_hub.publish(&conv_id, runtime_event.clone());
                let _ = dismissals.send((Some(cursor), runtime_event.clone()));
                let _ = dismissal_tx.send(runtime_event);
            }));
        Self {
            live: None,
            manager,
            events_tx,
            ordered,
            stream_hub,
            activity: Arc::default(),
        }
    }

    /// Hold back new chat work, unless an agent works now or has just stopped.
    ///
    /// Shutting down waits for the pause to end, so drop it first.
    pub async fn pause_if_idle(&self) -> Option<ChatPause> {
        let paused = self.manager.pause_if_idle().await?;
        let live: Vec<_> = self.manager.active_conversations().await;
        let live = live.iter().map(|chat| chat.session_id.as_str()).collect();
        let quiet = lock(&self.activity).is_quiet(&live, std::time::Instant::now());
        quiet.then_some(ChatPause(paused))
    }

    pub fn with_live_catalog(mut self) -> Self {
        if let Some(store) = self.manager.local_store() {
            self.live = Some(Arc::new(crate::subscribers::live::LiveCatalog::new(
                &self, store,
            )));
        }
        self
    }

    pub fn spawn_catalog_worker(&self) -> tokio::task::JoinHandle<()> {
        let live = self.weak_catalog();
        tokio::spawn(async move {
            loop {
                let Some(owner) = live.upgrade() else { return };
                owner.engine.background_pass().await;
                drop(owner);
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            }
        })
    }

    fn forget_session(&self, backend_session_id: &str) {
        if let Some(live) = &self.live {
            live.close(backend_session_id);
        }
        self.stream_hub.forget(backend_session_id);
    }

    pub(crate) fn weak_catalog(&self) -> std::sync::Weak<crate::subscribers::live::LiveCatalog> {
        self.live.as_ref().map(Arc::downgrade).unwrap_or_default()
    }

    pub(crate) fn detach_catalog(&mut self) {
        self.live = None;
    }

    pub(crate) fn ordered_events(
        &self,
    ) -> broadcast::Receiver<(Option<StreamCursor>, ChatRuntimeEvent)> {
        self.ordered.subscribe()
    }

    pub fn manager(&self) -> &Arc<LocalChatSessionManager> {
        &self.manager
    }

    /// Access the ordered `(epoch, seq)` per-conversation stream hub.
    pub fn stream_hub(&self) -> &Arc<ConversationStreamHub<ChatRuntimeEvent>> {
        &self.stream_hub
    }

    /// Subscribe to a conversation's bounded `(epoch, seq)` ordered event stream.
    pub fn subscribe_conversation_stream(
        &self,
        conversation_id: &str,
        capacity: Option<usize>,
    ) -> StreamSubscription<ChatRuntimeEvent> {
        self.stream_hub.subscribe(
            conversation_id,
            capacity.unwrap_or(DEFAULT_SUBSCRIBER_BUFFER_CAPACITY),
        )
    }

    /// Fetch a consistent `(epoch, seq)` snapshot frame for a conversation.
    ///
    /// Captures the stream cursor *before* querying the actor snapshot so any
    /// concurrent delta published during snapshot transfer has `seq > cursor.seq`
    /// and is buffered/applied by `ClientStreamReconciler` instead of dropped.
    pub async fn snapshot_with_cursor(
        &self,
        backend_session_id: &str,
    ) -> Option<StreamFrame<ConversationSnapshot, ChatRuntimeEvent>> {
        let cursor = self.stream_hub.cursor(backend_session_id);
        let snapshot = self
            .manager
            .conversation_snapshot(backend_session_id)
            .await?;
        Some(StreamFrame::Snapshot {
            epoch: cursor.epoch,
            seq: cursor.seq,
            state: snapshot,
        })
    }

    pub fn event_sink(&self) -> LocalChatEventSink {
        let live = self.weak_catalog();
        let tx = self.events_tx.clone();
        let ordered = self.ordered.clone();
        let hub = Arc::clone(&self.stream_hub);
        let activity = Arc::clone(&self.activity);
        LocalChatEventSink::from_emitter(Arc::new(move |event| {
            lock(&activity).observe(&event, std::time::Instant::now());
            let conv_id = event.session_id().to_owned();
            let runtime_event = ChatRuntimeEvent::LocalChat(event);
            let cursor = hub.publish(&conv_id, runtime_event.clone());
            let _ = ordered.send((Some(cursor), runtime_event.clone()));
            if let Some(live) = live.upgrade() {
                live.subscribers.dispatch_event(&runtime_event);
            }
            let _ = tx.send(runtime_event);
            Ok(())
        }))
    }

    pub fn permission_emitter(
        &self,
    ) -> Arc<dyn Fn(PermissionRequestEvent) -> Result<(), String> + Send + Sync> {
        let tx = self.events_tx.clone();
        let ordered = self.ordered.clone();
        let hub = Arc::clone(&self.stream_hub);
        Arc::new(move |event| {
            let conv_id = event.session_id.clone();
            let runtime_event = ChatRuntimeEvent::PermissionRequest(event);
            let cursor = conv_id.map(|id| hub.publish(&id, runtime_event.clone()));
            let _ = ordered.send((cursor, runtime_event.clone()));
            let _ = tx.send(runtime_event);
            Ok(())
        })
    }
}

#[async_trait]
impl ChatRuntimeClient for InProcessChatRuntimeClient {
    #[allow(clippy::too_many_lines)]
    async fn send_command(
        &self,
        command: ChatRuntimeCommand,
    ) -> Result<ChatRuntimeCommandOutput, LocalChatSessionError> {
        match command {
            ChatRuntimeCommand::MergeCatalog {
                key,
                project,
                entry,
            } => {
                let unavailable =
                    || LocalChatSessionError::StartFailed("account merge unavailable".into());
                let live = self.live.as_ref().ok_or_else(unavailable)?;
                live.engine
                    .merge_account_entry(&key, &project, entry)
                    .map(ChatRuntimeCommandOutput::Bool)
                    .map_err(|_| unavailable())
            }
            ChatRuntimeCommand::DeliverCatalog { key, project } => {
                let unavailable =
                    || LocalChatSessionError::StartFailed("account delivery unavailable".into());
                let live = self.live.as_ref().ok_or_else(unavailable)?;
                let count = live
                    .engine
                    .sync_account(Some((&key, &project)))
                    .await
                    .map_err(|_| unavailable())?;
                Ok(ChatRuntimeCommandOutput::String(count.to_string()))
            }
            ChatRuntimeCommand::ReadCatalog { key } => {
                let store = self.manager.local_store().ok_or_else(|| {
                    LocalChatSessionError::StartFailed("catalog unavailable".into())
                })?;
                let value = store
                    .catalog_document(&key)
                    .map_err(|e| LocalChatSessionError::StartFailed(e.to_string()))?;
                Ok(ChatRuntimeCommandOutput::String(
                    value.map(|v| v.to_string()).unwrap_or_default(),
                ))
            }
            ChatRuntimeCommand::SaveCatalog { key, value } => {
                let store = self.manager.local_store().ok_or_else(|| {
                    LocalChatSessionError::StartFailed("catalog unavailable".into())
                })?;
                store
                    .save_catalog_document(&key, &value)
                    .map_err(|e| LocalChatSessionError::StartFailed(e.to_string()))?;
                Ok(ChatRuntimeCommandOutput::Unit)
            }
            ChatRuntimeCommand::CreateSession(input) => {
                self.manager
                    .create_session_with_runtime_sinks(
                        input.clone(),
                        self.event_sink(),
                        self.permission_emitter(),
                    )
                    .await?;
                let backend = input.backend_session_id.clone();
                if let Some(live) = &self.live {
                    live.register(input, self).await;
                }
                // A launch prompt also passes through the durable queue.
                if self.manager.has_store() {
                    let view = self
                        .manager
                        .queue(&backend, crate::turn_delivery::QueueAction::Inspect)
                        .await
                        .inspect_err(|_| self.forget_session(&backend))?;
                    if view.paused {
                        return Ok(ChatRuntimeCommandOutput::Queue(view));
                    }
                }
                Ok(ChatRuntimeCommandOutput::Unit)
            }
            ChatRuntimeCommand::PrewarmSession(input) => {
                let prewarmed = self
                    .manager
                    .prewarm_session_with_runtime_sinks(
                        input,
                        self.event_sink(),
                        self.permission_emitter(),
                    )
                    .await?;
                Ok(ChatRuntimeCommandOutput::Bool(prewarmed))
            }
            ChatRuntimeCommand::ReleaseStandby { chat_session_id } => {
                self.manager.release_standby(&chat_session_id).await;
                Ok(ChatRuntimeCommandOutput::Unit)
            }
            ChatRuntimeCommand::SendMessage {
                backend_session_id,
                content,
                settings,
            } => {
                let dispatched = if self.manager.has_store() {
                    let request_id = uuid::Uuid::new_v4().to_string();
                    let accepted = self
                        .manager
                        .submit_turn(&backend_session_id, request_id, content.clone(), settings)
                        .await?;
                    matches!(accepted.state, crate::TurnAttemptState::Dispatched { .. })
                } else {
                    self.manager
                        .send_message(&backend_session_id, &content, settings)
                        .await?;
                    true
                };
                if let Some(live) = &self.live {
                    live.prompt(backend_session_id, content);
                }
                Ok(ChatRuntimeCommandOutput::Bool(dispatched))
            }
            ChatRuntimeCommand::SubmitTurn {
                backend_session_id,
                request_id,
                content,
                settings,
            } => {
                let accepted = self
                    .manager
                    .submit_turn(&backend_session_id, request_id, content.clone(), settings)
                    .await?;
                if !accepted.deduplicated {
                    if let Some(live) = &self.live {
                        live.prompt(backend_session_id, content);
                    }
                }
                Ok(ChatRuntimeCommandOutput::Accepted(accepted))
            }
            ChatRuntimeCommand::Queue {
                backend_session_id,
                action,
            } => Ok(ChatRuntimeCommandOutput::Queue(
                self.manager.queue(&backend_session_id, action).await?,
            )),
            ChatRuntimeCommand::DiscardQueued {
                backend_session_id,
                request_id,
            } => {
                self.manager
                    .discard_queued_turn(&backend_session_id, request_id)
                    .await?;
                Ok(ChatRuntimeCommandOutput::Unit)
            }
            ChatRuntimeCommand::CompactSession { backend_session_id } => {
                self.manager.compact_session(&backend_session_id).await?;
                Ok(ChatRuntimeCommandOutput::Unit)
            }
            ChatRuntimeCommand::InterruptTurn {
                backend_session_id,
                expected_turn_id,
            } => {
                self.manager
                    .interrupt_turn(&backend_session_id, expected_turn_id.as_deref())
                    .await?;
                Ok(ChatRuntimeCommandOutput::Unit)
            }
            ChatRuntimeCommand::SteerTurn {
                backend_session_id,
                expected_turn_id,
                content,
            } => {
                let turn_id = self
                    .manager
                    .steer_turn(&backend_session_id, &expected_turn_id, content)
                    .await?;
                Ok(ChatRuntimeCommandOutput::String(turn_id))
            }
            ChatRuntimeCommand::RefreshGate {
                backend_session_id,
                gate,
            } => {
                let refreshed = self.manager.refresh_gate(&backend_session_id, gate).await?;
                Ok(ChatRuntimeCommandOutput::Bool(refreshed))
            }
            ChatRuntimeCommand::SetRecordingWorktree {
                backend_session_id,
                worktree_path,
                intended_branch,
            } => {
                self.manager
                    .set_recording_worktree(
                        &backend_session_id,
                        worktree_path.clone(),
                        intended_branch.clone(),
                    )
                    .await?;
                if let Some(live) = &self.live {
                    live.update_checkout(&backend_session_id, worktree_path, intended_branch)
                        .await;
                }
                Ok(ChatRuntimeCommandOutput::Unit)
            }
            ChatRuntimeCommand::CloseSession { backend_session_id } => {
                let closed = self.manager.close_session(&backend_session_id).await;
                // The manager let go of the session even if it ended badly.
                self.forget_session(&backend_session_id);
                closed?;
                Ok(ChatRuntimeCommandOutput::Unit)
            }
            ChatRuntimeCommand::ResolvePermission {
                request_id,
                decision,
            } => {
                self.manager
                    .resolve_permission_request(&request_id, decision)
                    .map_err(|err| LocalChatSessionError::StartFailed(format!("{err:?}")))?;
                Ok(ChatRuntimeCommandOutput::Unit)
            }
            ChatRuntimeCommand::ResolvePermissionDecision {
                request_id,
                expected_generation,
                resolution,
            } => {
                self.manager
                    .resolve_permission_decision(&request_id, expected_generation, resolution)
                    .map_err(|err| LocalChatSessionError::StartFailed(format!("{err:?}")))?;
                Ok(ChatRuntimeCommandOutput::Unit)
            }
            ChatRuntimeCommand::Shutdown => {
                self.manager.shutdown().await;
                Ok(ChatRuntimeCommandOutput::Unit)
            }
        }
    }

    async fn query_snapshot(
        &self,
        query: ChatRuntimeSnapshotQuery,
    ) -> Result<ChatRuntimeSnapshot, LocalChatSessionError> {
        match query {
            ChatRuntimeSnapshotQuery::Replay {
                backend_session_id,
                after,
            } => {
                let (cursor, events) = self.stream_hub.replay(&backend_session_id, after)?;
                Ok(ChatRuntimeSnapshot::Replay { cursor, events })
            }
            ChatRuntimeSnapshotQuery::Catalog => {
                Ok(ChatRuntimeSnapshot::Catalog(self.manager.catalog().await?))
            }
            ChatRuntimeSnapshotQuery::ActiveConversations => Ok(
                ChatRuntimeSnapshot::ActiveConversations(self.manager.active_conversations().await),
            ),
            ChatRuntimeSnapshotQuery::Conversation { backend_session_id } => {
                Ok(ChatRuntimeSnapshot::Conversation(
                    self.manager
                        .conversation_snapshot(&backend_session_id)
                        .await
                        .map(Box::new),
                ))
            }
            ChatRuntimeSnapshotQuery::PendingPermissions { conversation_id } => {
                Ok(ChatRuntimeSnapshot::PendingPermissions(
                    self.manager.list_pending_permissions(&conversation_id),
                ))
            }
            ChatRuntimeSnapshotQuery::AcpTranscript { conversation_id } => {
                Ok(ChatRuntimeSnapshot::AcpTranscript(
                    self.manager.load_acp_transcript(&conversation_id)?,
                ))
            }
        }
    }

    fn subscribe_events(&self) -> broadcast::Receiver<ChatRuntimeEvent> {
        self.events_tx.subscribe()
    }

    fn subscribe_conversation_stream(
        &self,
        conversation_id: &str,
        capacity: Option<usize>,
    ) -> StreamSubscription<ChatRuntimeEvent> {
        InProcessChatRuntimeClient::subscribe_conversation_stream(self, conversation_id, capacity)
    }

    async fn snapshot_with_cursor(
        &self,
        backend_session_id: &str,
    ) -> Option<StreamFrame<ConversationSnapshot, ChatRuntimeEvent>> {
        InProcessChatRuntimeClient::snapshot_with_cursor(self, backend_session_id).await
    }
}
