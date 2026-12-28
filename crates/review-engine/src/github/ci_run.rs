//! One workflow run as a timeline: when each job was made, started and ended,
//! what it needed, and the chain of jobs that set the run's length.

mod needs;

use super::{GitHubLookup, GithubCheckOutcome, GithubCheckStatus, GithubErrorKind, GithubFailure};
use needs::{Need, Unknown, Workflows};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, future::Future, sync::Arc};
use vertebrae_github::{ActionsJob, ActionsRun, CheckOutcome, GitHubError, RepoRef};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct GithubCiRunRequest {
    pub host: String,
    /// `owner/name`.
    pub repo: String,
    /// The workflow run, as a check's `actionsRun` names it.
    pub run: String,
    /// The latest attempt when left out.
    pub attempt: Option<u32>,
}

/// What a job did in the attempt shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum GithubCiJobPart {
    /// It ran, or waited to.
    Ran,
    Skipped,
    /// It finished in an earlier attempt and was not run again.
    Kept,
}

/// One entry of a job's `needs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct GithubCiNeed {
    /// Its name in the workflow file.
    pub key: String,
    /// The IDs of the jobs it stands for: several for a matrix or a called
    /// workflow.
    pub jobs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct GithubCiJob {
    pub id: String,
    pub name: String,
    pub url: Option<String>,
    pub status: GithubCheckStatus,
    pub outcome: Option<GithubCheckOutcome>,
    pub part: GithubCiJobPart,
    pub created_at: Option<String>,
    /// `None` while the job waits for a runner, or if it never got one.
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    /// `None` when the workflow files do not say.
    pub needs: Option<Vec<GithubCiNeed>>,
}

/// The jobs that set the run's length: from the last to end, each time the
/// job it needed that ended last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum GithubCiChain {
    /// Job IDs, first to last.
    Known { jobs: Vec<String> },
    /// The run is still going, so its last job is not known.
    Unfinished,
    /// A workflow file could not be read.
    Unreadable {
        path: String,
        failure: GithubFailure,
    },
    /// The workflow files do not account for the run's jobs.
    Unmatched { reason: String },
}

