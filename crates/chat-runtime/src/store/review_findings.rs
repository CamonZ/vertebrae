//! What could be wrong with each reviewed branch, in `local-chat.db`.
//!
//! A row is a finding as `vertebrae_review_engine::review_findings` keeps it;
//! the columns beside it are what the database itself holds it to. Every
//! finding holds the revision it was last reported on, and goes with its
//! review.

use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use vertebrae_review_engine::review_findings::{Finding, FindingReport, ReportedFindings};

use super::reviews::json_column;
use super::{LocalChatStore, StoreError};

fn save(tx: &Transaction<'_>, review_id: &str, finding: &Finding) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO review_findings
            (id, review_id, source, key, revision_id, status, finding_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (id) DO UPDATE SET revision_id = excluded.revision_id,
            status = excluded.status, finding_json = excluded.finding_json",
        params![
            finding.id,
            review_id,
            finding.source,
            finding.reported.key,
            finding.revision_id,
            finding.status.name(),
            serde_json::to_string(finding)?,
        ],
    )?;
    tx.execute(
        "DELETE FROM review_revision_holders WHERE kind = 'finding' AND holder_id = ?1",
        [&finding.id],
    )?;
    tx.execute(
        "INSERT INTO review_revision_holders (revision_id, kind, holder_id)
         VALUES (?1, 'finding', ?2)",
        params![finding.revision_id, finding.id],
    )?;

    Ok(())
}

fn all(conn: &rusqlite::Connection, review_id: &str) -> Result<Vec<Finding>, StoreError> {
    let mut select = conn
        .prepare("SELECT finding_json FROM review_findings WHERE review_id = ?1 ORDER BY number")?;
    let findings = select
        .query_map([review_id], |row| json_column(0, &row.get::<_, String>(0)?))?
        .collect::<Result<_, _>>()?;

    Ok(findings)
}

impl LocalChatStore {
    /// A review's findings, closed ones too, in the order they were first
    /// reported.
    pub fn review_findings(&self, review_id: &str) -> Result<Vec<Finding>, StoreError> {
        self.with_conn(|conn| all(conn, review_id))
    }

    /// Apply a source's report to a review, whole or not at all. Fails when
    /// its revision is not one of the review's.
    pub fn report_review_findings(
        &self,
        review_id: &str,
        report: FindingReport,
    ) -> Result<ReportedFindings, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let known = all(&tx, review_id)?;
            let (changed, outcome) = report.apply(known, || uuid::Uuid::new_v4().to_string());
            for finding in &changed {
                save(&tx, review_id, finding)?;
            }
            tx.commit()?;

            Ok(outcome)
        })
    }

    /// Make `change` to a finding of a review, unless it returns an error.
    /// `None` when there is no such finding.
    pub fn change_review_finding<E>(
        &self,
        review_id: &str,
        finding_id: &str,
        change: impl FnOnce(&mut Finding) -> Result<(), E>,
    ) -> Result<Option<Result<Finding, E>>, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let found: Option<Finding> = tx
                .query_row(
                    "SELECT finding_json FROM review_findings WHERE id = ?1 AND review_id = ?2",
                    [finding_id, review_id],
                    |row| json_column(0, &row.get::<_, String>(0)?),
                )
                .optional()?;
            let Some(mut finding) = found else {
                return Ok(None);
            };
            if let Err(refused) = change(&mut finding) {
                return Ok(Some(Err(refused)));
            }
            save(&tx, review_id, &finding)?;
            tx.commit()?;

            Ok(Some(Ok(finding)))
        })
    }
}
