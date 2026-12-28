//! `vtb::reviews`: the review of a branch, for scripts. Every rule is
//! [`ReviewService`]'s, the one the GUI calls too; this module only reads
//! options, keeps to the execution's project and shapes what comes back.

use std::sync::Arc;

use rhai::{Array, Dynamic, Map, Module};
use serde::Serialize;
use vertebrae_chat_runtime::store::StoryMode;
use vertebrae_review_engine::review_findings::{FindingInput, FindingPlacement, FindingStatus};
use vertebrae_review_engine::review_story::told::Staleness;

use super::{bool_argument, map_argument, set_host_fn, string_argument};
use crate::reviews::{
    BranchReview, NewStory, OpenReviewRequest, PlacedFinding, ReviewError, ReviewReport,
    ReviewService, StoryStatus,
};
use crate::script_worker::{HostContext, HostError, HostErrorKind, rhai_to_json};

pub(super) const NAMESPACE: &str = "vtb::reviews";
const STATUSES: [&str; 4] = ["open", "fixed", "dismissed", "withdrawn"];

type Function = fn(&HostContext, &Arc<ReviewService>, Options) -> Result<Dynamic, HostError>;

pub(super) fn module(host: &HostContext, reviews: Option<&Arc<ReviewService>>) -> Module {
    let functions: [(&str, Function); 5] = [
        ("open", open),
        ("report", report),
        ("findings", findings),
        ("resolve", resolve),
        ("update_story", update_story),
    ];
    let mut module = Module::new();

    for (name, function) in functions {
        let reviews = reviews.cloned();
        set_host_fn(&mut module, host, NAMESPACE, name, move |host, options| {
            let options = Options(map_argument(options, "Review options")?);
            let reviews = reviews.as_ref().ok_or_else(|| {
                HostError::new(
                    HostErrorKind::Unavailable,
                    "This daemon keeps no reviews: its database could not be opened",
                )
            })?;
            function(host, reviews, options)
        });
    }

    module
}

impl From<ReviewError> for HostError {
    fn from(error: ReviewError) -> Self {
        let kind = match &error {
            ReviewError::Invalid(_) => HostErrorKind::Invalid,
            ReviewError::NotFound(_) => HostErrorKind::NotFound,
            ReviewError::Unavailable(_)
            | ReviewError::Fetch { .. }
            | ReviewError::FetchRemote { .. }
            | ReviewError::Checkout { .. } => HostErrorKind::Unavailable,
        };

        Self::new(kind, error.to_string())
    }
}

/// Wait for the service. Cancelling stops the wait; a change the service
/// has begun still runs to its end.
fn wait<T>(
    host: &HostContext,
    work: impl Future<Output = Result<T, ReviewError>>,
) -> Result<T, HostError> {
    host.race(|_, _| async { work.await.map_err(HostError::from) })
}

/// The options a function was given and has not read yet.
struct Options(Map);

impl Options {
    fn text(&mut self, name: &str) -> Result<Option<String>, HostError> {
        self.0
            .remove(name)
            .map(|value| string_argument(value, name))
            .transpose()
    }

    fn required_text(&mut self, name: &str) -> Result<String, HostError> {
        self.text(name)?.ok_or_else(|| missing(name))
    }

    /// False when it is left out.
    fn flag(&mut self, name: &str) -> Result<bool, HostError> {
        self.0
            .remove(name)
            .map_or(Ok(false), |value| bool_argument(value, name))
    }

    /// Fails on an option no one read, such as a misspelt one.
    fn done(self) -> Result<(), HostError> {
        match self.0.keys().next() {
            Some(name) => Err(HostError::invalid(format!(
                "Unknown review option {:?}",
                name.as_str()
            ))),
            None => Ok(()),
        }
    }
}

fn missing(name: &str) -> HostError {
    HostError::invalid(format!("{name} is required"))
}

fn returned(value: impl Serialize) -> Result<Dynamic, HostError> {
    rhai::serde::to_dynamic(value)
        .map_err(|error| HostError::invalid(format!("Could not return the result: {error}")))
}

#[derive(Serialize)]
struct ReviewValue {
    id: String,
    branch: String,
    worktree: Option<String>,
    base: String,
    revision: String,
    story: StoryValue,
}

#[derive(Serialize)]
struct StoryValue {
    status: &'static str,
    stale: Staleness,
}

impl From<BranchReview> for ReviewValue {
    fn from(opened: BranchReview) -> Self {
        let BranchReview {
            review,
            worktree,
            story,
        } = opened;

        Self {
            id: review.id,
            branch: review.branch,
            worktree: worktree.map(|worktree| worktree.path),
            base: review.base,
            revision: review.revision.id,
            story: StoryValue {
                status: match story.status {
                    StoryStatus::None => "none",
                    StoryStatus::Writing { .. } => "writing",
                    StoryStatus::Ready => "ready",
                    StoryStatus::Failed { .. } => "failed",
                },
                stale: story.stale.unwrap_or(Staleness {
                    new: 0,
                    changed: 0,
                    gone: 0,
                }),
            },
        }
    }
}