impl From<Unknown> for GithubCiChain {
    fn from(unknown: Unknown) -> Self {
        match unknown {
            Unknown::Unreadable { path, failure } => Self::Unreadable { path, failure },
            Unknown::Unmatched { reason } => Self::Unmatched { reason },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct GithubCiRun {
    pub id: String,
    /// The workflow's name.
    pub name: String,
    pub url: Option<String>,
    pub attempt: u32,
    pub latest_attempt: u32,
    pub finished: bool,
    /// In order of start; those still waiting come last.
    pub jobs: Vec<GithubCiJob>,
    pub chain: GithubCiChain,
}

/// Reads of workflow runs.
pub trait RunLookup: Sync {
    fn run(
        &self,
        repo: &RepoRef,
        id: u64,
        attempt: Option<u32>,
    ) -> impl Future<Output = Result<ActionsRun, GitHubError>> + Send;

    fn run_jobs(
        &self,
        repo: &RepoRef,
        id: u64,
        attempt: u32,
    ) -> impl Future<Output = Result<Vec<ActionsJob>, GitHubError>> + Send;

    fn workflow_file(
        &self,
        repo: &RepoRef,
        path: &str,
        sha: &str,
    ) -> impl Future<Output = Result<Arc<str>, GitHubError>> + Send;
}

impl RunLookup for GitHubLookup {
    async fn run(
        &self,
        repo: &RepoRef,
        id: u64,
        attempt: Option<u32>,
    ) -> Result<ActionsRun, GitHubError> {
        let (client, token) = self.session().await?;
        client.actions_run(&token, repo, id, attempt).await
    }

    async fn run_jobs(
        &self,
        repo: &RepoRef,
        id: u64,
        attempt: u32,
    ) -> Result<Vec<ActionsJob>, GitHubError> {
        let (client, token) = self.session().await?;
        client.actions_run_jobs(&token, repo, id, attempt).await
    }

    async fn workflow_file(
        &self,
        repo: &RepoRef,
        path: &str,
        sha: &str,
    ) -> Result<Arc<str>, GitHubError> {
        let (client, token) = self.session().await?;
        client.workflow_file(&token, repo, path, sha).await
    }
}

/// GitHub gives every time as `YYYY-MM-DDTHH:MM:SSZ`, so they compare as text.
fn part_of(job: &ActionsJob, run: &ActionsRun) -> GithubCiJobPart {
    if job.outcome == Some(CheckOutcome::Skipped) {
        return GithubCiJobPart::Skipped;
    }
    let ended_before = matches!(
        (&job.completed_at, &run.started_at),
        (Some(ended), Some(began)) if ended < began
    );
    if run.attempt > 1 && ended_before {
        GithubCiJobPart::Kept
    } else {
        GithubCiJobPart::Ran
    }
}

/// The needed job that ended last. One that was skipped held the job up only
/// through what it needed itself; one kept from an earlier attempt did not.
fn waited_for(
    job: usize,
    jobs: &[GithubCiJob],
    needs: &[Vec<Need>],
    seen: &mut HashSet<usize>,
) -> Option<usize> {
    let mut ran = Vec::new();
    for &needed in needs[job].iter().flat_map(|need| &need.jobs) {
        if !seen.insert(needed) {
            continue;
        }
        match jobs[needed].part {
            GithubCiJobPart::Ran => ran.push(needed),
            GithubCiJobPart::Skipped => ran.extend(waited_for(needed, jobs, needs, seen)),
            GithubCiJobPart::Kept => {}
        }
    }
    ran.into_iter().max_by_key(|&needed| ended(&jobs[needed]))
}

/// Of jobs that end in the same second, the one that started later.
fn ended(job: &GithubCiJob) -> (Option<&str>, Option<&str>) {
    (job.completed_at.as_deref(), job.started_at.as_deref())
}

fn chain_of(finished: bool, jobs: &[GithubCiJob], needs: &[Vec<Need>]) -> GithubCiChain {
    if !finished || jobs.iter().any(|job| job.completed_at.is_none()) {
        return GithubCiChain::Unfinished;
    }
    let mut chain = Vec::new();
    let mut next = (0..jobs.len())
        .filter(|&index| jobs[index].part == GithubCiJobPart::Ran)
        .max_by_key(|&index| ended(&jobs[index]));
    while let Some(index) = next {
        let job = &jobs[index];
        chain.push(job.id.clone());
        next = waited_for(index, jobs, needs, &mut HashSet::from([index]));
        if let Some(needed) = next.map(|needed| &jobs[needed]) {
            // Then the file read is not the one the run used.
            let began = job.started_at.as_ref().or(job.completed_at.as_ref());
            if needed.completed_at.as_ref() > began {
                return GithubCiChain::Unmatched {
                    reason: format!(
                        "“{}” started before “{}” ended, which the workflow file says it needs",
                        job.name, needed.name
                    ),
                };
            }
        }
        if chain.len() > jobs.len() {
            return GithubCiChain::Unmatched {
                reason: "the workflow file's jobs need each other".into(),
            };
        }
    }
    chain.reverse();
    GithubCiChain::Known { jobs: chain }
}

fn with_needs(jobs: &mut [GithubCiJob], needs: &[Vec<Need>]) {
    let ids: Vec<String> = jobs.iter().map(|job| job.id.clone()).collect();
    for (job, needs) in jobs.iter_mut().zip(needs) {
        job.needs = Some(
            needs
                .iter()
                .map(|need| GithubCiNeed {
                    key: need.key.clone(),
                    jobs: need.jobs.iter().map(|&index| ids[index].clone()).collect(),
                })
                .collect(),
        );
    }
}

fn job_of(job: &ActionsJob, run: &ActionsRun) -> GithubCiJob {
    GithubCiJob {
        id: job.id.to_string(),
        name: job.name.clone(),
        url: job.url.clone(),
        status: job.status.into(),
        outcome: job.outcome.map(Into::into),
        part: part_of(job, run),
        created_at: job.created_at.clone(),
        started_at: job.started_at.clone(),
        completed_at: job.completed_at.clone(),
        needs: None,
    }
}

fn rejected(message: String) -> GithubFailure {
    GithubFailure {
        kind: GithubErrorKind::Rejected,
        message,
        retry_after_secs: None,
    }
}

/// One attempt of a workflow run. Only failing to read the run or its jobs
/// fails it: without the workflow files the times are still good.
pub async fn ci_run<L: RunLookup>(
    request: &GithubCiRunRequest,
    lookup: &L,
) -> Result<GithubCiRun, GithubFailure> {
    let repo = super::checks::parse_repo(&request.host, &request.repo)?;
    let id: u64 = request
        .run
        .parse()
        .map_err(|_| rejected(format!("{:?} is not a workflow run", request.run)))?;

    let latest = lookup.run(&repo, id, None).await?;
    let latest_attempt = latest.attempt;
    let run = match request.attempt {
        Some(attempt) if attempt != latest_attempt => lookup.run(&repo, id, Some(attempt)).await?,
        _ => latest,
    };
    let (listed, workflows) = futures::future::join(
        lookup.run_jobs(&repo, id, run.attempt),
        Workflows::read(&repo, &run, lookup),
    )
    .await;
    let mut listed = listed?;
    listed.sort_by(|a, b| {
        let order = |job: &ActionsJob| (job.started_at.is_none(), job.started_at.clone());
        order(a)
            .cmp(&order(b))
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.name.cmp(&b.name))
    });

    let mut jobs: Vec<GithubCiJob> = listed.iter().map(|job| job_of(job, &run)).collect();
    let chain = match workflows.and_then(|workflows| workflows.needs(&listed)) {
        Ok(needs) => {
            with_needs(&mut jobs, &needs);
            chain_of(run.finished, &jobs, &needs)
        }
        Err(unknown) => unknown.into(),
    };
    if matches!(chain, GithubCiChain::Unmatched { .. }) {
        for job in &mut jobs {
            job.needs = None;
        }
    }
    Ok(GithubCiRun {
        id: run.id.to_string(),
        name: run.name,
        url: run.url,
        attempt: run.attempt,
        latest_attempt,
        finished: run.finished,
        jobs,
        chain,
    })
}
