//! Edits asked for in the discussions of reviews, in `local-chat.db`.
//!
//! What an edit changed is what differs between the revision made just before
//! it and the one made just after. Both are kept for as long as its
//! discussion is, and so are those around its undo.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use super::reviews::json_column;
use super::{LocalChatStore, StoreError};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReviewEditStatus {
    /// Something else is changing the branch's files.
    Waiting,
    Running,
    Done,
    Failed {
        error: String,
    },
    Stopped,
}

impl ReviewEditStatus {
    fn parts(&self) -> (&'static str, Option<&str>) {
        match self {
            Self::Waiting => ("waiting", None),
            Self::Running => ("running", None),
            Self::Done => ("done", None),
            Self::Failed { error } => ("failed", Some(error)),
            Self::Stopped => ("stopped", None),
        }
    }

    pub fn is_over(&self) -> bool {
        !matches!(self, Self::Waiting | Self::Running)
    }
}

/// A move from one revision of a review to a later one, whose reason is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionStep {
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewEditRecord {
    pub id: String,
    pub discussion_id: String,
    /// What was asked for.
    pub request: String,
    pub status: ReviewEditStatus,
    /// The revision it began on.
    pub before: Option<String>,
    /// What it changed; `None` when it changed nothing, or is not over.
    pub made: Option<RevisionStep>,
    /// The files it changed.
    pub files: Vec<String>,
    /// What taking it back changed.
    pub undone: Option<RevisionStep>,
    pub created_at: String,
}

const SELECT: &str = "SELECT e.id, e.discussion_id, e.request, e.status, e.error,
        e.before_revision_id, e.after_revision_id, e.files_json,
        e.undo_before_revision_id, e.undo_after_revision_id, e.created_at
     FROM review_edits e JOIN review_discussions d ON d.id = e.discussion_id";

fn edit(row: &Row<'_>) -> rusqlite::Result<ReviewEditRecord> {
    let status: String = row.get(3)?;
    let step = |before: Option<String>, after: Option<String>| {
        before
            .zip(after)
            .map(|(before, after)| RevisionStep { before, after })
    };
    let before: Option<String> = row.get(5)?;

    Ok(ReviewEditRecord {
        id: row.get(0)?,
        discussion_id: row.get(1)?,
        request: row.get(2)?,
        status: match status.as_str() {
            "waiting" => ReviewEditStatus::Waiting,
            "running" => ReviewEditStatus::Running,
            "done" => ReviewEditStatus::Done,
            "stopped" => ReviewEditStatus::Stopped,
            _ => ReviewEditStatus::Failed {
                error: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
            },
        },
        made: step(before.clone(), row.get(6)?),
        before,
        files: json_column(7, &row.get::<_, String>(7)?)?,
        undone: step(row.get(8)?, row.get(9)?),
        created_at: row.get(10)?,
    })
}

/// Keep a revision for as long as the edit's discussion is there.
fn hold(conn: &Connection, edit_id: &str, revision_id: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO review_revision_holders (revision_id, kind, holder_id)
         SELECT ?2, 'discussion', discussion_id FROM review_edits WHERE id = ?1
         ON CONFLICT DO NOTHING",
        params![edit_id, revision_id],
    )?;
    Ok(())
}

impl LocalChatStore {
    /// Record an edit as waiting. Fails when the discussion is gone.
    pub fn create_review_edit(
        &self,
        id: &str,
        discussion_id: &str,
        request: &str,
        now: &str,
    ) -> Result<(), StoreError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO review_edits (id, discussion_id, request, status, created_at)
                 VALUES (?1, ?2, ?3, 'waiting', ?4)",
                params![id, discussion_id, request, now],
            )?;
            Ok(())
        })
    }

    pub fn review_edit(&self, id: &str) -> Result<Option<ReviewEditRecord>, StoreError> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(&format!("{SELECT} WHERE e.id = ?1"), [id], edit)
                .optional()?)
        })
    }

    /// The edits asked for in a review's discussions, oldest first.
    pub fn review_edits(&self, review_id: &str) -> Result<Vec<ReviewEditRecord>, StoreError> {
        self.edits_where("d.review_id = ?1", review_id)
    }

    /// Every edit that is not over, of any review.
    pub fn unfinished_review_edits(&self) -> Result<Vec<ReviewEditRecord>, StoreError> {
        self.edits_where("e.status IN ('waiting', 'running') AND ?1 = ''", "")
    }

    fn edits_where(&self, condition: &str, id: &str) -> Result<Vec<ReviewEditRecord>, StoreError> {
        self.with_conn(|conn| {
            let mut select =
                conn.prepare(&format!("{SELECT} WHERE {condition} ORDER BY e.number"))?;
            let edits = select.query_map([id], edit)?.collect::<Result<_, _>>()?;
            Ok(edits)
        })
    }

    /// Whether an edit of the review's files is under way.
    pub fn review_edit_runs(&self, review_id: &str) -> Result<bool, StoreError> {
        self.with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM review_edits e
                    JOIN review_discussions d ON d.id = e.discussion_id
                    WHERE d.review_id = ?1 AND e.status = 'running')",
                [review_id],
                |row| row.get(0),
            )?)
        })
    }

    /// The edit begins on revision `before`; false when it no longer waits.
    pub fn begin_review_edit(&self, id: &str, before: &str) -> Result<bool, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let begun = tx.execute(
                "UPDATE review_edits SET status = 'running', before_revision_id = ?2
                 WHERE id = ?1 AND status = 'waiting'",
                params![id, before],
            )?;
            if begun > 0 {
                hold(&tx, id, before)?;
            }
            tx.commit()?;
            Ok(begun > 0)
        })
    }

    /// The edit is over, having changed `files`, which revision `after` has;
    /// false when it was already.
    pub fn finish_review_edit(
        &self,
        id: &str,
        status: &ReviewEditStatus,
        changed: Option<(&str, &[String])>,
    ) -> Result<bool, StoreError> {
        let (name, error) = status.parts();
        let (after, files) = changed.unzip();
        let files = serde_json::to_string(files.unwrap_or_default())?;

        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let finished = tx.execute(
                "UPDATE review_edits
                 SET status = ?2, error = ?3, after_revision_id = ?4, files_json = ?5
                 WHERE id = ?1 AND status IN ('waiting', 'running')",
                params![id, name, error, after, files],
            )?;
            if let Some(after) = after.filter(|_| finished > 0) {
                hold(&tx, id, after)?;
            }
            tx.commit()?;
            Ok(finished > 0)
        })
    }

    /// The edit was taken back, which made `step` of the branch.
    pub fn undo_review_edit(&self, id: &str, step: &RevisionStep) -> Result<(), StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE review_edits
                 SET undo_before_revision_id = ?2, undo_after_revision_id = ?3 WHERE id = ?1",
                params![id, step.before, step.after],
            )?;
            hold(&tx, id, &step.before)?;
            hold(&tx, id, &step.after)?;
            tx.commit()?;
            Ok(())
        })
    }
}
