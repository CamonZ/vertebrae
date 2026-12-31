//! Domain records and error types for the unified SQLite WAL local chat store.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

/// Errors returned by [`super::LocalChatStore`] and the legacy importer.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error(
        "Unsupported local-chat.db schema version {found} (maximum supported is {max_supported})"
    )]
    UnsupportedSchemaVersion { found: u32, max_supported: u32 },
    #[error("Invalid store input: {0}")]
    InvalidInput(String),
    #[error("Invalid legacy installation ID in {}: {reason}; refusing to replace it", path.display())]
    InvalidLegacyInstallationId { path: PathBuf, reason: String },
    #[error(
        "Installation ID {stored} in local-chat.db conflicts with {legacy} in {}; refusing to replace either",
        path.display()
    )]
    ConflictingInstallationId {
        stored: Uuid,
        legacy: Uuid,
        path: PathBuf,
    },
    #[error("local-chat.db has no installation ID yet; vtb-daemon creates it when it starts")]
    MissingInstallationId,
    #[error("Legacy import interrupted at stage {stage:?}")]
    Interrupted { stage: ImportStage },
}

/// Persisted conversation metadata owned by the local chat runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationRecord {
    pub id: String,
    pub harness: String,
    pub model: Option<String>,
    pub working_dir: Option<String>,
    pub project_path: Option<String>,
    pub provider_resume_id: Option<String>,
    pub provider_parent_resume_id: Option<String>,
    pub title: Option<String>,
    pub lifecycle: String,
    pub status: String,
    pub activity_status: String,
    pub message_count: u32,
    pub has_user_message: bool,
    pub thread_total_tokens: Option<u32>,
    pub parent_chat_id: Option<String>,
    /// Catalog-only preferences and title details, excluding runtime-owned fields.
    #[serde(default)]
    pub catalog_metadata_json: Option<Value>,
    pub association_json: Option<Value>,
    pub discussion_binding_json: Option<Value>,
    pub gate_json: Option<Value>,
    pub steering_turn_ids_json: Option<Value>,
    pub queue_paused: bool,
    pub deleted: bool,
    pub created_at: String,
    pub updated_at: String,
}

impl ConversationRecord {
    /// Construct a minimal conversation record with sensible defaults.
    pub fn new(id: impl Into<String>, harness: impl Into<String>, now: impl Into<String>) -> Self {
        let timestamp = now.into();
        Self {
            id: id.into(),
            harness: harness.into(),
            model: None,
            working_dir: None,
            project_path: None,
            provider_resume_id: None,
            provider_parent_resume_id: None,
            title: None,
            lifecycle: "active".to_string(),
            status: "idle".to_string(),
            activity_status: "idle".to_string(),
            message_count: 0,
            has_user_message: false,
            thread_total_tokens: None,
            parent_chat_id: None,
            catalog_metadata_json: None,
            association_json: None,
            discussion_binding_json: None,
            gate_json: None,
            steering_turn_ids_json: None,
            queue_paused: false,
            deleted: false,
            created_at: timestamp.clone(),
            updated_at: timestamp,
        }
    }
}

/// Lifecycle state of a persisted turn attempt in the Turn Attempt Ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnAttemptState {
    Queued,
    Dispatched,
    Confirmed,
    Completed,
    Uncertain,
}

impl TurnAttemptState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Dispatched => "dispatched",
            Self::Confirmed => "confirmed",
            Self::Completed => "completed",
            Self::Uncertain => "uncertain",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw {
            "queued" => Ok(Self::Queued),
            "dispatched" => Ok(Self::Dispatched),
            "confirmed" => Ok(Self::Confirmed),
            "completed" => Ok(Self::Completed),
            "uncertain" => Ok(Self::Uncertain),
            other => Err(StoreError::InvalidInput(format!(
                "unknown turn attempt state '{other}'"
            ))),
        }
    }
}

/// Persisted turn attempt ledger row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnAttemptRecord {
    pub request_id: String,
    pub conversation_id: String,
    pub generation: u64,
    pub provider_turn_id: Option<String>,
    pub prompt_text: String,
    pub state: TurnAttemptState,
    pub error_message: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Ordered queued message waiting to be dispatched for a conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedMessageRecord {
    pub id: i64,
    pub conversation_id: String,
    pub position: i64,
    pub request_id: String,
    pub content: String,
    pub created_at: String,
}

/// Incremental ACP transcript entry stored in `acp_transcript_entries`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpTranscriptEntry {
    pub id: i64,
    pub conversation_id: String,
    pub seq: i64,
    pub payload_json: Value,
    pub created_at: String,
}

/// Pending permission request bound to `(conversation_id, generation, turn_id)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingPermissionRecord {
    pub permission_id: String,
    pub conversation_id: String,
    pub generation: u64,
    pub turn_id: Option<String>,
    pub payload_json: Value,
    pub status: String,
    pub created_at: String,
    pub resolved_at: Option<String>,
}

/// Persisted local chat annotation or worktree history record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnotationRecord {
    pub id: i64,
    pub conversation_id: String,
    pub tool_id: String,
    pub kind: String,
    pub subject_json: Option<Value>,
    pub payload_json: Value,
    pub record_json: Option<Value>,
    pub deleted: bool,
    pub created_at: String,
}

/// Persisted catalog outbox entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntryRecord {
    pub scope: String,
    pub entity_key: String,
    pub project_id: String,
    pub payload_json: Value,
    pub tombstone: bool,
    pub updated_at: String,
}

/// Corrupt legacy record quarantined during import with an actionable diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuarantinedRecord {
    pub id: i64,
    pub source_file: String,
    pub record_ref: String,
    pub error_message: String,
    pub raw_content: String,
    pub quarantined_at: String,
}

/// Ordered stages of the rollback-safe legacy importer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportStage {
    Snapshot,
    ImportSessionIndex,
    BackfillCatalogMetadata,
    ImportCatalog,
    ImportQueues,
    ImportAcpTranscripts,
    ImportAnnotations,
    ImportAppState,
    Validate,
}

impl ImportStage {
    /// All stages in execution order.
    pub const ALL: [Self; 9] = [
        Self::Snapshot,
        Self::ImportSessionIndex,
        Self::BackfillCatalogMetadata,
        Self::ImportCatalog,
        Self::ImportQueues,
        Self::ImportAcpTranscripts,
        Self::ImportAnnotations,
        Self::ImportAppState,
        Self::Validate,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Snapshot => "snapshot",
            Self::ImportSessionIndex => "import_session_index",
            Self::BackfillCatalogMetadata => "backfill_catalog_metadata",
            Self::ImportCatalog => "import_catalog",
            Self::ImportQueues => "import_queues",
            Self::ImportAcpTranscripts => "import_acp_transcripts",
            Self::ImportAnnotations => "import_annotations",
            Self::ImportAppState => "import_app_state",
            Self::Validate => "validate",
        }
    }
}

/// Post-import validation counts across imported entities.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationSummary {
    pub conversation_count: usize,
    pub queued_message_count: usize,
    pub acp_transcript_entry_count: usize,
    pub annotation_count: usize,
    pub worktree_history_count: usize,
    pub task_association_count: usize,
    pub catalog_entry_count: usize,
    pub quarantined_count: usize,
}

/// Result of running the staged legacy importer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReport {
    pub snapshot_dir: String,
    pub validation: ValidationSummary,
    pub quarantined: Vec<QuarantinedRecord>,
}