fn open(
    host: &HostContext,
    reviews: &Arc<ReviewService>,
    mut options: Options,
) -> Result<Dynamic, HostError> {
    let worktree = options.text("worktree")?;
    let branch = options.text("branch")?;
    let base = options.text("base")?;
    let story = options.flag("story")?;
    options.done()?;
    if worktree.is_some() && branch.is_some() {
        return Err(HostError::invalid("Name a worktree or a branch, not both"));
    }

    let opened = wait(host, async {
        let project = host.project_id();
        let branch = match branch {
            Some(branch) => branch,
            None => {
                let directory = host.working_dir().join(worktree.unwrap_or_default());
                reviews.branch_at(project, directory).await?
            }
        };
        let request = OpenReviewRequest {
            branch,
            base,
            story: story.then(NewStory::default),
            ..OpenReviewRequest::default()
        };

        reviews.open(project.to_owned(), request).await
    })?;

    returned(ReviewValue::from(opened))
}

fn report(
    host: &HostContext,
    reviews: &Arc<ReviewService>,
    mut options: Options,
) -> Result<Dynamic, HostError> {
    let review = options.required_text("review")?;
    let report = ReviewReport {
        source: options.required_text("source")?,
        run: Some(host.execution_id().to_string()),
        revision: options.required_text("revision")?,
        complete: options.flag("complete")?,
        findings: reported(
            options
                .0
                .remove("findings")
                .ok_or_else(|| missing("findings"))?,
        )?,
    };
    options.done()?;

    let outcome = wait(host, async {
        reviews.check_project(host.project_id(), &review).await?;
        reviews.report_findings(review, report).await
    })?;

    returned(outcome)
}

/// The findings as JSON; the service reads what is in them.
fn reported(findings: Dynamic) -> Result<Vec<serde_json::Value>, HostError> {
    let type_name = findings.type_name();
    let findings = findings
        .try_cast::<Array>()
        .ok_or_else(|| HostError::invalid(format!("findings must be an array, got {type_name}")))?;

    findings
        .iter()
        .enumerate()
        .map(|(index, finding)| {
            rhai_to_json(finding)
                .map_err(|error| HostError::invalid(format!("Finding {}: {error}", index + 1)))
        })
        .collect()
}

#[derive(Serialize)]
struct FindingValue {
    source: String,
    /// The step execution that last reported it.
    run: Option<String>,
    revision: String,
    #[serde(flatten)]
    reported: FindingInput,
    status: &'static str,
    /// Who fixed or dismissed it, and what they said.
    closed_by: Option<String>,
    note: Option<String>,
    placement: &'static str,
    /// Where it is now, while `lines` stays as reported.
    line: Option<u32>,
}

impl From<PlacedFinding> for FindingValue {
    fn from(PlacedFinding { finding, placement }: PlacedFinding) -> Self {
        let status = finding.status.name();
        let (closed_by, note) = match finding.status {
            FindingStatus::Open | FindingStatus::Withdrawn => (None, None),
            FindingStatus::Fixed { by, note } => (Some(by), note),
            FindingStatus::Dismissed { by, reason } => (Some(by), Some(reason)),
        };
        let (placement, line) = match placement {
            FindingPlacement::WholeChange => ("whole_change", None),
            FindingPlacement::InPlace { line } => ("in_place", Some(line)),
            FindingPlacement::Changed { line } => ("changed", Some(line)),
            FindingPlacement::Gone => ("gone", None),
        };

        Self {
            source: finding.source,
            run: finding.run,
            revision: finding.revision_id,
            reported: finding.reported,
            status,
            closed_by,
            note,
            placement,
            line,
        }
    }
}

fn findings(
    host: &HostContext,
    reviews: &Arc<ReviewService>,
    mut options: Options,
) -> Result<Dynamic, HostError> {
    let review = options.required_text("review")?;
    let source = options.text("source")?;
    let status = options.text("status")?;
    options.done()?;
    if let Some(status) = &status
        && !STATUSES.contains(&status.as_str())
    {
        return Err(HostError::invalid(format!(
            "status must be one of {}, got {status:?}",
            STATUSES.join(", ")
        )));
    }

    let detail = wait(host, async {
        reviews.check_project(host.project_id(), &review).await?;
        reviews.get(review).await
    })?;
    let findings: Vec<FindingValue> = detail
        .findings
        .into_iter()
        .map(FindingValue::from)
        .filter(|finding| {
            source
                .as_ref()
                .is_none_or(|source| *source == finding.source)
        })
        .filter(|finding| {
            status
                .as_ref()
                .is_none_or(|status| status == finding.status)
        })
        .collect();

    returned(findings)
}

fn resolve(
    host: &HostContext,
    reviews: &Arc<ReviewService>,
    mut options: Options,
) -> Result<Dynamic, HostError> {
    let review = options.required_text("review")?;
    let source = options.required_text("source")?;
    let key = options.required_text("key")?;
    let note = options.text("note")?;
    options.done()?;

    wait(host, async {
        reviews.check_project(host.project_id(), &review).await?;
        reviews.resolve_finding(review, source, key, note).await
    })?;

    Ok(Dynamic::UNIT)
}

fn update_story(
    host: &HostContext,
    reviews: &Arc<ReviewService>,
    mut options: Options,
) -> Result<Dynamic, HostError> {
    let review = options.required_text("review")?;
    let mode = match options.required_text("mode")?.as_str() {
        "fit" => StoryMode::Fit,
        "rewrite" => StoryMode::Rewrite,
        other => {
            return Err(HostError::invalid(format!(
                "mode must be \"fit\" or \"rewrite\", got {other:?}"
            )));
        }
    };
    options.done()?;

    wait(host, async {
        reviews.check_project(host.project_id(), &review).await?;
        reviews.update_story(review, mode, None).await
    })?;

    Ok(Dynamic::UNIT)
}
