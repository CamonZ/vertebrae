//! Transactional SQLite persistence for chat workspace layout and composer drafts.
//!
//! All records are scoped by `(account_id, workspace_id)`. Layouts store only
//! ordered pane references (never transcripts or ephemeral scroll requests).
//! Drafts are stored independently of both layout panes and outgoing message
//! queues so closing or switching tabs preserves unsent input.

use std::collections::HashSet;

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{LocalChatStore, StoreError};

/// Project scope reference stored on read-only run panes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PersistedProjectScope {
    pub connection_id: String,
    pub project_id: String,
}

/// Ordered pane reference inside a saved chat workspace layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PersistedWorkspacePane {
    Local {
        id: String,
        session_id: String,
    },
    Run {
        id: String,
        task_id: String,
        run_id: String,
        #[serde(default)]
        focus_thread_id: Option<String>,
        #[serde(default)]
        scope: Option<PersistedProjectScope>,
    },
}

impl PersistedWorkspacePane {
    pub fn id(&self) -> &str {
        match self {
            Self::Local { id, .. } | Self::Run { id, .. } => id,
        }
    }
}

/// Scope key isolating workspace layout and drafts per account and workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ChatWorkspaceScope {
    pub account_id: String,
    pub workspace_id: String,
}

/// Saved workspace layout snapshot returned on GUI restore.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PersistedChatWorkspaceSnapshot {
    pub order: Vec<PersistedWorkspacePane>,
    pub active_id: Option<String>,
    pub panel_open: bool,
    pub revision: u64,
    pub updated_at: String,
}

/// Input payload for atomically persisting a chat workspace layout snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct SaveChatWorkspaceInput {
    pub account_id: String,
    pub workspace_id: String,
    pub order: Vec<PersistedWorkspacePane>,
    pub active_id: Option<String>,
    pub panel_open: bool,
    pub revision: u64,
    pub updated_at: String,
}

/// Outcome of a revision-guarded workspace layout save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ChatWorkspaceSaveOutcome {
    pub applied: bool,
    pub revision: u64,
}

/// Persisted composer draft for a single conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PersistedChatDraft {
    pub account_id: String,
    pub workspace_id: String,
    pub conversation_id: String,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<Value>,
    pub revision: u64,
    pub updated_at: String,
}

/// Input payload for saving a conversation's draft text and durable attachment refs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct SaveChatDraftInput {
    pub account_id: String,
    pub workspace_id: String,
    pub conversation_id: String,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<Value>,
    pub revision: u64,
    pub updated_at: String,
}

/// Input payload for clearing a conversation's draft with a revision tombstone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ClearChatDraftInput {
    pub account_id: String,
    pub workspace_id: String,
    pub conversation_id: String,
    pub revision: u64,
    pub updated_at: String,
}

/// Outcome of a revision-guarded composer draft write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ChatDraftSaveOutcome {
    pub applied: bool,
    pub revision: u64,
}

fn require_non_empty<'a>(field: &str, value: &'a str) -> Result<&'a str, StoreError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(StoreError::InvalidInput(format!(
            "{field} must not be empty"
        )));
    }
    Ok(trimmed)
}

fn to_i64_revision(revision: u64) -> Result<i64, StoreError> {
    i64::try_from(revision)
        .map_err(|_| StoreError::InvalidInput("revision exceeds i64 range".to_string()))
}

fn validate_panes(order: &[PersistedWorkspacePane]) -> Result<(), StoreError> {
    let mut seen = HashSet::with_capacity(order.len());
    for pane in order {
        let id = require_non_empty("pane.id", pane.id())?;
        if !seen.insert(id) {
            return Err(StoreError::InvalidInput(format!(
                "duplicate pane id '{id}' in workspace layout"
            )));
        }
        match pane {
            PersistedWorkspacePane::Local { session_id, .. } => {
                require_non_empty("pane.session_id", session_id)?;
            }
            PersistedWorkspacePane::Run {
                task_id, run_id, ..
            } => {
                require_non_empty("pane.task_id", task_id)?;
                require_non_empty("pane.run_id", run_id)?;
            }
        }
    }
    Ok(())
}

type RawPaneRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn decode_workspace_pane(row: RawPaneRow) -> Option<PersistedWorkspacePane> {
    let (
        id,
        kind,
        session_id,
        task_id,
        run_id,
        focus_thread_id,
        scope_connection_id,
        scope_project_id,
    ) = row;
    match kind.as_str() {
        "local" => session_id
            .filter(|s| !s.trim().is_empty())
            .map(|session_id| PersistedWorkspacePane::Local { id, session_id }),
        "run" => {
            let task_id = task_id.filter(|s| !s.trim().is_empty())?;
            let run_id = run_id.filter(|s| !s.trim().is_empty())?;
            let scope = match (scope_connection_id, scope_project_id) {
                (Some(connection_id), Some(project_id))
                    if !connection_id.trim().is_empty() && !project_id.trim().is_empty() =>
                {
                    Some(PersistedProjectScope {
                        connection_id,
                        project_id,
                    })
                }
                _ => None,
            };
            Some(PersistedWorkspacePane::Run {
                id,
                task_id,
                run_id,
                focus_thread_id,
                scope,
            })
        }
        _ => None,
    }
}

fn load_workspace_panes(
    conn: &rusqlite::Connection,
    account_id: &str,
    workspace_id: &str,
) -> Result<Vec<PersistedWorkspacePane>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT pane_id, kind, session_id, task_id, run_id, focus_thread_id,
                scope_connection_id, scope_project_id
         FROM chat_workspace_panes
         WHERE account_id = ?1 AND workspace_id = ?2
         ORDER BY position ASC",
    )?;
    let rows = stmt.query_map(params![account_id, workspace_id], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
            row.get(5)?,
            row.get(6)?,
            row.get(7)?,
        ))
    })?;
    let mut order = Vec::new();
    for row in rows {
        if let Some(pane) = decode_workspace_pane(row?) {
            order.push(pane);
        }
    }
    Ok(order)
}

fn insert_workspace_panes(
    tx: &rusqlite::Transaction<'_>,
    account_id: &str,
    workspace_id: &str,
    order: &[PersistedWorkspacePane],
) -> Result<(), StoreError> {
    let mut stmt = tx.prepare(
        "INSERT INTO chat_workspace_panes (
            account_id, workspace_id, position, pane_id, kind,
            session_id, task_id, run_id, focus_thread_id,
            scope_connection_id, scope_project_id
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )?;
    for (index, pane) in order.iter().enumerate() {
        let position = i64::try_from(index).unwrap_or(i64::MAX);
        match pane {
            PersistedWorkspacePane::Local { id, session_id } => {
                stmt.execute(params![
                    account_id,
                    workspace_id,
                    position,
                    id,
                    "local",
                    session_id,
                    Option::<String>::None,
                    Option::<String>::None,
                    Option::<String>::None,
                    Option::<String>::None,
                    Option::<String>::None,
                ])?;
            }
            PersistedWorkspacePane::Run {
                id,
                task_id,
                run_id,
                focus_thread_id,
                scope,
            } => {
                stmt.execute(params![
                    account_id,
                    workspace_id,
                    position,
                    id,
                    "run",
                    Option::<String>::None,
                    task_id,
                    run_id,
                    focus_thread_id,
                    scope.as_ref().map(|s| s.connection_id.as_str()),
                    scope.as_ref().map(|s| s.project_id.as_str()),
                ])?;
            }
        }
    }
    Ok(())
}

