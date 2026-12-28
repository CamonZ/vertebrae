//! GitHub Actions workflow runs over REST: one attempt of a run, its jobs
//! with their times, and the workflow files it was made from. GraphQL gives
//! neither a job's creation time nor earlier attempts.

use crate::{
    checks::{CheckOutcome, CheckStatus},
    error::bounded_message,
    GitHubClient, GitHubError, GitHubToken, RepoRef,
};
use serde::{de::DeserializeOwned, Deserialize};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

const JSON: &str = "application/vnd.github+json";
const RAW: &str = "application/vnd.github.raw+json";
const JOBS_PER_PAGE: usize = 100;
/// GitHub allows 256 jobs per matrix; no real run comes near this many pages.
const MAX_JOB_PAGES: usize = 10;
/// Kept workflow files, and the largest one worth keeping.
const CACHED_FILES: usize = 64;
const MAX_CACHED_FILE_BYTES: usize = 256 * 1024;

/// A reusable workflow a run called, at the commit it was read from.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReferencedWorkflow {
    /// `owner/repo/.github/workflows/file.yml@ref`.
    pub path: String,
    pub sha: String,
    /// Such as `refs/pull/7/merge`: for a workflow called by its path alone,
    /// the ref the run itself was made from.
    #[serde(rename = "ref")]
    pub git_ref: Option<String>,
}

/// One attempt of a workflow run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionsRun {
    pub id: u64,
    pub name: String,
    pub url: Option<String>,
    pub event: String,
    pub attempt: u32,
    pub finished: bool,
    /// When this attempt began.
    pub started_at: Option<String>,
    pub head_sha: String,
    /// The workflow file in the run's repository.
    pub path: String,
    pub referenced_workflows: Vec<ReferencedWorkflow>,
}

/// A job as one attempt lists it. Times are RFC 3339 in UTC, to the second.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionsJob {
    pub id: u64,
    pub name: String,
    pub url: Option<String>,
    pub status: CheckStatus,
    pub outcome: Option<CheckOutcome>,
    pub created_at: Option<String>,
    /// `None` until a runner took the job, and for one that never got any.
    /// GitHub repeats the creation time there instead.
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

#[derive(Deserialize)]
struct RunBody {
    id: u64,
    name: Option<String>,
    html_url: Option<String>,
    event: String,
    run_attempt: u32,
    status: Option<String>,
    run_started_at: Option<String>,
    head_sha: String,
    path: String,
    referenced_workflows: Option<Vec<ReferencedWorkflow>>,
}

#[derive(Deserialize)]
struct JobsBody {
    total_count: usize,
    jobs: Vec<JobBody>,
}

#[derive(Deserialize)]
struct JobBody {
    id: u64,
    name: String,
    html_url: Option<String>,
    status: String,
    conclusion: Option<String>,
    created_at: Option<String>,
    started_at: Option<String>,
    completed_at: Option<String>,
    runner_id: Option<u64>,
    #[serde(default)]
    steps: Vec<serde::de::IgnoredAny>,
}

impl From<RunBody> for ActionsRun {
    fn from(run: RunBody) -> Self {
        // A run of another ref names it after the path.
        let path = run.path.split('@').next().unwrap_or_default().to_owned();
        Self {
            id: run.id,
            name: run
                .name
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| path.clone()),
            url: run.html_url,
            event: run.event,
            attempt: run.run_attempt,
            finished: run.status.as_deref() == Some("completed"),
            started_at: run.run_started_at,
            head_sha: run.head_sha,
            path,
            referenced_workflows: run.referenced_workflows.unwrap_or_default(),
        }
    }
}

impl TryFrom<JobBody> for ActionsJob {
    type Error = GitHubError;

    fn try_from(job: JobBody) -> Result<Self, GitHubError> {
        let outcome = match (job.status.as_str(), job.conclusion.as_deref()) {
            ("completed", conclusion) => {
                let raw = conclusion.unwrap_or_default();
                let outcome = CheckOutcome::parse_conclusion(&raw.to_ascii_uppercase());
                Some(outcome.ok_or_else(|| GitHubError::Decode {
                    message: format!(
                        "Unknown conclusion {} for job {}",
                        bounded_message(raw),
                        job.id
                    ),
                })?)
            }
            _ => None,
        };
        let status = match (job.status.as_str(), outcome) {
            (_, Some(outcome)) => outcome.status(),
            ("in_progress", None) => CheckStatus::Running,
            _ => CheckStatus::Queued,
        };
        let had_runner = job.runner_id.is_some_and(|id| id != 0) || !job.steps.is_empty();
        let started = match status {
            CheckStatus::Queued => false,
            CheckStatus::Running => true,
            CheckStatus::Failed | CheckStatus::Passed => had_runner,
        };
        Ok(Self {
            id: job.id,
            name: job.name,
            url: job.html_url,
            status,
            outcome,
            created_at: job.created_at,
            started_at: job.started_at.filter(|_| started),
            completed_at: job.completed_at.filter(|_| outcome.is_some()),
        })
    }
}

