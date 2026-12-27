//! Findings of a review: taking in a source's report, closing one, and where
//! each is now. The rules are `vertebrae_review_engine::review_findings`'s.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;
use vertebrae_chat_runtime::store::{LocalChatStore, ReviewRecord};
use vertebrae_review_engine::review_anchors::{AnchorError, file_at};
use vertebrae_review_engine::review_findings::{
    AnchoredFinding, Finding, FindingInput, FindingPlacement, FindingReport, ReportedFindings,
    read_findings,
};
use vertebrae_worktree_changes::chunks::ChangeChunk;

use super::error::blocking;
use super::{BranchReviewChange, ReviewError, ReviewService, known, timestamp, to_the_end};

/// Who dismisses here: findings stay on this machine, which has one user.
const PERSON: &str = "you";

/// What a source found wrong in one revision.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ReviewReport {
    /// Whose findings these are. A report never touches another source's.
    pub source: String,
    /// The run that made it, if there was one.
    #[serde(default)]
    #[specta(optional)]
    pub run: Option<String>,
    /// The revision that was read. The branch may have moved since.
    pub revision: String,
    /// Nothing is left out: the source's open findings that are not here are
    /// withdrawn.
    #[serde(default)]
    pub complete: bool,
    /// Read one by one, so that an error can name the bad one.
    #[specta(type = Vec<FindingInput>)]
    pub findings: Vec<Value>,
}

/// A finding and where it is on the review's current revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PlacedFinding {
    pub finding: Finding,
    pub placement: FindingPlacement,
}

/// One revision's files, each read once.
struct Files<'a> {
    main: &'a Path,
    commit: &'a str,
    read: HashMap<String, Option<String>>,
}

impl<'a> Files<'a> {
    fn at(main: &'a Path, commit: &'a str) -> Self {
        Self {
            main,
            commit,
            read: HashMap::new(),
        }
    }

    /// The text of the file; `None` when there is none, or it is not text.
    fn text(&mut self, path: &str) -> Result<Option<&str>, ReviewError> {
        if !self.read.contains_key(path) {
            let text = match file_at(self.main, self.commit, path) {
                Err(AnchorError::Unreadable) => None,
                read => read?,
            };
            self.read.insert(path.to_owned(), text);
        }

        Ok(self.read.get(path).and_then(Option::as_deref))
    }
}

/// The review's findings, closed ones too: the worst first, then in the
/// order they were first reported.
pub(super) fn placed(
    store: &LocalChatStore,
    main: Option<&Path>,
    review: &ReviewRecord,
    chunks: &[ChangeChunk],
) -> Result<Vec<PlacedFinding>, ReviewError> {
    let mut findings = store.review_findings(&review.id)?;
    findings.sort_by_key(|finding| finding.reported.severity);
    let mut files = main.map(|main| Files::at(main, review.revision.capture.tip()));

    Ok(findings
        .into_iter()
        .map(|finding| {
            let path = finding.anchor.as_ref().map(|anchor| &anchor.path);
            let text = files.as_mut().zip(path).and_then(|(files, path)| {
                files.text(path).unwrap_or_else(|error| {
                    tracing::warn!(%error, path, "finding's file not read");
                    None
                })
            });
            let placement = finding.placed(chunks, text);

            PlacedFinding { finding, placement }
        })
        .collect())
}

/// Each finding with the code it is on in the revision that was read.
fn anchored(
    findings: Vec<FindingInput>,
    chunks: &[ChangeChunk],
    mut files: Files<'_>,
) -> Result<Vec<AnchoredFinding>, ReviewError> {
    findings
        .into_iter()
        .map(|finding| {
            let text = match &finding.path {
                Some(path) => files.text(path)?,
                None => None,
            };
            finding.anchored(chunks, text).map_err(ReviewError::Invalid)
        })
        .collect()
}

