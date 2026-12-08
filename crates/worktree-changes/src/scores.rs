//! The one code-score artifact a ticket keeps, and the scoring run that
//! fills it.
//!
//! The artifact is attached to the ticket under the logical name
//! `code-scores`; what it scored (a PR's published head, a commit, or the
//! working tree), the base and the worktree are data in it, not part of its
//! address. Each unit keeps its path, scope, lines, `Job::key` and scores —
//! never hunk text or file contents. A
//! run reuses a stored unit's scores whenever its key recurs, and the whole
//! artifact is void once the pinned model changes.

use crate::comparison::{ComparisonSnapshot, WorktreeChange};
use crate::units::{self, ScoringUnit, UnitScope};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeSet, HashMap},
    fmt,
    future::Future,
    path::PathBuf,
    sync::Arc,
};
use vertebrae_code_scoring::{pinned, Job, Outcome, Scores};
use vertebrae_core::{
    ArtifactLinkMetadata, ArtifactService, GetArtifactByLogicalNameInput, ServiceResult,
};
use vertebrae_syntax::semantic::LineSpan;

/// The logical name of a ticket's score artifact.
pub const LOGICAL_NAME: &str = "code-scores";
const FILENAME: &str = "code-scores.json";
const VERSION: u8 = 4;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct PullRequest {
    pub owner: String,
    pub repo: String,
    pub number: u32,
}

/// The snapshot a run read, as its target side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target", rename_all = "snake_case")]
pub enum ScoredTarget {
    /// `head` with the worktree's uncommitted edits on top.
    WorkingTree { head: String },
    /// The commit `head` as it is.
    Commit { head: String },
    /// `pr`'s published head commit.
    PullRequest { pr: PullRequest, head: String },
}

/// What was scored: recorded in the artifact as data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scored {
    #[serde(flatten)]
    pub target: ScoredTarget,
    pub base: String,
    pub worktree: String,
}

impl Scored {
    /// What a run of `comparison` in `worktree` scores. `pr` is the PR
    /// whose published base and head the comparison shows, if any; a
    /// working-tree comparison is never that PR, whatever its head.
    pub fn new(comparison: &ComparisonSnapshot, pr: Option<PullRequest>, worktree: String) -> Self {
        let head = comparison.target_commit.clone();
        let target = match pr {
            _ if comparison.working_tree => ScoredTarget::WorkingTree { head },
            Some(pr) => ScoredTarget::PullRequest { pr, head },
            None => ScoredTarget::Commit { head },
        };
        Self {
            target,
            base: comparison.selected_base_commit.clone(),
            worktree,
        }
    }

    /// Whether these are `pr`'s published `base`..`head`.
    pub fn is_pull_request(&self, pr: &PullRequest, base: &str, head: &str) -> bool {
        matches!(&self.target, ScoredTarget::PullRequest { pr: scored, head: at }
            if scored == pr && at == head)
            && self.base == base
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnitScore {
    pub path: String,
    #[serde(flatten)]
    pub scope: UnitScope,
    pub lines: LineSpan,
    /// [`Job::key`]: what the scores were read from.
    pub key: String,
    pub scores: Scores,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub version: u8,
    /// The pinned model ([`pinned::version`]) that scored every unit.
    pub model: String,
    #[serde(flatten)]
    pub scored: Scored,
    pub units: Vec<UnitScore>,
}

impl Document {
    /// Only a complete run makes one: see [`RunOutcome`].
    fn new(scored: Scored, units: Vec<UnitScore>) -> Self {
        Self {
            version: VERSION,
            model: pinned::version().to_owned(),
            scored,
            units,
        }
    }

    /// Whether this build's model can reuse it.
    fn current(&self) -> bool {
        self.version == VERSION && self.model == pinned::version()
    }

    /// Classifier hints for the hunk `id` of `path`: the likeliest hunk
    /// importance and purpose, then up to six signals the file, its diff,
    /// or a function overlapping the hunk fire.
    pub fn hints(&self, path: &str, id: &str) -> Option<String> {
        let hunk = self.units.iter().find(|unit| {
            unit.path == path && matches!(&unit.scope, UnitScope::Hunk { id: at } if at == id)
        })?;
        let mut hints = Vec::new();
        for head in ["hunk_importance", "hunk_doing"] {
            if let Some((label, _)) = hunk
                .scores
                .heads
                .get(head)
                .and_then(|predictions| predictions.iter().max_by(|a, b| a.1.total_cmp(b.1)))
            {
                hints.push(format!("{head}={label}"));
            }
        }
        let mut probes = BTreeSet::new();
        for unit in self.units.iter().filter(|unit| {
            unit.path == path
                && match unit.scope {
                    UnitScope::File | UnitScope::Diff => true,
                    UnitScope::Function => unit.lines.overlaps(hunk.lines.start, hunk.lines.end),
                    UnitScope::Hunk { .. } | UnitScope::Block => false,
                }
        }) {
            probes.extend(unit.scores.signals().into_iter().map(|signal| signal.probe));
        }
        hints.extend(probes.into_iter().take(6).map(String::from));
        (!hints.is_empty()).then(|| hints.join(", "))
    }
}

/// A ticket's score artifact through the artifact service.
pub struct Store<'a> {
    pub artifacts: &'a dyn ArtifactService,
    pub ticket: &'a str,
}

impl Store<'_> {
    fn address(&self) -> GetArtifactByLogicalNameInput {
        GetArtifactByLogicalNameInput::new("task", self.ticket, LOGICAL_NAME)
    }

