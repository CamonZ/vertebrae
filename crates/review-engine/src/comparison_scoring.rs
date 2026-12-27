//! Tauri-free comparison scoring job registry, types, and execution driver.

use std::{
    collections::HashMap,
    fmt,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use vertebrae_code_scoring::{scorer::Client, wire::Priority, Scores, Signal};
use vertebrae_sacrum_client::GraphqlClient;
use vertebrae_worktree_changes::{
    scores::{self, PullRequest, Run, RunError, Store, UnitScore},
    units::UnitScope,
};

use crate::review_story::ReviewStoryPr;

#[derive(Default)]
pub struct Jobs(Mutex<HashMap<String, CancellationToken>>);

impl Jobs {
    fn entries(&self) -> std::sync::MutexGuard<'_, HashMap<String, CancellationToken>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub fn register(&self, id: &str) -> CancellationToken {
        let token = CancellationToken::new();
        self.entries().insert(id.to_owned(), token.clone());
        token
    }

    pub fn cancel(&self, id: &str) {
        if let Some(token) = self.entries().get(id) {
            token.cancel();
        }
    }

    pub fn finish(&self, id: &str) {
        self.entries().remove(id);
    }

    #[cfg(test)]
    async fn run(
        &self,
        id: &str,
        token: CancellationToken,
        work: impl std::future::Future<Output = Result<(), String>>,
    ) {
        tokio::select! {
            biased;
            _ = token.cancelled() => {},
            result = work => {
                if let Err(error) = result { tracing::warn!(%error, "comparison scoring stopped"); }
            }
        }
        self.finish(id);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScoreTarget {
    Ticket {
        ticket_id: String,
    },
    PullRequest {
        ticket_id: String,
        pr: ReviewStoryPr,
    },
}

impl ScoreTarget {
    pub fn task_id(&self) -> &str {
        match self {
            Self::Ticket { ticket_id } | Self::PullRequest { ticket_id, .. } => ticket_id,
        }
    }

    pub fn pr(&self) -> Option<&ReviewStoryPr> {
        match self {
            Self::Ticket { .. } => None,
            Self::PullRequest { pr, .. } => Some(pr),
        }
    }
}

impl From<&ReviewStoryPr> for PullRequest {
    fn from(pr: &ReviewStoryPr) -> Self {
        Self {
            owner: pr.owner.clone(),
            repo: pr.repo.clone(),
            number: pr.number,
        }
    }
}

#[derive(Clone, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ComparisonScore {
    pub path: String,
    #[serde(flatten)]
    pub scope: UnitScope,
    pub line: u32,
    pub end_line: u32,
    pub signals: Vec<Signal>,
    pub scores: Scores,
}

impl From<&UnitScore> for ComparisonScore {
    fn from(unit: &UnitScore) -> Self {
        Self {
            path: unit.path.clone(),
            scope: unit.scope.clone(),
            line: unit.lines.start,
            end_line: unit.lines.end,
            signals: unit.scores.signals(),
            scores: unit.scores.clone(),
        }
    }
}

pub enum ScoreStop {
    Cancelled,
    Scorer(vertebrae_code_scoring::scorer::Incompatible),
}

impl fmt::Display for ScoreStop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled"),
            Self::Scorer(error) => error.fmt(f),
        }
    }
}

pub fn scorer_client(program: PathBuf) -> Result<Client, String> {
    let data_dir = vertebrae_installer::data_dir().map_err(|e| e.to_string())?;
    Ok(Client::new(data_dir, program, Priority::Interactive))
}

pub async fn run_scoring_job<F>(
    run: Run,
    scorer: Client,
    emit_score: F,
    store_target: Option<(String, Arc<GraphqlClient>)>,
    token: CancellationToken,
) where
    F: Fn(ComparisonScore) -> Result<(), String>,
{
    let store = store_target.as_ref().map(|(task, services)| Store {
        artifacts: services.as_ref(),
        task,
    });

    let result = scores::score(
        run,
        store.as_ref(),
        |job| {
            let token = token.clone();
            let call = scorer.try_score(job);
            async move {
                tokio::select! {
                    biased;
                    () = token.cancelled() => Err(ScoreStop::Cancelled),
                    outcome = call => outcome.map_err(ScoreStop::Scorer),
                }
            }
        },
        |unit| {
            if token.is_cancelled() {
                return Err("cancelled".into());
            }
            emit_score(unit.into())
        },
    )
    .await;

    if let Err(error) = result {
        if !matches!(error, RunError::Scorer(ScoreStop::Cancelled)) && !token.is_cancelled() {
            tracing::warn!(%error, "comparison scoring stopped");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancelling_a_registered_job_drops_pending_units_and_retires_only_that_job() {
        let jobs = Jobs::default();
        let token = jobs.register("current");
        let other = jobs.register("other");
        let (started, running) = tokio::sync::oneshot::channel();
        let (release, barrier) = tokio::sync::oneshot::channel::<()>();
        let mut completed = Vec::new();
        let work = async {
            completed.push(1);
            started.send(()).unwrap();
            barrier.await.unwrap();
            completed.push(2);
            Ok(())
        };
        let cancel = async {
            running.await.unwrap();
            jobs.cancel("current");
        };
        tokio::join!(jobs.run("current", token, work), cancel);
        assert!(release.send(()).is_err());
        assert_eq!(completed, [1]);
        assert!(!jobs.entries().contains_key("current"));
        assert!(jobs.entries().contains_key("other"));
        assert!(!other.is_cancelled());
    }
}
