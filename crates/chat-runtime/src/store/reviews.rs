//! Reviews of branches and the revisions of each, in `local-chat.db`.
//!
//! A project has at most one review per branch, and a review always has a
//! current revision: its newest. Revisions are written once; the schema
//! refuses to update one.

use chrono::{DateTime, SecondsFormat};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use vertebrae_review_engine::review_story::ReviewStoryPr;
use vertebrae_syntax::semantic::LineSpan;
use vertebrae_worktree_changes::capture::{Capture, OmittedFile};
use vertebrae_worktree_changes::chunks::ChangeChunk;
use vertebrae_worktree_changes::merged::Merge;

use super::{LocalChatStore, StoreError};

/// A review of a branch, with its current revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ReviewRecord {
    pub id: String,
    pub project_id: String,
    pub branch: String,
    /// The full name of the ref the branch is compared with.
    pub base: String,
    pub ticket_id: Option<String>,
    pub pr: Option<ReviewStoryPr>,
    pub revision: ReviewRevision,
    /// How many of the current revision's chunks are marked reviewed.
    pub reviewed_count: u32,
    /// How many of its findings are open.
    pub open_finding_count: u32,
    /// Set while the current revision is a merged branch with no commit since.
    pub merged: Option<ReviewMerge>,
    pub created_at: String,
    /// When its current revision was made.
    pub updated_at: String,
}

/// The merge a review's branch ended in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ReviewMerge {
    /// None when nothing tells.
    pub at: Option<String>,
    /// Its commits cannot be found, so the revision does not show what it
    /// changed.
    pub commits_missing: bool,
}

/// What is kept of the last merge of a review's branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredMerge {
    Known(Merge),
    /// It was merged, but its commits cannot be found. `shown` is the head of
    /// the revision that is empty for it.
    Missing {
        shown: String,
        at: Option<i64>,
    },
}

/// What a review's branch held at one moment. Never changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ReviewRevision {
    pub id: String,
    pub review_id: String,
    /// Counts the review's revisions from 1.
    pub number: u32,
    pub capture: Capture,
    pub chunk_count: u32,
    pub created_at: String,
}

/// What to open a review with.
#[derive(Debug, Clone)]
pub struct NewReview {
    pub id: String,
    pub project_id: String,
    pub branch: String,
    pub base: String,
    pub ticket_id: Option<String>,
    pub pr: Option<ReviewStoryPr>,
}

#[derive(Debug, Clone)]
pub struct NewRevision {
    pub id: String,
    pub capture: Capture,
    pub chunks: Vec<ChangeChunk>,
}

/// What refers to a revision, and so keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevisionHolder<'a> {
    Story(&'a str),
    Finding(&'a str),
    Discussion(&'a str),
}

impl<'a> RevisionHolder<'a> {
    fn parts(self) -> (&'static str, &'a str) {
        match self {
            Self::Story(id) => ("story", id),
            Self::Finding(id) => ("finding", id),
            Self::Discussion(id) => ("discussion", id),
        }
    }
}

const SELECT_REVISION: &str = "SELECT v.id, v.review_id, v.number, v.merge_base, v.head,
        v.snapshot, v.omitted_json, v.created_at,
        (SELECT COUNT(*) FROM review_chunks c WHERE c.revision_id = v.id)";

const SELECT_REVIEW: &str = ", r.id, r.project_id, r.branch, r.base, r.ticket_id, r.pr_json,
        r.created_at, r.updated_at,
        (SELECT COUNT(*) FROM review_chunks c
          JOIN review_marks m ON m.review_id = r.id AND m.fingerprint = c.fingerprint
         WHERE c.revision_id = v.id),
        (SELECT COUNT(*) FROM review_findings f WHERE f.review_id = r.id AND f.status = 'open'),
        g.review_id IS NOT NULL, g.merged_at, g.merge_base IS NULL
     FROM reviews r
     JOIN review_revisions v ON v.review_id = r.id
      AND v.number = (SELECT MAX(number) FROM review_revisions WHERE review_id = r.id)
     LEFT JOIN review_merges g ON g.review_id = r.id AND g.head = v.head";

pub(super) fn json_column<T: serde::de::DeserializeOwned>(
    index: usize,
    raw: &str,
) -> rusqlite::Result<T> {
    serde_json::from_str(raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, error.into())
    })
}

