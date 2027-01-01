//! Versioned SQLite schema migrations driven by `PRAGMA user_version`.

use std::time::{Duration, Instant};

use rusqlite::{Connection, ErrorCode, TransactionBehavior};

use super::types::StoreError;

/// Current SQLite schema version for `local-chat.db`.
pub const CURRENT_SCHEMA_VERSION: u32 = 14;

pub(super) const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const WAL_RETRY_INTERVAL: Duration = Duration::from_millis(5);

const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS conversations (
    id TEXT PRIMARY KEY,
    harness TEXT NOT NULL,
    model TEXT,
    working_dir TEXT,
    project_path TEXT,
    provider_resume_id TEXT,
    provider_parent_resume_id TEXT,
    title TEXT,
    lifecycle TEXT NOT NULL DEFAULT 'active',
    status TEXT NOT NULL DEFAULT 'idle',
    activity_status TEXT NOT NULL DEFAULT 'idle',
    message_count INTEGER NOT NULL DEFAULT 0,
    has_user_message INTEGER NOT NULL DEFAULT 0,
    thread_total_tokens INTEGER,
    parent_chat_id TEXT,
    association_json TEXT,
    discussion_binding_json TEXT,
    gate_json TEXT,
    steering_turn_ids_json TEXT,
    queue_paused INTEGER NOT NULL DEFAULT 0,
    deleted INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS turn_attempts (
    request_id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    generation INTEGER NOT NULL,
    provider_turn_id TEXT,
    prompt_text TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('queued', 'dispatched', 'confirmed', 'completed', 'uncertain')),
    error_message TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_turn_attempts_conversation
    ON turn_attempts(conversation_id, created_at);

CREATE TABLE IF NOT EXISTS queued_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    request_id TEXT NOT NULL UNIQUE,
    content TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE(conversation_id, position)
);

CREATE INDEX IF NOT EXISTS idx_queued_messages_conversation_pos
    ON queued_messages(conversation_id, position);

CREATE TABLE IF NOT EXISTS acp_transcript_entries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    payload_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE(conversation_id, seq)
);

CREATE INDEX IF NOT EXISTS idx_acp_transcript_conversation_seq
    ON acp_transcript_entries(conversation_id, seq);

CREATE TABLE IF NOT EXISTS pending_permissions (
    permission_id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    generation INTEGER NOT NULL,
    turn_id TEXT,
    payload_json TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    created_at TEXT NOT NULL,
    resolved_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_pending_permissions_conversation
    ON pending_permissions(conversation_id, status);

CREATE TABLE IF NOT EXISTS annotations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    tool_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    subject_json TEXT,
    payload_json TEXT NOT NULL,
    record_json TEXT,
    deleted INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    UNIQUE(conversation_id, tool_id, kind)
);

CREATE INDEX IF NOT EXISTS idx_annotations_conversation
    ON annotations(conversation_id);

CREATE TABLE IF NOT EXISTS catalog_outbox (
    scope TEXT NOT NULL,
    entity_key TEXT NOT NULL,
    project_id TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    tombstone INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (scope, entity_key)
);

CREATE TABLE IF NOT EXISTS catalog_sidecars (
    kind TEXT NOT NULL,
    sidecar_key TEXT NOT NULL,
    value_json TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (kind, sidecar_key)
);

