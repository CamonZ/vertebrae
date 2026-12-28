//! Discussions a review owns, in `local-chat.db`.
//!
//! The row is the anchor and what is needed to go on with it after a
//! restart. The transcript is the conversation of the same ID. Both go with
//! the review, by a trigger, so neither can outlive it.

use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{Deserialize, Serialize};
use vertebrae_review_engine::review_anchors::ReviewLineRange;
use vertebrae_review_engine::review_threads::ReviewThreadSide;

use super::{LocalChatStore, StoreError};
use crate::LocalChatHarnessKind;

/// Every review discussion's ID starts with this, and no chat's does: a
/// conversation is known to be one even when its row is gone.
const ID_PREFIX: &str = "review-discussion-";

pub fn new_review_discussion_id() -> String {
    format!("{ID_PREFIX}{}", uuid::Uuid::new_v4())
}

/// Whether this conversation is owned by a review, and not by a chat.
pub fn is_review_discussion(conversation_id: &str) -> bool {
    conversation_id.starts_with(ID_PREFIX)
}

/// The lines a discussion was started on. Never changes: where they are now
/// is worked out from the revision they were read in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ReviewDiscussionAnchor {
    /// The revision the lines were read in, which is kept meanwhile.
    pub revision_id: String,
    /// The file on `side`.
    pub path: String,
    pub side: ReviewThreadSide,
    pub range: ReviewLineRange,
    pub code: String,
    /// The fingerprint of the chunk they were read in.
    pub chunk: String,
    /// Why the review's story says these lines changed.
    pub reason: Option<String>,
    /// What a finding on these lines says.
    pub finding: Option<String>,
}

/// What a discussion's agent runs on, as it last started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ReviewDiscussionAgent {
    pub harness: LocalChatHarnessKind,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub reasoning_effort: Option<String>,
    pub speed_tier: Option<String>,
    /// The checkout it reads, under which Claude keeps the conversation.
    pub working_dir: Option<String>,
    /// The provider's own name for the conversation, once it has one.
    pub provider_resume_id: Option<String>,
}

impl ReviewDiscussionAgent {
    /// Whether it can go on with the conversation `last` had.
    fn continues(&self, last: &Self) -> bool {
        (self.harness, &self.provider_id) == (last.harness, &last.provider_id)
            && (self.harness != LocalChatHarnessKind::Claude
                || self.working_dir == last.working_dir)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ReviewDiscussionRecord {
    /// Also its conversation's ID.
    pub id: String,
    pub review_id: String,
    pub anchor: ReviewDiscussionAnchor,
    /// What was first asked, which names the discussion.
    pub question: String,
    /// The finding it was started to fix, which an edit in it closes.
    pub finding_id: Option<String>,
    /// `None` until an agent has started.
    pub agent: Option<ReviewDiscussionAgent>,
    pub created_at: String,
}

/// A discussion to record: whose it is, and what was asked about which lines.
#[derive(Debug, Clone, Copy)]
pub struct NewReviewDiscussion<'a> {
    pub id: &'a str,
    pub review_id: &'a str,
    pub anchor: &'a ReviewDiscussionAnchor,
    pub question: &'a str,
    /// The finding it is to fix.
    pub finding_id: Option<&'a str>,
}

const SELECT: &str = "SELECT id, review_id, revision_id, path, side, start_line, end_line, code,
        chunk, reason, finding, agent_json, provider_resume_id, created_at, question, finding_id
     FROM review_discussions";

fn json_column<T: serde::de::DeserializeOwned>(row: &Row<'_>, index: usize) -> rusqlite::Result<T> {
    serde_json::from_str(&row.get::<_, String>(index)?).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, error.into())
    })
}

fn discussion(row: &Row<'_>) -> rusqlite::Result<ReviewDiscussionRecord> {
    let started = row.get_ref(11)? != rusqlite::types::ValueRef::Null;
    let agent = started
        .then(|| {
            Ok::<_, rusqlite::Error>(ReviewDiscussionAgent {
                provider_resume_id: row.get(12)?,
                ..json_column(row, 11)?
            })
        })
        .transpose()?;

    Ok(ReviewDiscussionRecord {
        id: row.get(0)?,
        review_id: row.get(1)?,
        anchor: ReviewDiscussionAnchor {
            revision_id: row.get(2)?,
            path: row.get(3)?,
            side: match row.get::<_, String>(4)?.as_str() {
                "LEFT" => ReviewThreadSide::Left,
                _ => ReviewThreadSide::Right,
            },
            range: ReviewLineRange {
                start_line: row.get(5)?,
                line: row.get(6)?,
            },
            code: row.get(7)?,
            chunk: row.get(8)?,
            reason: row.get(9)?,
            finding: row.get(10)?,
        },
        question: row.get(14)?,
        finding_id: row.get(15)?,
        agent,
        created_at: row.get(13)?,
    })
}

fn find(conn: &Connection, id: &str) -> Result<Option<ReviewDiscussionRecord>, StoreError> {
    Ok(conn
        .query_row(&format!("{SELECT} WHERE id = ?1"), [id], discussion)
        .optional()?)
}