    /// The stored document when this model can reuse it.
    pub async fn load(&self) -> ServiceResult<Option<Document>> {
        let Some(artifact) = self
            .artifacts
            .find_artifact_by_logical_name(self.address())
            .await?
        else {
            return Ok(None);
        };
        Ok(serde_json::from_str::<Document>(&artifact.body)
            .inspect_err(|error| tracing::warn!(%error, ticket = self.ticket, "Malformed code-score artifact"))
            .ok()
            .filter(|document| {
                let current = document.current();
                if !current {
                    tracing::debug!(version = document.version, model = %document.model, "Skipping code scores from another model");
                }
                current
            }))
    }

    pub async fn save(&self, document: &Document) -> ServiceResult<()> {
        let scored = &document.scored;
        let metadata = ArtifactLinkMetadata::new("code_scores", "json", "classifier", "raw")
            .with_extension("model", json!(document.model))
            .with_extension("target", json!(scored.target))
            .with_extension("base", json!(scored.base))
            .with_extension("worktree", json!(scored.worktree));
        let body = serde_json::to_string(document).map_err(|error| {
            vertebrae_core::ServiceError::ValidationFailed {
                message: error.to_string(),
            }
        })?;
        self.artifacts
            .put_artifact_by_logical_name(self.address(), FILENAME.into(), body, metadata)
            .await?;
        Ok(())
    }
}

/// What one run scores: `files` of `comparison` in the worktree at `root`,
/// in the order given, recorded as `scored`. Hunk prompts carry `title`,
/// the ticket's.
pub struct Run {
    pub root: PathBuf,
    pub comparison: ComparisonSnapshot,
    pub files: Vec<WorktreeChange>,
    pub title: String,
    pub scored: Scored,
}

/// How a run ended.
#[derive(Debug)]
pub enum RunOutcome {
    /// Every unit of every file was scored: the document replacing the
    /// ticket's artifact.
    Complete(Document),
    /// Some file could not be cut or some unit not scored: the units that
    /// were, which keep the previous artifact in place.
    Incomplete(Vec<UnitScore>),
}

/// Why a run stopped before it could end.
#[derive(Debug, PartialEq, Eq)]
pub enum RunError<E> {
    /// The model call failed in a way no later unit could avoid.
    Scorer(E),
    /// Cutting units or emitting one failed.
    Stopped(String),
}

impl<E: fmt::Display> fmt::Display for RunError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scorer(error) => error.fmt(f),
            Self::Stopped(reason) => f.write_str(reason),
        }
    }
}

/// Scores `run`'s units, reusing `previous`'s scores for every key it
/// holds and asking `score` once per other key. A unit `score` reports
/// [`Outcome::Unavailable`] leaves the run incomplete; an error from
/// `score` stops it. `emit` sees each scored unit as it comes, file by
/// file in the order given. While the model reads one file, the next
/// file's units are cut.
#[expect(
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub async fn score<F, E>(
    run: Run,
    previous: Option<&Document>,
    score: impl Fn(Job) -> F,
    emit: impl Fn(&UnitScore) -> Result<(), String>,
) -> Result<RunOutcome, RunError<E>>
where
    F: Future<Output = Result<Outcome, E>>,
{
    let Run {
        root,
        comparison,
        files,
        title,
        scored,
    } = run;
    let mut known: HashMap<String, Scores> = previous
        .filter(|document| document.current())
        .into_iter()
        .flat_map(|document| &document.units)
        .map(|unit| (unit.key.clone(), unit.scores.clone()))
        .collect();
    // One cut file may wait while the model reads the previous one.
    let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
    let cut = async move {
        let shared = Arc::new((root, comparison, title));
        let mut complete = true;
        for file in files {
            let shared = shared.clone();
            let path = file.path.clone();
            let cut = tokio::task::spawn_blocking(move || {
                let (root, comparison, title) = &*shared;
                units::units(root, comparison, &file, title)
            })
            .await
            .map_err(|error| RunError::Stopped(error.to_string()))?;
            match cut {
                Ok(units) => sender
                    .send((path, units))
                    .await
                    .map_err(|_| RunError::Stopped("scorer stopped".into()))?,
                Err(error) => {
                    complete = false;
                    tracing::warn!(%path, %error, "could not cut scoring units");
                }
            }
        }
        Ok(complete)
    };
    let read = async {
        let mut units = Vec::new();
        let mut complete = true;
        while let Some((path, cut)) = receiver.recv().await {
            for ScoringUnit {
                scope, lines, job, ..
            } in cut
            {
                let key = job.key();
                // A previous run, or an earlier unit of this one, may have read the same input.
                let scores = match known.get(&key).cloned() {
                    Some(scores) => scores,
                    None => match score(job).await.map_err(RunError::Scorer)? {
                        Outcome::Scored(scores) => {
                            known.insert(key.clone(), scores.clone());
                            scores
                        }
                        Outcome::Unavailable(reason) => {
                            complete = false;
                            tracing::debug!(%path, %reason, "unit not scored");
                            continue;
                        }
                    },
                };
                let unit = UnitScore {
                    path: path.clone(),
                    scope,
                    lines,
                    key,
                    scores,
                };
                emit(&unit).map_err(RunError::Stopped)?;
                units.push(unit);
            }
        }
        Ok((units, complete))
    };
    let (cut_all, (units, read_all)) = tokio::try_join!(cut, read)?;
    Ok(if cut_all && read_all {
        RunOutcome::Complete(Document::new(scored, units))
    } else {
        RunOutcome::Incomplete(units)
    })
}

#[cfg(test)]
mod tests;