CREATE TABLE IF NOT EXISTS app_state (
    state_key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS migration_state (
    stage TEXT PRIMARY KEY,
    status TEXT NOT NULL,
    snapshot_dir TEXT,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS quarantined_records (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source_file TEXT NOT NULL,
    record_ref TEXT NOT NULL,
    error_message TEXT NOT NULL,
    raw_content TEXT NOT NULL,
    quarantined_at TEXT NOT NULL,
    UNIQUE(source_file, record_ref)
);
"#;

const SCHEMA_V3: &str = r#"
CREATE TABLE IF NOT EXISTS chat_workspace_state (
    account_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    schema_version INTEGER NOT NULL DEFAULT 1,
    active_pane_id TEXT,
    panel_open INTEGER NOT NULL DEFAULT 0,
    is_initialized INTEGER NOT NULL DEFAULT 1,
    revision INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (account_id, workspace_id)
);

CREATE TABLE IF NOT EXISTS chat_workspace_panes (
    account_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    pane_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('local', 'run')),
    session_id TEXT,
    task_id TEXT,
    run_id TEXT,
    focus_thread_id TEXT,
    scope_connection_id TEXT,
    scope_project_id TEXT,
    PRIMARY KEY (account_id, workspace_id, pane_id),
    UNIQUE (account_id, workspace_id, position),
    FOREIGN KEY (account_id, workspace_id)
        REFERENCES chat_workspace_state (account_id, workspace_id)
        ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_chat_workspace_panes_order
    ON chat_workspace_panes (account_id, workspace_id, position);

CREATE TABLE IF NOT EXISTS chat_composer_drafts (
    account_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    text TEXT NOT NULL DEFAULT '',
    attachments_json TEXT NOT NULL DEFAULT '[]',
    revision INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (account_id, workspace_id, conversation_id)
);
"#;

const SCHEMA_V4: &str = r#"
CREATE TABLE IF NOT EXISTS reviews (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    branch TEXT NOT NULL,
    base TEXT NOT NULL,
    ticket_id TEXT,
    pr_json TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (project_id, branch)
);

CREATE TABLE IF NOT EXISTS review_revisions (
    id TEXT PRIMARY KEY,
    review_id TEXT NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    number INTEGER NOT NULL,
    merge_base TEXT NOT NULL,
    head TEXT NOT NULL,
    snapshot TEXT,
    omitted_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (review_id, number)
);

CREATE TABLE IF NOT EXISTS review_chunks (
    revision_id TEXT NOT NULL REFERENCES review_revisions(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    path TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    scope TEXT NOT NULL,
    start_line INTEGER,
    end_line INTEGER,
    PRIMARY KEY (revision_id, position)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS review_revision_holders (
    revision_id TEXT NOT NULL REFERENCES review_revisions(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('story', 'finding', 'discussion')),
    holder_id TEXT NOT NULL,
    PRIMARY KEY (revision_id, kind, holder_id)
) WITHOUT ROWID;

CREATE INDEX IF NOT EXISTS idx_review_revision_holders_holder
    ON review_revision_holders (kind, holder_id);

CREATE TRIGGER IF NOT EXISTS review_revisions_never_change
    BEFORE UPDATE ON review_revisions
BEGIN
    SELECT RAISE(ABORT, 'a review revision never changes');
END;

CREATE TRIGGER IF NOT EXISTS review_chunks_never_change
    BEFORE UPDATE ON review_chunks
BEGIN
    SELECT RAISE(ABORT, 'a review revision never changes');
END;
"#;

const SCHEMA_V5: &str = r#"
CREATE TABLE IF NOT EXISTS review_marks (
    review_id TEXT NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    fingerprint TEXT NOT NULL,
    PRIMARY KEY (review_id, fingerprint)
) WITHOUT ROWID;
"#;

// The trigger also fires for rows a deleted review cascades to.
const SCHEMA_V6: &str = r#"
CREATE UNIQUE INDEX IF NOT EXISTS idx_review_revisions_owner
    ON review_revisions (id, review_id);

CREATE TABLE IF NOT EXISTS review_discussions (
    id TEXT PRIMARY KEY CHECK (id LIKE 'review-discussion-%'),
    review_id TEXT NOT NULL,
    revision_id TEXT NOT NULL,
    path TEXT NOT NULL,
    side TEXT NOT NULL CHECK (side IN ('LEFT', 'RIGHT')),
    start_line INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    code TEXT NOT NULL,
    chunk TEXT NOT NULL,
    reason TEXT,
    finding TEXT,
    question TEXT NOT NULL,
    agent_json TEXT,
    provider_resume_id TEXT,
    created_at TEXT NOT NULL,
    FOREIGN KEY (review_id) REFERENCES reviews (id) ON DELETE CASCADE,
    FOREIGN KEY (revision_id, review_id) REFERENCES review_revisions (id, review_id)
);

CREATE INDEX IF NOT EXISTS idx_review_discussions_review
    ON review_discussions (review_id, created_at);

CREATE TRIGGER IF NOT EXISTS review_discussions_take_their_conversation
    AFTER DELETE ON review_discussions
BEGIN
    DELETE FROM conversations WHERE id = OLD.id;
    DELETE FROM review_revision_holders WHERE kind = 'discussion' AND holder_id = OLD.id;
END;
"#;

const SCHEMA_V7: &str = r#"
CREATE TABLE IF NOT EXISTS review_stories (
    review_id TEXT PRIMARY KEY REFERENCES reviews(id) ON DELETE CASCADE,
    id TEXT NOT NULL UNIQUE,
    revision_id TEXT NOT NULL REFERENCES review_revisions(id) ON DELETE CASCADE,
    model TEXT,
    story_json TEXT NOT NULL,
    written_at TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS review_story_writes (
    review_id TEXT PRIMARY KEY REFERENCES reviews(id) ON DELETE CASCADE,
    id TEXT NOT NULL UNIQUE,
    mode TEXT NOT NULL CHECK (mode IN ('fit', 'rewrite')),
    started_at TEXT NOT NULL,
    error TEXT
) WITHOUT ROWID;
"#;

// `number` keeps the order they were first reported in.
const SCHEMA_V8: &str = r#"
CREATE TABLE IF NOT EXISTS review_findings (
    number INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    review_id TEXT NOT NULL,
    source TEXT NOT NULL,
    key TEXT NOT NULL,
    revision_id TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('open', 'fixed', 'dismissed', 'withdrawn')),
    finding_json TEXT NOT NULL,
    UNIQUE (review_id, source, key),
    FOREIGN KEY (review_id) REFERENCES reviews (id) ON DELETE CASCADE,
    FOREIGN KEY (revision_id, review_id) REFERENCES review_revisions (id, review_id)
);
"#;

// `number` keeps the order they were asked in. The revisions are held for the
// discussion, which takes its edits along. An edit without `after_revision_id`
// changed nothing yet.
const SCHEMA_V9: &str = r#"
ALTER TABLE review_discussions ADD COLUMN finding_id TEXT;

CREATE TABLE IF NOT EXISTS review_edits (
    number INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    discussion_id TEXT NOT NULL REFERENCES review_discussions (id) ON DELETE CASCADE,
    request TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('waiting', 'running', 'done', 'failed', 'stopped')),
    error TEXT,
    before_revision_id TEXT REFERENCES review_revisions (id),
    after_revision_id TEXT REFERENCES review_revisions (id),
    files_json TEXT NOT NULL DEFAULT '[]',
    undo_before_revision_id TEXT REFERENCES review_revisions (id),
    undo_after_revision_id TEXT REFERENCES review_revisions (id),
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_review_edits_discussion
    ON review_edits (discussion_id, number);
"#;

// The last merge of a review's branch. `head` is the commit it was merged at,
// compared with `merge_base`; without one its commits cannot be found, and
// `head` is the revision that shows nothing for it. `merged_at` is in seconds
// since the epoch.
const SCHEMA_V10: &str = r#"
CREATE TABLE IF NOT EXISTS review_merges (
    review_id TEXT PRIMARY KEY REFERENCES reviews(id) ON DELETE CASCADE,
    head TEXT NOT NULL,
    merge_base TEXT,
    merge_commit TEXT,
    merged_at INTEGER
) WITHOUT ROWID;
"#;

// The chats of each account document (see `chat_visibility`). The triggers cover
// every writer, including one that does not know the view.
const SCHEMA_V11: &str = r#"
CREATE TABLE IF NOT EXISTS catalog_chat_views (
    scope TEXT PRIMARY KEY,
    view_version INTEGER NOT NULL,
    stale INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS catalog_chats (
    scope TEXT NOT NULL,
    project_id TEXT NOT NULL,
    chat_id TEXT NOT NULL,
    state INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    discussion_parent TEXT,
    exclusion INTEGER,
    record_json TEXT NOT NULL,
    sidecar_json TEXT,
    UNIQUE (scope, project_id, chat_id)
);

CREATE INDEX IF NOT EXISTS idx_catalog_chats_visibility
    ON catalog_chats (scope, project_id, chat_id, state, revision, discussion_parent);

CREATE INDEX IF NOT EXISTS idx_catalog_chats_id
    ON catalog_chats (scope, chat_id);

CREATE INDEX IF NOT EXISTS idx_catalog_chats_exclusion
    ON catalog_chats (scope, project_id, exclusion, chat_id) WHERE exclusion IS NOT NULL;

CREATE TABLE IF NOT EXISTS catalog_deliverable_projects (
    scope TEXT NOT NULL,
    project_id TEXT NOT NULL,
    PRIMARY KEY (scope, project_id)
) WITHOUT ROWID;

CREATE TRIGGER IF NOT EXISTS catalog_document_insert_stales_chat_view
    AFTER INSERT ON catalog_sidecars WHEN NEW.kind = 'catalog_document'
BEGIN
    UPDATE catalog_chat_views SET stale = 1 WHERE scope = NEW.sidecar_key;
END;

CREATE TRIGGER IF NOT EXISTS catalog_document_update_stales_chat_view
    AFTER UPDATE ON catalog_sidecars WHEN NEW.kind = 'catalog_document'
BEGIN
    UPDATE catalog_chat_views SET stale = 1 WHERE scope = NEW.sidecar_key;
END;

CREATE TRIGGER IF NOT EXISTS catalog_document_delete_drops_chat_view
    AFTER DELETE ON catalog_sidecars WHEN OLD.kind = 'catalog_document'
BEGIN
    DELETE FROM catalog_chats WHERE scope = OLD.sidecar_key;
    DELETE FROM catalog_deliverable_projects WHERE scope = OLD.sidecar_key;
    DELETE FROM catalog_chat_views WHERE scope = OLD.sidecar_key;
END;
"#;

// The identity of this installation (see `installation`). It never changes once
// written.
const SCHEMA_V12: &str = r#"
CREATE TABLE IF NOT EXISTS installation_identity (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    installation_id TEXT NOT NULL CHECK (length(installation_id) = 36)
);

CREATE TRIGGER IF NOT EXISTS installation_identity_never_changes
    BEFORE UPDATE ON installation_identity
BEGIN
    SELECT RAISE(ABORT, 'an installation never changes its identity');
END;

CREATE TRIGGER IF NOT EXISTS installation_identity_is_never_removed
    BEFORE DELETE ON installation_identity
BEGIN
    SELECT RAISE(ABORT, 'an installation never loses its identity');
END;
"#;

/// What takes a database to each version from the one before, from 1 on.
const MIGRATIONS: [&str; CURRENT_SCHEMA_VERSION as usize] = [
    SCHEMA_V1,
    "ALTER TABLE conversations ADD COLUMN catalog_metadata_json TEXT;",
    SCHEMA_V3,
    SCHEMA_V4,
    SCHEMA_V5,
    SCHEMA_V6,
    SCHEMA_V7,
    SCHEMA_V8,
    SCHEMA_V9,
    SCHEMA_V10,
    SCHEMA_V11,
    SCHEMA_V12,
    vertebrae_project_registry::SCHEMA,
    vertebrae_project_registry::DISCOVERY_SCHEMA,
];

/// Configure SQLite pragmas (WAL mode, foreign keys, busy timeout) and run
/// `PRAGMA user_version` migrations up to [`CURRENT_SCHEMA_VERSION`].
pub fn configure_and_migrate(conn: &mut Connection) -> Result<u32, StoreError> {
    migrate_to(conn, CURRENT_SCHEMA_VERSION, |_| Ok(()))
}

/// [`configure_and_migrate`] as a release whose newest schema is `newest` would
/// do it, calling `committed` after each migration commits.
///
/// Update tests use it to run older releases and to stop between migrations.
#[doc(hidden)]
pub fn migrate_to(
    conn: &mut Connection,
    newest: u32,
    mut committed: impl FnMut(u32) -> Result<(), StoreError>,
) -> Result<u32, StoreError> {
    conn.busy_timeout(BUSY_TIMEOUT)?;
    enable_wal(conn)?;
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA synchronous = NORMAL;",
    )?;

    let mut stored = read_supported_version(conn, newest)?;

    for (version, migration) in (1_u32..).zip(MIGRATIONS) {
        if stored < version && version <= newest {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

            // Another connection may have migrated while this one waited to write.
            stored = read_supported_version(&tx, newest)?;
            if stored >= version {
                continue;
            }

            tx.execute_batch(migration)?;
            tx.pragma_update(None, "user_version", version)?;
            tx.commit()?;
            stored = version;
            committed(version)?;
        }
    }

    Ok(stored)
}

/// The stored schema version, unless only a release newer than `newest` can
/// use it.
fn read_supported_version(conn: &Connection, newest: u32) -> Result<u32, StoreError> {
    let found = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
    if found > newest {
        return Err(StoreError::UnsupportedSchemaVersion {
            found,
            max_supported: newest,
        });
    }
    Ok(found)
}

/// Switch to WAL, waiting for others that open a new database at the same time.
/// SQLite reports those as busy at once, whatever the busy timeout.
fn enable_wal(conn: &Connection) -> Result<(), StoreError> {
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        match conn.execute_batch("PRAGMA journal_mode = WAL;") {
            Err(error)
                if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(WAL_RETRY_INTERVAL);
            }
            result => return Ok(result?),
        }
    }
}
