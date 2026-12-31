//! Unified SQLite WAL local chat store (`local-chat.db`) and rollback-safe legacy importer.
//!
//! Replaces the 6 fragmented local chat JSON/JSONL files under
//! `vertebrae_installer::data_dir()` with a single transactional SQLite WAL
//! database (`0o600` permissions on macOS/Linux) with `PRAGMA user_version`
//! migrations. Provider-owned transcripts (`~/.claude`, `~/.codex`) remain
//! read-only and Git refs (`refs/vertebrae/*`) remain in each project's `.git`.

mod catalog;
pub(crate) mod chat_visibility;
pub mod importer;
mod installation;
mod ops;
pub mod review_discussions;
pub mod review_edits;
mod review_findings;
pub mod review_stories;
pub mod reviews;
pub mod schema;
pub mod types;
pub mod workspace;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rusqlite::Connection;
use vertebrae_project_registry::ProjectRegistry;

pub use importer::{import_legacy_data_dir, import_legacy_data_dir_with_hook, LegacyImportOptions};
pub use installation::LEGACY_INSTALLATION_ID_FILENAME;
pub use ops::{DispatchQueuedTurn, QuarantineEntry, TransitionWithTranscript};
pub use review_discussions::{
    is_review_discussion, new_review_discussion_id, NewReviewDiscussion, ReviewDiscussionAgent,
    ReviewDiscussionAnchor, ReviewDiscussionRecord,
};
pub use review_edits::{ReviewEditRecord, ReviewEditStatus, RevisionStep};
pub use review_stories::{FinishedStory, StoryMode, StoryRecord, StoryWrite};
pub use reviews::{
    NewReview, NewRevision, ReviewMerge, ReviewRecord, ReviewRevision, RevisionHolder, StoredMerge,
};
pub use schema::CURRENT_SCHEMA_VERSION;
pub use types::{
    AcpTranscriptEntry, AnnotationRecord, CatalogEntryRecord, ConversationRecord, ImportReport,
    ImportStage, PendingPermissionRecord, QuarantinedRecord, QueuedMessageRecord, StoreError,
    TurnAttemptRecord, TurnAttemptState, ValidationSummary,
};
pub use workspace::{
    ChatDraftSaveOutcome, ChatWorkspaceSaveOutcome, ChatWorkspaceScope, ClearChatDraftInput,
    PersistedChatDraft, PersistedChatWorkspaceSnapshot, PersistedProjectScope,
    PersistedWorkspacePane, SaveChatDraftInput, SaveChatWorkspaceInput,
};

/// Default database filename under `vertebrae_installer::data_dir()`.
pub const LOCAL_CHAT_DB_FILENAME: &str = "local-chat.db";

/// Transactional SQLite WAL store for daemon-owned local chat state.
#[derive(Clone)]
pub struct LocalChatStore {
    path: PathBuf,
    conn: Arc<Mutex<Connection>>,
}

impl LocalChatStore {
    /// Open or create `local-chat.db` in `vertebrae_installer::data_dir()`.
    pub fn open_default() -> Result<Self, StoreError> {
        let root = vertebrae_installer::data_dir()
            .map_err(|error| StoreError::InvalidInput(error.to_string()))?;
        Self::open(root.join(LOCAL_CHAT_DB_FILENAME))
    }

    /// Open or create a SQLite WAL local chat store at `path`.
    ///
    /// Enforces `0o600` permissions on the database file on macOS/Linux.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                fs::create_dir_all(parent)?;
                set_private_dir_permissions(parent)?;
            }
        }

        ensure_private_file_exists(&path)?;
        let mut conn = Connection::open(&path)?;
        schema::configure_and_migrate(&mut conn)?;
        set_private_db_and_sidecar_permissions(&path)?;

        Ok(Self {
            path,
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Path to the underlying SQLite database file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The projects with a checkout on this machine, kept in this database.
    pub fn project_registry(&self) -> ProjectRegistry {
        ProjectRegistry::in_database(&self.path)
    }

    /// Return the current `PRAGMA user_version` of the open database.
    pub fn schema_version(&self) -> Result<u32, StoreError> {
        self.with_conn(|conn| {
            let version: u32 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
            Ok(version)
        })
    }

    /// Return the active SQLite `PRAGMA journal_mode` (expected `"wal"`).
    pub fn journal_mode(&self) -> Result<String, StoreError> {
        self.with_conn(|conn| {
            let mode: String = conn.query_row("PRAGMA journal_mode;", [], |row| row.get(0))?;
            Ok(mode)
        })
    }

    pub(crate) fn with_conn<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let mut guard = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&mut guard)
    }
}

fn sidecar_path(db_path: &Path, suffix: &str) -> PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn set_private_db_and_sidecar_permissions(db_path: &Path) -> Result<(), StoreError> {
    set_private_file_permissions(db_path)?;
    set_private_file_permissions(&sidecar_path(db_path, "-wal"))?;
    set_private_file_permissions(&sidecar_path(db_path, "-shm"))?;
    Ok(())
}

#[cfg(unix)]
fn ensure_private_file_exists(path: &Path) -> Result<(), StoreError> {
    use std::os::unix::fs::OpenOptionsExt;
    match fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(not(unix))]
fn ensure_private_file_exists(_path: &Path) -> Result<(), StoreError> {
    Ok(())
}

#[cfg(unix)]
pub(crate) fn set_private_file_permissions(path: &Path) -> Result<(), StoreError> {
    use std::os::unix::fs::PermissionsExt;
    if path.exists() {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn set_private_file_permissions(_path: &Path) -> Result<(), StoreError> {
    Ok(())
}

#[cfg(unix)]
pub(crate) fn set_private_dir_permissions(path: &Path) -> Result<(), StoreError> {
    use std::os::unix::fs::PermissionsExt;
    if path.exists() {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn set_private_dir_permissions(_path: &Path) -> Result<(), StoreError> {
    Ok(())
}
