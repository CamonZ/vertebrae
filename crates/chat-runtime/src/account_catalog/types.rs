//! Shared transport-neutral types for the account-scoped chat catalog adapter.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use uuid::Uuid;
use vertebrae_core::PermissionMode;
use vertebrae_review_engine::review_threads::ReviewThread;

use crate::{LocalChatGateBinding, LocalChatHarnessKind};

/// Configured project descriptor supplied by the host application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct CatalogProject {
    pub project_id: String,
    pub slug: String,
    pub path: String,
}

/// Only hashes and successful per-invocation decisions cross the catalog boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Classification {
    pub tool_id: String,
    pub input_hash: String,
    pub classifier_fingerprint: String,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum LocalChatActivityStatus {
    #[default]
    Idle,
    Working,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct LocalChatDiscussionBinding {
    pub worktree_path: Option<String>,
    pub review_thread_id: Uuid,
    pub parent_chat_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct CatalogMetadata {
    pub label: String,
    pub title: Option<String>,
    pub title_status: Option<String>,
    pub title_confidence: Option<f64>,
    pub title_user_message_count: u32,
    pub harness: LocalChatHarnessKind,
    /// Provider the session was started with; absent means the harness's
    /// built-in provider.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub selected_model_id: Option<String>,
    pub selected_reasoning_effort: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub selected_speed_tier: Option<String>,
    pub selected_personality: Option<String>,
    pub permission_mode: Option<PermissionMode>,
    pub created_at: String,
    pub updated_at: String,
    pub provider_resume_id: Option<String>,
    /// Provider lineage used to group history without opening conversations.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub provider_parent_resume_id: Option<String>,
    pub thread_total_tokens: Option<u32>,
    pub message_count: u32,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub has_user_message: Option<bool>,
    pub lifecycle: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalChatSessionIndexEntry {
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub activity_status: LocalChatActivityStatus,
    /// Optional association metadata; no raw tool payloads.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub association: Option<Value>,
    pub id: String,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub discussion_binding: Option<LocalChatDiscussionBinding>,
    #[serde(flatten)]
    pub metadata: CatalogMetadata,
    pub project_path: Option<String>,
    /// Local steering attribution for provider transcripts without turn boundaries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub steering_turn_ids: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub queued_messages: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub parent_chat_id: Option<String>,
    /// Waiting `human_input` gate the chat resolves; Resolve reopens the chat
    /// bound to the same run and step.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub gate: Option<LocalChatGateBinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct SaveLocalChatSessionIndexInput {
    pub sessions: Vec<LocalChatSessionIndexEntry>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub deleted_ids: Vec<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub changed_ids: Option<Vec<String>>,
}

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct LocalChatProjectHistory {
    pub sessions: Vec<LocalChatSessionIndexEntry>,
    pub excluded_ids: Vec<String>,
}

/// On-disk session index container format (legacy array or versioned object).
#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum IndexFile {
    Legacy(Vec<Value>),
    Versioned { version: u64, sessions: Vec<Value> },
}

impl IndexFile {
    pub fn read(path: &Path) -> Result<Self, super::CommandError> {
        match super::transport_read(path)? {
            Some(raw) if !raw.iter().all(u8::is_ascii_whitespace) => {
                serde_json::from_slice(&raw).map_err(|_| invalid_session_index())
            }
            _ => Ok(Self::Legacy(Vec::new())),
        }
    }

    pub fn rows(&mut self) -> Result<&mut Vec<Value>, super::CommandError> {
        match self {
            Self::Legacy(rows)
            | Self::Versioned {
                version: 1,
                sessions: rows,
            } => Ok(rows),
            Self::Versioned { .. } => Err(invalid_session_index()),
        }
    }

    pub fn write(&self, path: &Path) -> Result<(), super::CommandError> {
        let bytes = serde_json::to_vec(self).map_err(|_| invalid_session_index())?;
        super::transport_write(path, &bytes)
    }
}

pub fn remove_index(path: &Path) -> Result<(), super::CommandError> {
    #[cfg(not(test))]
    if super::has_daemon_socket() {
        return super::transport_write(path, b"[]");
    }
    match std::fs::remove_file(path) {
        Ok(()) => std::fs::File::open(path.parent().ok_or_else(invalid_session_index)?)
            .and_then(|dir| dir.sync_all())
            .map_err(|_| invalid_session_index()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(invalid_session_index()),
    }
}

fn invalid_session_index() -> super::CommandError {
    super::CommandError {
        message: "Invalid local chat session index; source retained".into(),
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CatalogChange {
    pub project_id: String,
    pub installation_id: String,
    pub chat_id: String,
    pub revision: u64,
    pub payload: Value,
}

/// Visible result of a merged CDC entry; `session` is `None` for a tombstone.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntryChanged {
    pub session_id: String,
    pub session: Option<LocalChatSessionIndexEntry>,
}

/// Review thread change emitted by the catalog adapter after a durable write or CDC merge.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThreadChangedPayload {
    pub project_id: String,
    pub thread_id: Uuid,
    pub thread: Option<ReviewThread>,
}

/// Events produced by catalog adapter mutations so the host surface can broadcast them.
#[derive(Clone, Debug, Default, Serialize)]
pub struct CatalogSideEffects {
    pub thread_changes: Vec<ReviewThreadChangedPayload>,
    pub recovered_projects: Vec<String>,
}

pub enum SyncRequest<'a> {
    Recover,
    Edit {
        deleted_ids: &'a [String],
        changed_ids: Option<&'a [String]>,
    },
}
