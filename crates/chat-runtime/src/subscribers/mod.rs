//! Decoupled internal subscribers attached to `crates/chat-runtime`'s event stream.
//!
//! Keeps core conversation actors (`actor.rs`) clean while ensuring background
//! integrations continue running with zero React/Tauri mounted:
//! - Execution-scoped gate sync/refresh and stale-submission blocking (`gate_sync`)
//! - Background title inference (`title_sync`)
//! - Task/worktree association & worktree delta recording (`worktree_sync`)
//!
//! ## Secondary UI-driven feature boundary
//! Secondary UI features (`SelectionDiscussionContext`/`followDiscussionEdit`,
//! `useGateSteering`, `PrSync`, `useChatAttentionDriver`, `useDecisionActivities`)
//! are explicitly partitioned to consume the runtime command/query/event API
//! without mutating durable local-chat files behind `crates/chat-runtime`'s back.

pub mod gate_sync;
pub mod live;
pub mod title_sync;
pub mod worktree_sync;

use std::sync::Arc;

use serde_json::{Map, Value};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

use crate::catalog_sync::{CatalogEntityKind, CatalogRecord, CatalogSyncEngine};
use crate::client::ChatRuntimeEvent;

/// Patch fields into the single canonical `CatalogEntityKind::Chat` record
/// keyed by `conversation_id`, preserving existing fields and respecting
/// tombstone monotonicity (skipping writes if the record is already deleted).
pub(crate) fn patch_chat_catalog_record(
    catalog: &CatalogSyncEngine,
    project_id: &str,
    conversation_id: &str,
    patch: Map<String, Value>,
    updated_at: String,
) {
    // Title inference, gate refresh and recorder callbacks can finish together.
    // Serialize the entire read/patch/write so each sees the previous fields.
    let _edit = catalog
        .subscriber_edits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let existing = catalog.get_record(conversation_id);
    if existing.as_ref().is_some_and(|r| r.deleted) {
        return;
    }

    let mut payload_obj = existing
        .as_ref()
        .and_then(|r| serde_json::from_str::<Value>(&r.payload_json).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();

    payload_obj.insert(
        "conversation_id".to_owned(),
        Value::String(conversation_id.to_owned()),
    );
    for (key, value) in patch {
        payload_obj.insert(key, value);
    }

    let effective_project_id = if project_id.trim().is_empty() || project_id == "default" {
        existing
            .as_ref()
            .filter(|r| !r.project_id.trim().is_empty())
            .map_or_else(|| project_id.to_owned(), |r| r.project_id.clone())
    } else {
        project_id.to_owned()
    };

    if existing.as_ref().is_some_and(|record| {
        record.project_id == effective_project_id
            && serde_json::from_str::<Value>(&record.payload_json)
                .ok()
                .as_ref()
                .and_then(Value::as_object)
                == Some(&payload_obj)
    }) {
        return;
    }
    let next_revision = existing
        .as_ref()
        .map_or(1, |r| r.revision.saturating_add(1));

    if let Err(error) = catalog.upsert_local(
        &effective_project_id,
        CatalogRecord {
            entity_key: conversation_id.to_owned(),
            kind: CatalogEntityKind::Chat,
            project_id: effective_project_id.clone(),
            parent_chat_id: None,
            revision: next_revision,
            deleted: false,
            payload_json: Value::Object(payload_obj).to_string(),
            updated_at,
        },
    ) {
        tracing::warn!(%error,"failed to persist subscriber update");
    }
}

pub use gate_sync::{
    GateAuthority, GateAuthorityCheck, GateBlockReason, GateSyncOutcome, GateSyncStatus,
    GateSyncSubscriber,
};
pub use title_sync::{
    DefaultTitleInferrer, TitleInferenceSubscriber, TitleInferrer, TitlePromptContext,
};
pub use worktree_sync::{
    ConversationAssociation, RecordedWorktreeDelta, WorktreeAssociationSubscriber,
};

/// Bundle of decoupled headless subscribers attached to `ChatRuntimeEvent`.
#[derive(Clone)]
pub struct HeadlessSubscribers {
    pub gate_sync: Arc<GateSyncSubscriber>,
    pub title_sync: Arc<TitleInferenceSubscriber>,
    pub worktree_sync: Arc<WorktreeAssociationSubscriber>,
}

impl HeadlessSubscribers {
    pub fn new(
        gate_sync: Arc<GateSyncSubscriber>,
        title_sync: Arc<TitleInferenceSubscriber>,
        worktree_sync: Arc<WorktreeAssociationSubscriber>,
    ) -> Self {
        Self {
            gate_sync,
            title_sync,
            worktree_sync,
        }
    }

    /// Dispatch a single `ChatRuntimeEvent` to all attached subscribers.
    pub fn dispatch_event(&self, event: &ChatRuntimeEvent) {
        self.gate_sync.handle_runtime_event(event);
        self.title_sync.handle_runtime_event(event);
        self.worktree_sync.handle_runtime_event(event);
    }

    /// Spawn a background Tokio task consuming `ChatRuntimeEvent` from the
    /// runtime's broadcast stream until the channel closes.
    pub fn spawn_event_loop(
        &self,
        mut rx: broadcast::Receiver<ChatRuntimeEvent>,
    ) -> JoinHandle<()> {
        let subscribers = self.clone();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(event) => subscribers.dispatch_event(&event),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        })
    }
}
