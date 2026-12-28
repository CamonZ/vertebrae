//! The story of each review, and the write of one under way or last failed.
//!
//! A review has at most one story and one write. The story stays until a
//! write finishes, so one that fails or is interrupted loses nothing. Both
//! hold the revision they are of, under their own ID.

use rusqlite::{params, OptionalExtension, Row, Transaction};
use serde::{Deserialize, Serialize};
use vertebrae_review_engine::review_story::told::Story;

use super::{LocalChatStore, StoreError};

/// A review's story as kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryRecord {
    /// The revision it was written for, or last fitted to.
    pub revision_id: String,
    /// What wrote it; `None` for the provider's default model.
    pub model: Option<String>,
    pub story: Story,
    pub written_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum StoryMode {
    /// Bring the story there is up to date.
    Fit,
    /// Read every chunk and write it anew.
    Rewrite,
}

/// A write of a review's story: under way until it has an `error`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryWrite {
    pub id: String,
    pub mode: StoryMode,
    pub error: Option<String>,
}

/// What a write made.
#[derive(Debug, Clone)]
pub struct FinishedStory {
    pub model: Option<String>,
    pub story: Story,
}

impl StoryMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Fit => "fit",
            Self::Rewrite => "rewrite",
        }
    }
}

fn record(row: &Row<'_>) -> rusqlite::Result<StoryRecord> {
    let story: String = row.get(2)?;

    Ok(StoryRecord {
        revision_id: row.get(0)?,
        model: row.get(1)?,
        story: super::reviews::json_column(2, &story)?,
        written_at: row.get(3)?,
    })
}

/// Let go of the revisions a story or a write held.
fn release(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM review_revision_holders WHERE kind = 'story' AND holder_id = ?1",
        [id],
    )?;
    Ok(())
}

impl LocalChatStore {
    pub fn review_story(&self, review_id: &str) -> Result<Option<StoryRecord>, StoreError> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT revision_id, model, story_json, written_at
                     FROM review_stories WHERE review_id = ?1",
                    [review_id],
                    record,
                )
                .optional()?)
        })
    }

    /// The write under way, or the last one if it failed.
    pub fn review_story_write(&self, review_id: &str) -> Result<Option<StoryWrite>, StoreError> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT id, mode, error FROM review_story_writes WHERE review_id = ?1",
                    [review_id],
                    |row| {
                        let mode: String = row.get(1)?;

                        Ok(StoryWrite {
                            id: row.get(0)?,
                            mode: match mode.as_str() {
                                "fit" => StoryMode::Fit,
                                _ => StoryMode::Rewrite,
                            },
                            error: row.get(2)?,
                        })
                    },
                )
                .optional()?)
        })
    }

    /// Begin writing a story of `revision_id`, which is kept meanwhile.
    /// False, changing nothing, while another write is under way. Fails when
    /// the revision is gone.
    pub fn begin_review_story(
        &self,
        write_id: &str,
        revision_id: &str,
        mode: StoryMode,
        now: &str,
    ) -> Result<bool, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let review_id: String = tx.query_row(
                "SELECT review_id FROM review_revisions WHERE id = ?1",
                [revision_id],
                |row| row.get(0),
            )?;
            let begun = tx.execute(
                "INSERT INTO review_story_writes (review_id, id, mode, started_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (review_id) DO UPDATE
                    SET id = ?2, mode = ?3, started_at = ?4, error = NULL
                  WHERE error IS NOT NULL",
                params![review_id, write_id, mode.as_str(), now],
            )?;
            if begun == 0 {
                return Ok(false);
            }
            tx.execute(
                "INSERT INTO review_revision_holders (revision_id, kind, holder_id)
                 VALUES (?1, 'story', ?2)",
                params![revision_id, write_id],
            )?;
            tx.commit()?;

            Ok(true)
        })
    }

    /// The write made this story, which replaces the review's last. False,
    /// keeping the last, when the write is no longer under way.
    pub fn finish_review_story(
        &self,
        write_id: &str,
        finished: &FinishedStory,
        now: &str,
    ) -> Result<bool, StoreError> {
        let story = serde_json::to_string(&finished.story)?;

        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let of: Option<(String, String)> = tx
                .query_row(
                    "SELECT w.review_id, h.revision_id
                     FROM review_story_writes w
                     JOIN review_revision_holders h ON h.kind = 'story' AND h.holder_id = w.id
                     WHERE w.id = ?1 AND w.error IS NULL",
                    [write_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((review_id, revision_id)) = of else {
                return Ok(false);
            };
            let last: Option<String> = tx
                .query_row(
                    "SELECT id FROM review_stories WHERE review_id = ?1",
                    [&review_id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(last) = last {
                release(&tx, &last)?;
            }
            // The story takes over the write's ID, and so its hold.
            tx.execute(
                "INSERT OR REPLACE INTO review_stories
                    (review_id, id, revision_id, model, story_json, written_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![review_id, write_id, revision_id, finished.model, story, now],
            )?;
            tx.execute("DELETE FROM review_story_writes WHERE id = ?1", [write_id])?;
            tx.commit()?;

            Ok(true)
        })
    }

    /// Have the story of revision `from` be `story`, of revision `to`. False,
    /// changing nothing, when the review's story is no longer of `from`.
    pub fn move_review_story(
        &self,
        review_id: &str,
        (from, to): (&str, &str),
        story: &Story,
    ) -> Result<bool, StoreError> {
        let story = serde_json::to_string(story)?;

        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let moved: Option<String> = tx
                .query_row(
                    "UPDATE review_stories SET revision_id = ?3, story_json = ?4
                     WHERE review_id = ?1 AND revision_id = ?2 RETURNING id",
                    params![review_id, from, to, story],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(id) = moved else {
                return Ok(false);
            };
            release(&tx, &id)?;
            tx.execute(
                "INSERT INTO review_revision_holders (revision_id, kind, holder_id)
                 VALUES (?1, 'story', ?2)",
                params![to, id],
            )?;
            tx.commit()?;

            Ok(true)
        })
    }

    /// The write failed, for `error`; false when it was no longer under way.
    pub fn fail_review_story(&self, write_id: &str, error: &str) -> Result<bool, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let failed = tx.execute(
                "UPDATE review_story_writes SET error = ?2 WHERE id = ?1 AND error IS NULL",
                params![write_id, error],
            )?;
            if failed > 0 {
                release(&tx, write_id)?;
            }
            tx.commit()?;

            Ok(failed > 0)
        })
    }

    /// Forget the write under way; false when there is none.
    pub fn cancel_review_story(&self, review_id: &str) -> Result<bool, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let cancelled: Option<String> = tx
                .query_row(
                    "DELETE FROM review_story_writes
                     WHERE review_id = ?1 AND error IS NULL RETURNING id",
                    [review_id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(write_id) = &cancelled {
                release(&tx, write_id)?;
            }
            tx.commit()?;

            Ok(cancelled.is_some())
        })
    }

    /// Every write under way failed, for `error`: whoever ran them is gone.
    pub fn interrupt_review_stories(&self, error: &str) -> Result<(), StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM review_revision_holders WHERE kind = 'story' AND holder_id IN
                    (SELECT id FROM review_story_writes WHERE error IS NULL)",
                [],
            )?;
            tx.execute(
                "UPDATE review_story_writes SET error = ?1 WHERE error IS NULL",
                [error],
            )?;
            tx.commit()?;

            Ok(())
        })
    }
}
