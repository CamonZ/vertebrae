//! Transport-agnostic `ChatRuntimeClient` interface.
//!
//! Tauri calls `InProcessChatRuntimeClient` in-process now; Phase 4 swaps the
//! implementation to a UDS client without changing React or Tauri command shapes.

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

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
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum ChatRuntimeEvent {
    LocalChat(LocalChatEvent),
    PermissionRequest(PermissionRequestEvent),
    PermissionDismissed(PermissionDismissedEvent),
}

/// Commands accepted by `ChatRuntimeClient::send_command`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "command", content = "data", rename_all = "snake_case")]
pub enum ChatRuntimeCommand {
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
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum ChatRuntimeCommandOutput {
    Unit,
    Bool(bool),
    String(String),
    Accepted(crate::turn_delivery::Accepted),
}

/// Snapshot queries accepted by `ChatRuntimeClient::query_snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    manager: Arc<LocalChatSessionManager>,
    events_tx: broadcast::Sender<ChatRuntimeEvent>,
    ordered: broadcast::Sender<(Option<StreamCursor>, ChatRuntimeEvent)>,
    stream_hub: Arc<ConversationStreamHub<ChatRuntimeEvent>>,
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
            manager,
            events_tx,
            ordered,
            stream_hub,
        }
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
        let tx = self.events_tx.clone();
        let ordered = self.ordered.clone();
        let hub = Arc::clone(&self.stream_hub);
        LocalChatEventSink::from_emitter(Arc::new(move |event| {
            let conv_id = event.session_id().to_owned();
            let runtime_event = ChatRuntimeEvent::LocalChat(event);
            let cursor = hub.publish(&conv_id, runtime_event.clone());
            let _ = ordered.send((Some(cursor), runtime_event.clone()));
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
            ChatRuntimeCommand::CreateSession(input) => {
                self.manager
                    .create_session_with_runtime_sinks(
                        input,
                        self.event_sink(),
                        self.permission_emitter(),
                    )
                    .await?;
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
                if self.manager.has_store() {
                    let request_id = uuid::Uuid::new_v4().to_string();
                    self.manager
                        .submit_turn(&backend_session_id, request_id, content, settings)
                        .await?;
                } else {
                    self.manager
                        .send_message(&backend_session_id, &content, settings)
                        .await?;
                }
                Ok(ChatRuntimeCommandOutput::Unit)
            }
            ChatRuntimeCommand::SubmitTurn {
                backend_session_id,
                request_id,
                content,
                settings,
            } => {
                let accepted = self
                    .manager
                    .submit_turn(&backend_session_id, request_id, content, settings)
                    .await?;
                Ok(ChatRuntimeCommandOutput::Accepted(accepted))
            }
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
                    .set_recording_worktree(&backend_session_id, worktree_path, intended_branch)
                    .await?;
                Ok(ChatRuntimeCommandOutput::Unit)
            }
            ChatRuntimeCommand::CloseSession { backend_session_id } => {
                self.manager.close_session(&backend_session_id).await?;
                self.stream_hub.forget(&backend_session_id);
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
