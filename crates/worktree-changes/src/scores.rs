use crate::comparison::{ComparisonSnapshot, WorktreeChange};
use crate::units::{self, ScoringUnit, UnitScope};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt,
    future::Future,
    path::PathBuf,
    sync::{Arc, Mutex as StdMutex, OnceLock},
};
use tokio::sync::Mutex as AsyncMutex;
use vertebrae_code_scoring::{pinned, Job, Outcome, Scores};
use vertebrae_core::{
    ArtifactLinkMetadata, ArtifactService, CreateArtifactInput, GetArtifactByLogicalNameInput,
    ServiceError, ServiceResult, UpdateArtifactInput,
};
use vertebrae_syntax::semantic::LineSpan;

pub const LOGICAL_NAME: &str = "code-scores";
const FILENAME: &str = "code-scores.json";
const VERSION: u8 = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct PullRequest {
    pub owner: String,
    pub repo: String,
    pub number: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target", rename_all = "snake_case")]
pub enum ScoredTarget {
    WorkingTree { head: String },
    Commit { head: String },
    PullRequest { pr: PullRequest, head: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scored {
    #[serde(flatten)]
    pub target: ScoredTarget,
    pub base: String,
    pub worktree: String,
}

impl Scored {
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

    pub fn is_pull_request(&self, pr: &PullRequest, base: &str, head: &str) -> bool {
        matches!(&self.target, ScoredTarget::PullRequest { pr: scored, head: at }
            if scored == pr && at == head)
            && self.base == base
    }

    fn pull_request_context(&self) -> Option<(PullRequest, String, String)> {
        match &self.target {
            ScoredTarget::PullRequest { pr, head } => {
                Some((pr.clone(), self.base.clone(), head.clone()))
            }
            ScoredTarget::WorkingTree { .. } | ScoredTarget::Commit { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnitScore {
    pub path: String,
    #[serde(flatten)]
    pub scope: UnitScope,
    pub lines: LineSpan,
    pub key: String,
    pub scores: Scores,
}

impl UnitScore {
    fn to_ref(&self) -> UnitRef {
        UnitRef {
            path: self.path.clone(),
            scope: self.scope.clone(),
            lines: self.lines,
            key: self.key.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitRef {
    pub path: String,
    #[serde(flatten)]
    pub scope: UnitScope,
    pub lines: LineSpan,
    pub key: String,
}

impl UnitRef {
    fn same_location(&self, other: &Self) -> bool {
        self.path == other.path && self.scope == other.scope && self.lines == other.lines
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestScores {
    pub pr: PullRequest,
    pub base: String,
    pub head: String,
    pub units: Vec<UnitRef>,
}

impl PullRequestScores {
    fn matches(&self, pr: &PullRequest, base: &str, head: &str) -> bool {
        self.pr == *pr && self.base == base && self.head == head
    }

    fn merge_units(&mut self, incoming: &[UnitRef]) {
        for unit in incoming {
            if let Some(existing) = self.units.iter_mut().find(|u| u.same_location(unit)) {
                existing.key.clone_from(&unit.key);
            } else {
                self.units.push(unit.clone());
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub version: u8,
    pub model: String,
    pub units: BTreeMap<String, Scores>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<PullRequestScores>,
}

impl Document {
    pub fn empty() -> Self {
        Self {
            version: VERSION,
            model: pinned::version().to_owned(),
            units: BTreeMap::new(),
            pull_request: None,
        }
    }

    fn current(&self) -> bool {
        self.version == VERSION && self.model == pinned::version()
    }

    pub fn is_pull_request(&self, pr: &PullRequest, base: &str, head: &str) -> bool {
        self.pull_request
            .as_ref()
            .is_some_and(|snapshot| snapshot.matches(pr, base, head))
    }

    pub fn merge(
        &mut self,
        units: impl IntoIterator<Item = (String, Scores)>,
        pull_request: Option<&PullRequestScores>,
    ) {
        self.units.extend(units);

        if let Some(incoming) = pull_request {
            match &mut self.pull_request {
                Some(existing)
                    if existing.matches(&incoming.pr, &incoming.base, &incoming.head) =>
                {
                    existing.merge_units(&incoming.units);
                }
                slot => {
                    *slot = Some(incoming.clone());
                }
            }
        }
    }

    pub fn hints(&self, path: &str, id: &str) -> Option<String> {
        self.hints_among(&self.pull_request.as_ref()?.units, path, id)
    }

    pub fn hints_among(&self, units: &[UnitRef], path: &str, id: &str) -> Option<String> {
        let hunk = units.iter().find(|unit| {
            unit.path == path && matches!(&unit.scope, UnitScope::Hunk { id: at } if at == id)
        })?;
        let hunk_scores = self.units.get(&hunk.key)?;

        let mut hints = Vec::new();
        for head in ["hunk_importance", "hunk_doing"] {
            if let Some((label, _)) = hunk_scores
                .heads
                .get(head)
                .and_then(|predictions| predictions.iter().max_by(|a, b| a.1.total_cmp(b.1)))
            {
                hints.push(format!("{head}={label}"));
            }
        }

        let mut probes = BTreeSet::new();
        for unit in units.iter().filter(|unit| {
            unit.path == path
                && match unit.scope {
                    UnitScope::File | UnitScope::Diff => true,
                    UnitScope::Function => unit.lines.overlaps(hunk.lines.start, hunk.lines.end),
                    UnitScope::Hunk { .. } | UnitScope::Block => false,
                }
        }) {
            if let Some(scores) = self.units.get(&unit.key) {
                probes.extend(scores.signals().into_iter().map(|signal| signal.probe));
            }
        }

        hints.extend(probes.into_iter().take(6).map(String::from));
        (!hints.is_empty()).then(|| hints.join(", "))
    }
}

fn task_lock(task: &str) -> Arc<AsyncMutex<()>> {
    static LOCKS: OnceLock<StdMutex<HashMap<String, Arc<AsyncMutex<()>>>>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| StdMutex::new(HashMap::new()));
    let mut guard = map
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .entry(task.to_owned())
        .or_insert_with(|| Arc::new(AsyncMutex::new(())))
        .clone()
}

pub struct Store<'a> {
    pub artifacts: &'a dyn ArtifactService,
    pub task: &'a str,
}

impl Store<'_> {
    fn address(&self) -> GetArtifactByLogicalNameInput {
        GetArtifactByLogicalNameInput::new("task", self.task, LOGICAL_NAME)
    }

    fn parse(&self, body: &str) -> Option<Document> {
        serde_json::from_str::<Document>(body)
            .inspect_err(
                |error| tracing::warn!(%error, task = self.task, "Malformed code-score artifact"),
            )
            .ok()
            .filter(|document| {
                let current = document.current();
                if !current {
                    tracing::debug!(
                        version = document.version,
                        model = %document.model,
                        "Skipping code scores from another model"
                    );
                }
                current
            })
    }

    pub async fn load(&self) -> ServiceResult<Option<Document>> {
        let Some(artifact) = self
            .artifacts
            .find_artifact_by_logical_name(self.address())
            .await?
        else {
            return Ok(None);
        };
        Ok(self.parse(&artifact.body))
    }

    async fn update_existing(
        &self,
        artifact: &vertebrae_core::Artifact,
        units: &[(String, Scores)],
        pull_request: Option<&PullRequestScores>,
    ) -> ServiceResult<Document> {
        let mut document = self.parse(&artifact.body).unwrap_or_else(Document::empty);
        document.merge(units.iter().cloned(), pull_request);
        let (body, metadata) = serialize_document(&document)?;

        self.artifacts
            .update_artifact(
                artifact.id,
                UpdateArtifactInput::new()
                    .with_filename(FILENAME)
                    .with_body(body)
                    .with_metadata(metadata),
            )
            .await?;

        Ok(document)
    }

    pub async fn merge(
        &self,
        units: &[(String, Scores)],
        pull_request: Option<&PullRequestScores>,
    ) -> ServiceResult<Document> {
        let lock = task_lock(self.task);
        let _guard = lock.lock().await;

        if let Some(artifact) = self
            .artifacts
            .find_artifact_by_logical_name(self.address())
            .await?
        {
            return self.update_existing(&artifact, units, pull_request).await;
        }

        let mut document = Document::empty();
        document.merge(units.iter().cloned(), pull_request);
        let (body, metadata) = serialize_document(&document)?;
        let address = self.address();

        let create = self
            .artifacts
            .create_artifact(
                CreateArtifactInput::new(FILENAME, body)
                    .with_subject(address.subject_type, address.subject_id)
                    .with_logical_name(address.logical_name)
                    .with_metadata(metadata),
            )
            .await;

        match create {
            Ok(_) => Ok(document),
            Err(error) => {
                let Some(artifact) = self
                    .artifacts
                    .find_artifact_by_logical_name(self.address())
                    .await?
                else {
                    return Err(error);
                };

                self.update_existing(&artifact, units, pull_request).await
            }
        }
    }
}

fn serialize_document(document: &Document) -> ServiceResult<(String, ArtifactLinkMetadata)> {
    let metadata = ArtifactLinkMetadata::new("code_scores", "json", "classifier", "raw")
        .with_extension("model", json!(document.model));
    let body = serde_json::to_string(document).map_err(|error| ServiceError::ValidationFailed {
        message: error.to_string(),
    })?;
    Ok((body, metadata))
}

pub struct Run {
    pub root: PathBuf,
    pub comparison: ComparisonSnapshot,
    pub files: Vec<WorktreeChange>,
    pub title: String,
    pub scored: Scored,
}

#[derive(Debug)]
pub struct RunSummary {
    pub complete: bool,
    pub units: Vec<UnitScore>,
}

#[derive(Debug)]
pub enum RunError<E> {
    Scorer(E),
    Store(ServiceError),
    Stopped(String),
}

impl<E: fmt::Display> fmt::Display for RunError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scorer(error) => error.fmt(f),
            Self::Store(error) => error.fmt(f),
            Self::Stopped(reason) => f.write_str(reason),
        }
    }
}

pub async fn score<F, E>(
    run: Run,
    store: Option<&Store<'_>>,
    score: impl Fn(Job) -> F,
    emit: impl Fn(&UnitScore) -> Result<(), String>,
) -> Result<RunSummary, RunError<E>>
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

    let previous = match store {
        Some(store) => store.load().await.map_err(RunError::Store)?,
        None => None,
    };

    let pr_context = scored.pull_request_context();
    let pr_already_recorded = pr_context.as_ref().is_some_and(|(pr, base, head)| {
        previous
            .as_ref()
            .is_some_and(|doc| doc.is_pull_request(pr, base, head))
    });

    let known: HashMap<String, Scores> = previous
        .into_iter()
        .flat_map(|document| document.units)
        .collect();

    let (sender, receiver) = tokio::sync::mpsc::channel(1);
    let cut = cut_files(root, comparison, files, title, sender);
    let persist = PersistTarget {
        store,
        pull_request: pr_context.as_ref(),
    };
    let read = read_units(receiver, known, persist, score, emit);

    let (cut_all, (units, read_all)) = tokio::try_join!(cut, read)?;

    if let (Some(store), Some((pr, base, head))) = (store, pr_context) {
        if !pr_already_recorded && !units.is_empty() {
            let pr_snapshot = PullRequestScores {
                pr,
                base,
                head,
                units: units.iter().map(UnitScore::to_ref).collect(),
            };
            store
                .merge(&[], Some(&pr_snapshot))
                .await
                .map_err(RunError::Store)?;
        }
    }

    Ok(RunSummary {
        complete: cut_all && read_all,
        units,
    })
}

struct PersistTarget<'a> {
    store: Option<&'a Store<'a>>,
    pull_request: Option<&'a (PullRequest, String, String)>,
}

async fn read_units<F, E>(
    mut receiver: tokio::sync::mpsc::Receiver<(String, Vec<ScoringUnit>)>,
    mut known: HashMap<String, Scores>,
    persist: PersistTarget<'_>,
    score: impl Fn(Job) -> F,
    emit: impl Fn(&UnitScore) -> Result<(), String>,
) -> Result<(Vec<UnitScore>, bool), RunError<E>>
where
    F: Future<Output = Result<Outcome, E>>,
{
    let mut units = Vec::new();
    let mut complete = true;

    while let Some((path, cut)) = receiver.recv().await {
        for ScoringUnit {
            scope, lines, job, ..
        } in cut
        {
            let key = job.key();
            let (scores, newly_scored) = match known.get(&key).cloned() {
                Some(scores) => (scores, false),
                None => match score(job).await.map_err(RunError::Scorer)? {
                    Outcome::Scored(scores) => {
                        known.insert(key.clone(), scores.clone());
                        (scores, true)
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

            if newly_scored {
                if let Some(store) = persist.store {
                    let pr_update =
                        persist
                            .pull_request
                            .map(|(pr, base, head)| PullRequestScores {
                                pr: pr.clone(),
                                base: base.clone(),
                                head: head.clone(),
                                units: vec![unit.to_ref()],
                            });
                    store
                        .merge(
                            &[(unit.key.clone(), unit.scores.clone())],
                            pr_update.as_ref(),
                        )
                        .await
                        .map_err(RunError::Store)?;
                }
            }

            units.push(unit);
        }
    }

    Ok((units, complete))
}

async fn cut_files<E>(
    root: PathBuf,
    comparison: ComparisonSnapshot,
    files: Vec<WorktreeChange>,
    title: String,
    sender: tokio::sync::mpsc::Sender<(String, Vec<ScoringUnit>)>,
) -> Result<bool, RunError<E>> {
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
}

#[cfg(test)]
mod tests;