fn revision(row: &Row<'_>) -> rusqlite::Result<ReviewRevision> {
    let omitted: String = row.get(6)?;

    Ok(ReviewRevision {
        id: row.get(0)?,
        review_id: row.get(1)?,
        number: row.get(2)?,
        capture: Capture {
            merge_base: row.get(3)?,
            head: row.get(4)?,
            snapshot: row.get(5)?,
            omitted: json_column::<Vec<OmittedFile>>(6, &omitted)?,
        },
        created_at: row.get(7)?,
        chunk_count: row.get(8)?,
    })
}

fn review(row: &Row<'_>) -> rusqlite::Result<ReviewRecord> {
    let pr: Option<String> = row.get(14)?;
    let merged_at: Option<i64> = row.get(20)?;
    let merged = row.get::<_, bool>(19)?.then_some(ReviewMerge {
        at: merged_at
            .and_then(|at| DateTime::from_timestamp(at, 0))
            .map(|at| at.to_rfc3339_opts(SecondsFormat::Micros, true)),
        commits_missing: row.get(21)?,
    });

    Ok(ReviewRecord {
        revision: revision(row)?,
        id: row.get(9)?,
        project_id: row.get(10)?,
        branch: row.get(11)?,
        base: row.get(12)?,
        ticket_id: row.get(13)?,
        pr: pr.map(|pr| json_column(14, &pr)).transpose()?,
        created_at: row.get(15)?,
        updated_at: row.get(16)?,
        reviewed_count: row.get(17)?,
        open_finding_count: row.get(18)?,
        merged,
    })
}

fn review_where(
    conn: &Connection,
    condition: &str,
    values: &[&dyn rusqlite::ToSql],
) -> Result<Option<ReviewRecord>, StoreError> {
    Ok(conn
        .query_row(
            &format!("{SELECT_REVISION}{SELECT_REVIEW} WHERE {condition}"),
            values,
            review,
        )
        .optional()?)
}