/// Workflow files by repository, path and commit. A commit never changes, so
/// an entry stays valid until it is evicted, oldest first.
#[derive(Debug, Default)]
pub(crate) struct WorkflowFileCache(Mutex<VecDeque<(String, Arc<str>)>>);

impl WorkflowFileCache {
    fn entries(&self) -> std::sync::MutexGuard<'_, VecDeque<(String, Arc<str>)>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn get(&self, key: &str) -> Option<Arc<str>> {
        let entries = self.entries();
        let (_, text) = entries.iter().find(|(cached, _)| cached == key)?;
        Some(Arc::clone(text))
    }

    fn insert(&self, key: String, text: Arc<str>) {
        let mut entries = self.entries();
        if text.len() > MAX_CACHED_FILE_BYTES || entries.iter().any(|(cached, _)| *cached == key) {
            return;
        }
        entries.push_back((key, text));
        if entries.len() > CACHED_FILES {
            entries.pop_front();
        }
    }
}

impl GitHubClient {
    async fn actions_json<T: DeserializeOwned>(
        &self,
        token: &GitHubToken,
        repo: &RepoRef,
        rest: &[&str],
        query: &[(&str, &str)],
    ) -> Result<T, GitHubError> {
        let mut segments = vec!["repos", &repo.owner, &repo.repo, "actions", "runs"];
        segments.extend(rest);
        let body = self.rest_get(token, &segments, query, JSON).await?;
        serde_json::from_slice(&body).map_err(|err| GitHubError::Decode {
            message: format!("Invalid workflow run JSON: {err}"),
        })
    }

    /// One attempt of a workflow run; the latest unless `attempt` names one.
    pub async fn actions_run(
        &self,
        token: &GitHubToken,
        repo: &RepoRef,
        run_id: u64,
        attempt: Option<u32>,
    ) -> Result<ActionsRun, GitHubError> {
        let run = run_id.to_string();
        let attempt = attempt.map(|attempt| attempt.to_string());
        let mut rest = vec![run.as_str()];
        if let Some(attempt) = &attempt {
            rest.extend(["attempts", attempt.as_str()]);
        }
        let body: RunBody = self.actions_json(token, repo, &rest, &[]).await?;
        Ok(body.into())
    }

    /// Every job one attempt of a run lists, those kept from an earlier
    /// attempt and skipped ones included.
    pub async fn actions_run_jobs(
        &self,
        token: &GitHubToken,
        repo: &RepoRef,
        run_id: u64,
        attempt: u32,
    ) -> Result<Vec<ActionsJob>, GitHubError> {
        let (run, attempt) = (run_id.to_string(), attempt.to_string());
        let rest = [run.as_str(), "attempts", attempt.as_str(), "jobs"];
        let per_page = JOBS_PER_PAGE.to_string();
        let mut jobs = Vec::new();
        for page in 1..=MAX_JOB_PAGES {
            let page = page.to_string();
            let query = [("per_page", per_page.as_str()), ("page", page.as_str())];
            let body: JobsBody = self.actions_json(token, repo, &rest, &query).await?;
            let read = body.jobs.len();
            for job in body.jobs {
                jobs.push(ActionsJob::try_from(job)?);
            }
            if read < JOBS_PER_PAGE || jobs.len() >= body.total_count {
                return Ok(jobs);
            }
        }
        Err(GitHubError::Decode {
            message: format!(
                "The run has more than {} jobs",
                MAX_JOB_PAGES * JOBS_PER_PAGE
            ),
        })
    }

    /// The text of a workflow file at a commit, read once.
    pub async fn workflow_file(
        &self,
        token: &GitHubToken,
        repo: &RepoRef,
        path: &str,
        sha: &str,
    ) -> Result<Arc<str>, GitHubError> {
        let key = format!("{}/{path}@{sha}", repo.full_name());
        if let Some(text) = self.workflow_files.get(&key) {
            return Ok(text);
        }
        let mut segments = vec!["repos", &repo.owner, &repo.repo, "contents"];
        segments.extend(path.split('/'));
        let body = self
            .rest_get(token, &segments, &[("ref", sha)], RAW)
            .await?;
        let text: Arc<str> = String::from_utf8(body)
            .map_err(|_| GitHubError::Decode {
                message: format!("{path} is not UTF-8"),
            })?
            .into();
        self.workflow_files.insert(key, Arc::clone(&text));
        Ok(text)
    }
}

#[cfg(test)]
mod tests;