impl LocalChatStore {
    /// Record a discussion of a review and keep the revision it was read in.
    /// Fails, writing nothing, when that is not one of the review's.
    pub fn create_review_discussion(
        &self,
        NewReviewDiscussion {
            id,
            review_id,
            anchor,
            question,
            finding_id,
        }: NewReviewDiscussion<'_>,
        now: &str,
    ) -> Result<ReviewDiscussionRecord, StoreError> {
        let side = match anchor.side {
            ReviewThreadSide::Left => "LEFT",
            ReviewThreadSide::Right => "RIGHT",
        };

        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO review_discussions
                    (id, review_id, revision_id, path, side, start_line, end_line, code,
                     chunk, reason, finding, question, created_at, finding_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    id,
                    review_id,
                    anchor.revision_id,
                    anchor.path,
                    side,
                    anchor.range.start_line,
                    anchor.range.line,
                    anchor.code,
                    anchor.chunk,
                    anchor.reason,
                    anchor.finding,
                    question,
                    now,
                    finding_id
                ],
            )?;
            tx.execute(
                "INSERT INTO review_revision_holders (revision_id, kind, holder_id)
                 VALUES (?1, 'discussion', ?2)",
                params![anchor.revision_id, id],
            )?;
            let created = find(&tx, id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
            tx.commit()?;

            Ok(created)
        })
    }

    pub fn review_discussion(
        &self,
        id: &str,
    ) -> Result<Option<ReviewDiscussionRecord>, StoreError> {
        self.with_conn(|conn| find(conn, id))
    }

    /// A review's discussions, oldest first.
    pub fn review_discussions(
        &self,
        review_id: &str,
    ) -> Result<Vec<ReviewDiscussionRecord>, StoreError> {
        self.with_conn(|conn| {
            let mut select = conn.prepare(&format!(
                "{SELECT} WHERE review_id = ?1 ORDER BY created_at, id"
            ))?;
            let discussions = select
                .query_map([review_id], discussion)?
                .collect::<Result<_, _>>()?;

            Ok(discussions)
        })
    }

    /// Record what a discussion's agent starts on, with its conversation.
    /// Returns the provider's name for the conversation to go on with, which
    /// another harness, provider or (Claude) checkout cannot; `None` when the discussion is
    /// gone.
    pub(crate) fn start_review_discussion_agent(
        &self,
        id: &str,
        agent: &ReviewDiscussionAgent,
        now: &str,
    ) -> Result<Option<ReviewDiscussionRecord>, StoreError> {
        let harness = match agent.harness {
            LocalChatHarnessKind::Claude => "claude",
            LocalChatHarnessKind::Codex => "codex",
            LocalChatHarnessKind::Acp => "acp",
        };

        self.with_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(before) = find(&tx, id)? else {
                return Ok(None);
            };
            let resume = before
                .agent
                .filter(|last| agent.continues(last))
                .and_then(|last| last.provider_resume_id);
            tx.execute(
                "UPDATE review_discussions SET agent_json = ?2, provider_resume_id = ?3
                 WHERE id = ?1",
                params![id, serde_json::to_string(agent)?, resume],
            )?;
            tx.execute(
                "INSERT INTO conversations (id, harness, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?3)
                 ON CONFLICT(id) DO UPDATE SET harness = excluded.harness,
                    updated_at = excluded.updated_at",
                params![id, harness, now],
            )?;
            let started = find(&tx, id)?;
            tx.commit()?;

            Ok(started)
        })
    }

    /// The provider named the conversation; nothing when the discussion is
    /// gone.
    pub(crate) fn name_review_discussion_conversation(
        &self,
        id: &str,
        provider_resume_id: &str,
    ) -> Result<(), StoreError> {
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE review_discussions SET provider_resume_id = ?2 WHERE id = ?1",
                params![id, provider_resume_id],
            )?;

            Ok(())
        })
    }

    /// Delete a discussion and its conversation; whether there was one.
    pub fn delete_review_discussion(&self, id: &str) -> Result<bool, StoreError> {
        self.with_conn(|conn| {
            let deleted = conn.execute("DELETE FROM review_discussions WHERE id = ?1", [id])?;

            Ok(deleted > 0)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_goes_on_only_where_its_provider_kept_the_conversation() {
        let on = |harness, provider: &str, dir: &str| ReviewDiscussionAgent {
            harness,
            provider_id: Some(provider.into()),
            model_id: None,
            reasoning_effort: None,
            speed_tier: None,
            working_dir: Some(dir.into()),
            provider_resume_id: None,
        };
        use LocalChatHarnessKind::{Claude, Codex};

        assert!(on(Claude, "a", "/w").continues(&on(Claude, "a", "/w")));
        assert!(!on(Claude, "a", "/w").continues(&on(Claude, "a", "/other")));
        assert!(on(Codex, "a", "/w").continues(&on(Codex, "a", "/other")));
        assert!(!on(Codex, "a", "/w").continues(&on(Codex, "b", "/w")));
        assert!(!on(Codex, "a", "/w").continues(&on(Claude, "a", "/w")));
    }
}