impl LocalChatStore {
    /// Load the saved workspace layout for `(account_id, workspace_id)`.
    ///
    /// Returns `Ok(None)` on a fresh launch with no saved state, and
    /// `Ok(Some(snapshot))` (possibly with an empty `order`) when a layout
    /// has been explicitly persisted.
    pub fn load_chat_workspace(
        &self,
        scope: &ChatWorkspaceScope,
    ) -> Result<Option<PersistedChatWorkspaceSnapshot>, StoreError> {
        let account_id = require_non_empty("account_id", &scope.account_id)?;
        let workspace_id = require_non_empty("workspace_id", &scope.workspace_id)?;

        self.with_conn(|conn| {
            let header: Option<(Option<String>, i64, i64, String)> = conn
                .query_row(
                    "SELECT active_pane_id, panel_open, revision, updated_at
                     FROM chat_workspace_state
                     WHERE account_id = ?1 AND workspace_id = ?2 AND is_initialized = 1",
                    params![account_id, workspace_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;

            let Some((active_id, panel_open, revision, updated_at)) = header else {
                return Ok(None);
            };

            let order = load_workspace_panes(conn, account_id, workspace_id)?;
            let resolved_active = active_id
                .filter(|id| order.iter().any(|pane| pane.id() == id))
                .or_else(|| order.first().map(|pane| pane.id().to_string()));

            Ok(Some(PersistedChatWorkspaceSnapshot {
                order,
                active_id: resolved_active,
                panel_open: panel_open != 0,
                revision: u64::try_from(revision).unwrap_or(0),
                updated_at,
            }))
        })
    }

    /// Atomically persist a workspace layout snapshot for `(account_id, workspace_id)`.
    ///
    /// Writes with `revision <= stored_revision` are rejected as stale so late
    /// out-of-order writes can never overwrite newer durable state.
    pub fn save_chat_workspace(
        &self,
        input: &SaveChatWorkspaceInput,
    ) -> Result<ChatWorkspaceSaveOutcome, StoreError> {
        let account_id = require_non_empty("account_id", &input.account_id)?;
        let workspace_id = require_non_empty("workspace_id", &input.workspace_id)?;
        validate_panes(&input.order)?;
        let next_revision = to_i64_revision(input.revision)?;

        let active_id = input
            .active_id
            .as_deref()
            .filter(|id| input.order.iter().any(|pane| pane.id() == *id))
            .map(ToOwned::to_owned)
            .or_else(|| input.order.first().map(|pane| pane.id().to_string()));

        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let existing_revision: Option<i64> = tx
                .query_row(
                    "SELECT revision FROM chat_workspace_state
                     WHERE account_id = ?1 AND workspace_id = ?2",
                    params![account_id, workspace_id],
                    |row| row.get(0),
                )
                .optional()?;

            if let Some(current) = existing_revision {
                if next_revision <= current {
                    return Ok(ChatWorkspaceSaveOutcome {
                        applied: false,
                        revision: u64::try_from(current).unwrap_or(0),
                    });
                }
            }

            tx.execute(
                "INSERT INTO chat_workspace_state (
                    account_id, workspace_id, schema_version, active_pane_id,
                    panel_open, is_initialized, revision, updated_at
                 ) VALUES (?1, ?2, 1, ?3, ?4, 1, ?5, ?6)
                 ON CONFLICT(account_id, workspace_id) DO UPDATE SET
                    active_pane_id = excluded.active_pane_id,
                    panel_open = excluded.panel_open,
                    is_initialized = 1,
                    revision = excluded.revision,
                    updated_at = excluded.updated_at",
                params![
                    account_id,
                    workspace_id,
                    active_id,
                    i64::from(input.panel_open),
                    next_revision,
                    input.updated_at,
                ],
            )?;

            tx.execute(
                "DELETE FROM chat_workspace_panes
                 WHERE account_id = ?1 AND workspace_id = ?2",
                params![account_id, workspace_id],
            )?;
            insert_workspace_panes(&tx, account_id, workspace_id, &input.order)?;
            tx.commit()?;
            Ok(ChatWorkspaceSaveOutcome {
                applied: true,
                revision: input.revision,
            })
        })
    }

    /// Load all non-empty composer drafts for `(account_id, workspace_id)`.
    ///
    /// Draft tombstones (empty text and no attachments) are retained internally
    /// to reject stale autosaves, but are filtered out of the returned list.
    /// Corrupt `attachments_json` rows degrade to an empty attachment list so
    /// draft text is never lost.
    pub fn load_chat_drafts(
        &self,
        scope: &ChatWorkspaceScope,
    ) -> Result<Vec<PersistedChatDraft>, StoreError> {
        let account_id = require_non_empty("account_id", &scope.account_id)?;
        let workspace_id = require_non_empty("workspace_id", &scope.workspace_id)?;

        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT conversation_id, text, attachments_json, revision, updated_at
                 FROM chat_composer_drafts
                 WHERE account_id = ?1 AND workspace_id = ?2
                 ORDER BY updated_at DESC, conversation_id ASC",
            )?;
            let rows = stmt.query_map(params![account_id, workspace_id], |row| {
                let conversation_id: String = row.get(0)?;
                let text: String = row.get(1)?;
                let attachments_json: String = row.get(2)?;
                let revision: i64 = row.get(3)?;
                let updated_at: String = row.get(4)?;
                Ok((
                    conversation_id,
                    text,
                    attachments_json,
                    revision,
                    updated_at,
                ))
            })?;

            let mut drafts = Vec::new();
            for row in rows {
                let (conversation_id, text, attachments_json, revision, updated_at) = row?;
                let attachments: Vec<Value> =
                    serde_json::from_str::<Vec<Value>>(&attachments_json).unwrap_or_default();
                if text.is_empty() && attachments.is_empty() {
                    continue;
                }
                drafts.push(PersistedChatDraft {
                    account_id: account_id.to_string(),
                    workspace_id: workspace_id.to_string(),
                    conversation_id,
                    text,
                    attachments,
                    revision: u64::try_from(revision).unwrap_or(0),
                    updated_at,
                });
            }
            Ok(drafts)
        })
    }

    /// Return the current highest revision stored for every conversation draft
    /// in `(account_id, workspace_id)` (including cleared tombstones) so a
    /// restored GUI never starts its monotonic revision counter below disk.
    pub fn load_chat_draft_revisions(
        &self,
        scope: &ChatWorkspaceScope,
    ) -> Result<std::collections::BTreeMap<String, u64>, StoreError> {
        let account_id = require_non_empty("account_id", &scope.account_id)?;
        let workspace_id = require_non_empty("workspace_id", &scope.workspace_id)?;

        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT conversation_id, revision
                 FROM chat_composer_drafts
                 WHERE account_id = ?1 AND workspace_id = ?2",
            )?;
            let rows = stmt.query_map(params![account_id, workspace_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            let mut map = std::collections::BTreeMap::new();
            for row in rows {
                let (id, rev) = row?;
                map.insert(id, u64::try_from(rev).unwrap_or(0));
            }
            Ok(map)
        })
    }

    /// Save a conversation's draft text and durable attachment references.
    ///
    /// Rejects stale writes where `revision <= stored_revision`.
    pub fn save_chat_draft(
        &self,
        input: &SaveChatDraftInput,
    ) -> Result<ChatDraftSaveOutcome, StoreError> {
        let account_id = require_non_empty("account_id", &input.account_id)?;
        let workspace_id = require_non_empty("workspace_id", &input.workspace_id)?;
        let conversation_id = require_non_empty("conversation_id", &input.conversation_id)?;
        let next_revision = to_i64_revision(input.revision)?;
        let attachments_json = serde_json::to_string(&input.attachments)?;

        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let existing_revision: Option<i64> = tx
                .query_row(
                    "SELECT revision FROM chat_composer_drafts
                     WHERE account_id = ?1 AND workspace_id = ?2 AND conversation_id = ?3",
                    params![account_id, workspace_id, conversation_id],
                    |row| row.get(0),
                )
                .optional()?;

            if let Some(current) = existing_revision {
                if next_revision <= current {
                    return Ok(ChatDraftSaveOutcome {
                        applied: false,
                        revision: u64::try_from(current).unwrap_or(0),
                    });
                }
            }

            tx.execute(
                "INSERT INTO chat_composer_drafts (
                    account_id, workspace_id, conversation_id, text,
                    attachments_json, revision, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(account_id, workspace_id, conversation_id) DO UPDATE SET
                    text = excluded.text,
                    attachments_json = excluded.attachments_json,
                    revision = excluded.revision,
                    updated_at = excluded.updated_at",
                params![
                    account_id,
                    workspace_id,
                    conversation_id,
                    input.text,
                    attachments_json,
                    next_revision,
                    input.updated_at,
                ],
            )?;

            tx.commit()?;
            Ok(ChatDraftSaveOutcome {
                applied: true,
                revision: input.revision,
            })
        })
    }

    /// Clear a conversation's draft by writing an empty tombstone at `revision`.
    ///
    /// Keeps the revision fence so any delayed autosave from an older revision
    /// cannot resurrect a submitted or discarded draft.
    pub fn clear_chat_draft(
        &self,
        input: &ClearChatDraftInput,
    ) -> Result<ChatDraftSaveOutcome, StoreError> {
        let save = SaveChatDraftInput {
            account_id: input.account_id.clone(),
            workspace_id: input.workspace_id.clone(),
            conversation_id: input.conversation_id.clone(),
            text: String::new(),
            attachments: Vec::new(),
            revision: input.revision,
            updated_at: input.updated_at.clone(),
        };
        self.save_chat_draft(&save)
    }

    /// Checkpoint the SQLite WAL file without blocking concurrent readers so
    /// an intentional restart or updater relaunch flushes committed snapshots.
    pub fn flush_chat_persistence(&self) -> Result<(), StoreError> {
        self.with_conn(|conn| {
            conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);")?;
            Ok(())
        })
    }
}
