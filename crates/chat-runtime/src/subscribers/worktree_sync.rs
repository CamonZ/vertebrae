//! Task/worktree association and worktree delta / file-history recording subscriber.
//!
//! Replaces frontend `useChatAssociation.ts` recording-target synchronization and
//! attaches worktree delta recording to `crates/chat-runtime`'s event stream so
//! associations and deltas are recorded with zero React/Tauri mounted.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map};

use crate::catalog_sync::CatalogSyncEngine;
use crate::client::{ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeEvent};
use crate::events::LocalChatEvent;
use crate::store::{AnnotationRecord, LocalChatStore};
use crate::subscribers::patch_chat_catalog_record;

/// Task/worktree association state for a conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationAssociation {
    pub conversation_id: String,
    pub project_id: String,
    pub backend_session_id: Option<String>,
    pub ticket_id: Option<String>,
    pub worktree_path: Option<String>,
    pub intended_branch: Option<String>,
}

/// Recorded worktree delta produced by a completed tool call or file change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedWorktreeDelta {
    pub conversation_id: String,
    pub turn_id: String,
    pub tool_id: String,
    pub worktree_path: String,
    pub changed_files: Vec<String>,
    pub recorded_at: String,
}

/// Decoupled subscriber that tracks conversation task/worktree associations,
/// forwards `SetRecordingWorktree` commands to live sessions, and records
/// worktree deltas into `LocalChatStore` and `CatalogSyncEngine`.
pub struct WorktreeAssociationSubscriber {
    store: Option<Arc<LocalChatStore>>,
    catalog: Option<Arc<CatalogSyncEngine>>,
    associations: Mutex<BTreeMap<String, ConversationAssociation>>,
    /// Maps `backend_session_id` -> `conversation_id` for stream event attribution.
    backend_to_conversation: Mutex<BTreeMap<String, String>>,
    deltas: Mutex<BTreeMap<String, Vec<RecordedWorktreeDelta>>>,
}

impl WorktreeAssociationSubscriber {
    pub fn new(
        store: Option<Arc<LocalChatStore>>,
        catalog: Option<Arc<CatalogSyncEngine>>,
    ) -> Self {
        Self {
            store,
            catalog,
            associations: Mutex::new(BTreeMap::new()),
            backend_to_conversation: Mutex::new(BTreeMap::new()),
            deltas: Mutex::new(BTreeMap::new()),
        }
    }

    fn lock_associations(
        &self,
    ) -> std::sync::MutexGuard<'_, BTreeMap<String, ConversationAssociation>> {
        self.associations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lock_backend_map(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, String>> {
        self.backend_to_conversation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lock_deltas(
        &self,
    ) -> std::sync::MutexGuard<'_, BTreeMap<String, Vec<RecordedWorktreeDelta>>> {
        self.deltas
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Update a conversation's task/worktree association, sync the recording
    /// target to any live backend session, and persist to the catalog.
    pub async fn update_association(
        &self,
        association: ConversationAssociation,
        client: Option<&dyn ChatRuntimeClient>,
    ) {
        if let Some(backend_id) = association.backend_session_id.as_deref() {
            self.lock_backend_map()
                .insert(backend_id.to_owned(), association.conversation_id.clone());
            if let Some(client) = client {
                let _ = client
                    .send_command(ChatRuntimeCommand::SetRecordingWorktree {
                        backend_session_id: backend_id.to_owned(),
                        worktree_path: association.worktree_path.clone(),
                        intended_branch: association.intended_branch.clone(),
                    })
                    .await;
            }
        }

        self.lock_associations()
            .insert(association.conversation_id.clone(), association.clone());

        if let Some(catalog) = &self.catalog {
            let mut patch = Map::new();
            patch.insert("ticket_id".to_owned(), json!(association.ticket_id));
            patch.insert("worktree_path".to_owned(), json!(association.worktree_path));
            patch.insert(
                "intended_branch".to_owned(),
                json!(association.intended_branch),
            );
            patch_chat_catalog_record(
                catalog,
                &association.project_id,
                &association.conversation_id,
                patch,
                chrono::Utc::now().to_rfc3339(),
            );
        }
    }

    /// Current association for a conversation.
    pub fn association(&self, conversation_id: &str) -> Option<ConversationAssociation> {
        self.lock_associations().get(conversation_id).cloned()
    }

    /// All recorded worktree deltas for a conversation.
    pub fn recorded_deltas(&self, conversation_id: &str) -> Vec<RecordedWorktreeDelta> {
        self.lock_deltas()
            .get(conversation_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Observe runtime stream events and record worktree deltas on completed
    /// file-change boundaries without requiring any UI mounted.
    pub fn handle_runtime_event(&self, event: &ChatRuntimeEvent) {
        let ChatRuntimeEvent::LocalChat(LocalChatEvent::FileChange(change)) = event else {
            return;
        };
        if change.status != "completed" || change.changes.is_empty() {
            return;
        }
        let conversation_id = self
            .lock_backend_map()
            .get(&change.backend_session_id)
            .cloned()
            .unwrap_or_else(|| change.backend_session_id.clone());

        let assoc = self.lock_associations().get(&conversation_id).cloned();
        let worktree_path = assoc
            .as_ref()
            .and_then(|a| a.worktree_path.clone())
            .unwrap_or_default();
        let project_id = assoc
            .as_ref()
            .map(|a| a.project_id.clone())
            .unwrap_or_else(|| "default".to_owned());

        let changed_files: Vec<String> = change.changes.iter().map(|c| c.path.clone()).collect();
        let recorded_at = chrono::Utc::now().to_rfc3339();
        let delta = RecordedWorktreeDelta {
            conversation_id: conversation_id.clone(),
            turn_id: change.turn_id.clone().unwrap_or_else(|| "turn".to_owned()),
            tool_id: change.tool_id.clone(),
            worktree_path,
            changed_files,
            recorded_at: recorded_at.clone(),
        };

        self.lock_deltas()
            .entry(conversation_id.clone())
            .or_default()
            .push(delta.clone());

        self.persist_worktree_delta(&conversation_id, &project_id, &delta, recorded_at);
    }

    fn persist_worktree_delta(
        &self,
        conversation_id: &str,
        project_id: &str,
        delta: &RecordedWorktreeDelta,
        recorded_at: String,
    ) {
        if let Some(store) = &self.store {
            let _ = store.upsert_annotation(&AnnotationRecord {
                id: 0,
                conversation_id: conversation_id.to_owned(),
                tool_id: delta.tool_id.clone(),
                kind: "worktree_delta".to_owned(),
                subject_json: None,
                payload_json: serde_json::to_value(delta).unwrap_or_else(|_| json!({})),
                record_json: None,
                deleted: false,
                created_at: recorded_at.clone(),
            });
        }

        if let Some(catalog) = &self.catalog {
            let count = self.lock_deltas().get(conversation_id).map_or(0, Vec::len);
            let mut patch = Map::new();
            patch.insert("worktree_delta_count".to_owned(), json!(count));
            patch.insert(
                "last_delta".to_owned(),
                serde_json::to_value(delta).unwrap_or_else(|_| json!({})),
            );
            patch_chat_catalog_record(catalog, project_id, conversation_id, patch, recorded_at);
        }
    }
}