impl ReviewService {
    /// Take in what a source found, whole or not at all.
    pub async fn report_findings(
        self: &Arc<Self>,
        review_id: String,
        report: ReviewReport,
    ) -> Result<ReportedFindings, ReviewError> {
        if report.source.trim().is_empty() {
            return Err(ReviewError::Invalid("A report names its source".into()));
        }
        let findings = read_findings(report.findings).map_err(ReviewError::Invalid)?;
        let service = Arc::clone(self);

        to_the_end(async move {
            let store = service.store.clone();
            let id = review_id.clone();
            let review = blocking(move || known(&store, &id)).await?;
            let main = service.main_checkout(&review.project_id).await?;
            let store = service.store.clone();
            let outcome = blocking(move || {
                let revision = store
                    .review_revision(&report.revision)?
                    .filter(|revision| revision.review_id == review_id)
                    .ok_or_else(|| {
                        ReviewError::NotFound(format!("No revision {}", report.revision))
                    })?;
                let chunks = store.review_chunks(&revision.id)?;
                let files = Files::at(&main, revision.capture.tip());
                let report = FindingReport {
                    source: report.source,
                    run: report.run,
                    reported_at: timestamp(Utc::now()),
                    complete: report.complete,
                    findings: anchored(findings, &chunks, files)?,
                    revision_id: revision.id,
                };

                Ok::<_, ReviewError>(store.report_review_findings(&review_id, report)?)
            })
            .await?;
            if outcome != ReportedFindings::default() {
                service.changed(&review, BranchReviewChange::Updated);
            }

            Ok(outcome)
        })
        .await
    }

    /// A source says one of its findings is fixed. One already closed stays
    /// as it is.
    pub async fn resolve_finding(
        &self,
        review_id: String,
        source: String,
        key: String,
        note: Option<String>,
    ) -> Result<(), ReviewError> {
        let (store, id) = (self.store.clone(), review_id.clone());
        let (source, finding_id) = blocking(move || {
            let findings = store.review_findings(&known(&store, &id)?.id)?;
            findings
                .into_iter()
                .find(|finding| finding.source == source && finding.reported.key == key)
                .map(|finding| (source, finding.id))
                .ok_or_else(|| ReviewError::NotFound(format!("No finding \"{key}\"")))
        })
        .await?;

        self.change_finding(review_id, finding_id, move |finding| {
            finding.fix(&source, note);
            Ok(())
        })
        .await
    }

    /// The user says a finding does not apply, and why.
    pub async fn dismiss_finding(
        &self,
        review_id: String,
        finding_id: String,
        reason: String,
    ) -> Result<(), ReviewError> {
        let reason = reason.trim().to_owned();
        if reason.is_empty() {
            return Err(ReviewError::Invalid(
                "Say why the finding does not apply".into(),
            ));
        }

        self.change_finding(review_id, finding_id, move |finding| {
            if finding.dismiss(PERSON, &reason) {
                return Ok(());
            }
            Err(ReviewError::Invalid("This finding is closed by now".into()))
        })
        .await
    }

    /// The user opens a closed finding again.
    pub async fn reopen_finding(
        &self,
        review_id: String,
        finding_id: String,
    ) -> Result<(), ReviewError> {
        self.change_finding(review_id, finding_id, |finding| {
            finding.reopen();
            Ok(())
        })
        .await
    }

    async fn change_finding(
        &self,
        review_id: String,
        finding_id: String,
        change: impl FnOnce(&mut Finding) -> Result<(), ReviewError> + Send + 'static,
    ) -> Result<(), ReviewError> {
        let store = self.store.clone();
        let review = blocking(move || {
            let review = known(&store, &review_id)?;
            store
                .change_review_finding(&review_id, &finding_id, change)?
                .ok_or_else(|| ReviewError::NotFound(format!("No finding {finding_id}")))??;
            Ok::<_, ReviewError>(review)
        })
        .await?;
        self.changed(&review, BranchReviewChange::Updated);

        Ok(())
    }
}