fn insert_revision(
    conn: &Connection,
    review_id: &str,
    revision: &NewRevision,
    now: &str,
) -> Result<(), StoreError> {
    let Capture {
        merge_base,
        head,
        snapshot,
        omitted,
    } = &revision.capture;
    conn.execute(
        "INSERT INTO review_revisions
            (id, review_id, number, merge_base, head, snapshot, omitted_json, created_at)
         VALUES (?1, ?2,
            (SELECT COALESCE(MAX(number), 0) + 1 FROM review_revisions WHERE review_id = ?2),
            ?3, ?4, ?5, ?6, ?7)",
        params![
            revision.id,
            review_id,
            merge_base,
            head,
            snapshot,
            serde_json::to_string(omitted)?,
            now
        ],
    )?;

    let mut insert = conn.prepare(
        "INSERT INTO review_chunks
            (revision_id, position, path, fingerprint, scope, start_line, end_line)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for (position, chunk) in revision.chunks.iter().enumerate() {
        insert.execute(params![
            revision.id,
            position as i64,
            chunk.path,
            chunk.fingerprint,
            chunk.scope,
            chunk.lines.map(|lines| lines.start),
            chunk.lines.map(|lines| lines.end),
        ])?;
    }

    Ok(())
}

impl LocalChatStore {
    /// Record a review and its first revision together. Fails, writing
    /// nothing, when the project already has a review of the branch.
    pub fn create_review(
        &self,
        new: &NewReview,
        first: &NewRevision,
        now: &str,
    ) -> Result<ReviewRecord, StoreError> {
        let pr = new.pr.as_ref().map(serde_json::to_string).transpose()?;

        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO reviews
                    (id, project_id, branch, base, ticket_id, pr_json, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![
                    new.id,
                    new.project_id,
                    new.branch,
                    new.base,
                    new.ticket_id,
                    pr,
                    now
                ],
            )?;
            insert_revision(&tx, &new.id, first, now)?;
            let created = review_where(&tx, "r.id = ?1", &[&new.id])?
                .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
            tx.commit()?;

            Ok(created)
        })
    }

    /// Make `next` the review's current revision; `None` when the review is
    /// gone.
    pub fn add_review_revision(
        &self,
        review_id: &str,
        next: &NewRevision,
        now: &str,
    ) -> Result<Option<ReviewRecord>, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let known = tx.execute(
                "UPDATE reviews SET updated_at = ?2 WHERE id = ?1",
                params![review_id, now],
            )?;
            if known == 0 {
                return Ok(None);
            }
            insert_revision(&tx, review_id, next, now)?;
            let updated = review_where(&tx, "r.id = ?1", &[&review_id])?;
            tx.commit()?;

            Ok(updated)
        })
    }

    /// Keep `merge` as the review's last one, or forget the one there was.
    /// Fails when the review is gone.
    pub fn set_review_merge(
        &self,
        review_id: &str,
        merge: Option<&StoredMerge>,
    ) -> Result<(), StoreError> {
        let (head, merge_base, commit, at) = match merge {
            None => {
                return self.with_conn(|conn| {
                    conn.execute(
                        "DELETE FROM review_merges WHERE review_id = ?1",
                        [review_id],
                    )?;
                    Ok(())
                });
            }
            Some(StoredMerge::Known(merge)) => (
                &merge.head,
                Some(&merge.merge_base),
                merge.commit.as_ref(),
                merge.at,
            ),
            Some(StoredMerge::Missing { shown, at }) => (shown, None, None, *at),
        };

        self.with_conn(|conn| {
            conn.execute(
                "INSERT OR REPLACE INTO review_merges
                    (review_id, head, merge_base, merge_commit, merged_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![review_id, head, merge_base, commit, at],
            )?;

            Ok(())
        })
    }

    pub fn review_merge(&self, review_id: &str) -> Result<Option<StoredMerge>, StoreError> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT head, merge_base, merge_commit, merged_at
                     FROM review_merges WHERE review_id = ?1",
                    [review_id],
                    |row| {
                        let (head, at) = (row.get(0)?, row.get(3)?);
                        Ok(match row.get(1)? {
                            Some(merge_base) => StoredMerge::Known(Merge {
                                head,
                                merge_base,
                                commit: row.get(2)?,
                                at,
                            }),
                            None => StoredMerge::Missing { shown: head, at },
                        })
                    },
                )
                .optional()?)
        })
    }

    pub fn review(&self, review_id: &str) -> Result<Option<ReviewRecord>, StoreError> {
        self.with_conn(|conn| review_where(conn, "r.id = ?1", &[&review_id]))
    }

    pub fn review_of_branch(
        &self,
        project_id: &str,
        branch: &str,
    ) -> Result<Option<ReviewRecord>, StoreError> {
        self.with_conn(|conn| {
            review_where(
                conn,
                "r.project_id = ?1 AND r.branch = ?2",
                &[&project_id, &branch],
            )
        })
    }

    /// Every review, or one project's, most recently updated first.
    pub fn reviews(&self, project_id: Option<&str>) -> Result<Vec<ReviewRecord>, StoreError> {
        self.with_conn(|conn| {
            let mut select = conn.prepare(&format!(
                "{SELECT_REVISION}{SELECT_REVIEW}
                 WHERE ?1 IS NULL OR r.project_id = ?1
                 ORDER BY r.updated_at DESC, r.id"
            ))?;
            let reviews = select
                .query_map([project_id], review)?
                .collect::<Result<_, _>>()?;

            Ok(reviews)
        })
    }

    pub fn review_revision(&self, revision_id: &str) -> Result<Option<ReviewRevision>, StoreError> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    &format!("{SELECT_REVISION} FROM review_revisions v WHERE v.id = ?1"),
                    [revision_id],
                    revision,
                )
                .optional()?)
        })
    }

    /// Every revision still kept of a review, oldest first.
    pub fn review_revisions(&self, review_id: &str) -> Result<Vec<ReviewRevision>, StoreError> {
        self.with_conn(|conn| {
            let mut select = conn.prepare(&format!(
                "{SELECT_REVISION} FROM review_revisions v
                 WHERE v.review_id = ?1 ORDER BY v.number"
            ))?;
            let revisions = select
                .query_map([review_id], revision)?
                .collect::<Result<_, _>>()?;

            Ok(revisions)
        })
    }

    /// A revision's chunks in walk order; empty for an unknown revision.
    pub fn review_chunks(&self, revision_id: &str) -> Result<Vec<ChangeChunk>, StoreError> {
        self.with_conn(|conn| {
            let mut select = conn.prepare(
                "SELECT path, fingerprint, scope, start_line, end_line
                 FROM review_chunks WHERE revision_id = ?1 ORDER BY position",
            )?;
            let chunks = select
                .query_map([revision_id], |row| {
                    let start: Option<u32> = row.get(3)?;
                    let end: Option<u32> = row.get(4)?;

                    Ok(ChangeChunk {
                        path: row.get(0)?,
                        fingerprint: row.get(1)?,
                        scope: row.get(2)?,
                        lines: start.zip(end).map(|(start, end)| LineSpan { start, end }),
                    })
                })?
                .collect::<Result<_, _>>()?;

            Ok(chunks)
        })
    }

    /// Mark the review's chunks with this fingerprint reviewed, or unmark
    /// them; whether that changed anything. A mark outlives the chunk, so
    /// code that goes and comes back unchanged is still reviewed. Fails when
    /// the review is gone.
    pub fn set_review_mark(
        &self,
        review_id: &str,
        fingerprint: &str,
        reviewed: bool,
    ) -> Result<bool, StoreError> {
        let change = match reviewed {
            true => {
                "INSERT INTO review_marks (review_id, fingerprint) VALUES (?1, ?2)
                 ON CONFLICT DO NOTHING"
            }
            false => "DELETE FROM review_marks WHERE review_id = ?1 AND fingerprint = ?2",
        };
        self.with_conn(|conn| Ok(conn.execute(change, params![review_id, fingerprint])? > 0))
    }

    /// The fingerprint of every mark of a review, also those no current chunk
    /// has.
    pub fn review_marks(&self, review_id: &str) -> Result<Vec<String>, StoreError> {
        self.with_conn(|conn| {
            let mut select = conn.prepare(
                "SELECT fingerprint FROM review_marks WHERE review_id = ?1 ORDER BY fingerprint",
            )?;
            let marks = select
                .query_map([review_id], |row| row.get(0))?
                .collect::<Result<_, _>>()?;

            Ok(marks)
        })
    }

    /// Keep a revision for as long as `holder` refers to it. Fails when the
    /// revision is gone.
    pub fn hold_review_revision(
        &self,
        revision_id: &str,
        holder: RevisionHolder<'_>,
    ) -> Result<(), StoreError> {
        let (kind, id) = holder.parts();
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO review_revision_holders (revision_id, kind, holder_id)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT DO NOTHING",
                params![revision_id, kind, id],
            )?;

            Ok(())
        })
    }

    /// `holder` no longer refers to any revision.
    pub fn release_review_revisions(&self, holder: RevisionHolder<'_>) -> Result<(), StoreError> {
        let (kind, id) = holder.parts();
        self.with_conn(|conn| {
            conn.execute(
                "DELETE FROM review_revision_holders WHERE kind = ?1 AND holder_id = ?2",
                params![kind, id],
            )?;

            Ok(())
        })
    }

    /// Drop the review's revisions that nothing holds and that a newer one
    /// replaced at or before `replaced_by`. The current one always stays.
    pub fn prune_review_revisions(
        &self,
        review_id: &str,
        replaced_by: &str,
    ) -> Result<(), StoreError> {
        self.with_conn(|conn| {
            conn.execute(
                "DELETE FROM review_revisions
                 WHERE review_id = ?1
                   AND EXISTS (SELECT 1 FROM review_revisions newer
                        WHERE newer.review_id = ?1
                          AND newer.number > review_revisions.number
                          AND newer.created_at <= ?2)
                   AND NOT EXISTS (SELECT 1 FROM review_revision_holders held
                        WHERE held.revision_id = review_revisions.id)",
                params![review_id, replaced_by],
            )?;

            Ok(())
        })
    }

    /// Delete a review and everything it owns; whether there was one.
    pub fn delete_review(&self, review_id: &str) -> Result<bool, StoreError> {
        self.with_conn(|conn| {
            let deleted = conn.execute("DELETE FROM reviews WHERE id = ?1", [review_id])?;

            Ok(deleted > 0)
        })
    }
}
