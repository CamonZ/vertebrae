use crate::commands::{require_active_task, AppState, ReviewStoryPr};
use crate::install::SCORER_BIN;
use crate::vertebrae_model::VertebraeModel;
use serde::Deserialize;
use std::{collections::HashMap, fmt, path::PathBuf, sync::Mutex};
use tauri::{ipc::Channel, AppHandle, Manager};
use tokio_util::sync::CancellationToken;
use vertebrae_code_scoring::{scorer::Client, wire::Priority, Scores, Signal};
use vertebrae_sacrum_client::GraphqlClient;

use vertebrae_worktree_changes::{
    comparison::{ComparisonSnapshot, WorktreeChange},
    scores::{self, PullRequest, Run, RunError, Scored, Store, UnitScore},
    units::UnitScope,
};

#[derive(Default)]
pub struct Jobs(Mutex<HashMap<String, CancellationToken>>);

impl Jobs {
    fn entries(&self) -> std::sync::MutexGuard<'_, HashMap<String, CancellationToken>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn register(&self, id: &str) -> CancellationToken {
        let token = CancellationToken::new();
        self.entries().insert(id.to_owned(), token.clone());
        token
    }

    fn cancel(&self, id: &str) {
        if let Some(token) = self.entries().get(id) {
            token.cancel();
        }
    }

    fn finish(&self, id: &str) {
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

#[derive(Deserialize, specta::Type)]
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
    fn task_id(&self) -> &str {
        match self {
            Self::Ticket { ticket_id } | Self::PullRequest { ticket_id, .. } => ticket_id,
        }
    }

    fn pr(&self) -> Option<&ReviewStoryPr> {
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

#[derive(Clone, serde::Serialize, specta::Type)]
pub struct ComparisonScore {
    path: String,
    #[serde(flatten)]
    scope: UnitScope,
    line: u32,
    end_line: u32,
    signals: Vec<Signal>,
    scores: Scores,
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

enum ScoreStop {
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

async fn resolve_target(
    state: &AppState,
    target: &ScoreTarget,
) -> Result<(String, std::sync::Arc<GraphqlClient>), String> {
    let services = {
        let guard = state.services.read().await;
        guard.clone().ok_or("No project selected")?
    };
    let project_id = {
        let clients = state.sacrum_client.read().await;
        clients
            .as_ref()
            .ok_or("No project selected")?
            .project_id()
            .to_owned()
    };

    let task = require_active_task(&services, &project_id, target.task_id(), "Code scores")
        .await
        .map_err(|e| e.message)?;

    Ok((task.title, services))
}

#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_arguments,
    reason = "Tauri command receives AppHandle and comparison scoring arguments"
)]
pub async fn start_comparison_scoring(
    app: AppHandle,
    worktree_path: String,
    comparison: ComparisonSnapshot,
    files: Vec<WorktreeChange>,
    results: Channel<ComparisonScore>,
    target: Option<ScoreTarget>,
) -> Result<Option<String>, String> {
    if app
        .state::<VertebraeModel>()
        .ready_directory()
        .await
        .is_none()
    {
        return Ok(None);
    }

    let scorer = scorer()?;

    if let Some(pr) = target.as_ref().and_then(ScoreTarget::pr) {
        pr.validate().map_err(|e| e.message)?;
    }

    let (title, services) = match &target {
        Some(target) => {
            let (title, services) = resolve_target(&app.state::<AppState>(), target).await?;
            (title, Some(services))
        }
        None => (String::new(), None),
    };

    let id = uuid::Uuid::new_v4().to_string();
    let token = app.state::<Jobs>().register(&id);
    let job = id.clone();

    let scored = Scored::new(
        &comparison,
        target
            .as_ref()
            .and_then(ScoreTarget::pr)
            .map(PullRequest::from),
        worktree_path.clone(),
    );
    let run = Run {
        root: PathBuf::from(worktree_path),
        comparison,
        files,
        title,
        scored,
    };

    let store_target = target
        .as_ref()
        .zip(services)
        .map(|(target, services)| (target.task_id().to_owned(), services));

    tauri::async_runtime::spawn(async move {
        run_scoring_job(run, scorer, results, store_target, token).await;
        app.state::<Jobs>().finish(&job);
    });

    Ok(Some(id))
}

async fn run_scoring_job(
    run: Run,
    scorer: Client,
    results: Channel<ComparisonScore>,
    store_target: Option<(String, std::sync::Arc<GraphqlClient>)>,
    token: CancellationToken,
) {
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
            results.send(unit.into()).map_err(|e| e.to_string())
        },
    )
    .await;

    if let Err(error) = result {
        if !matches!(error, RunError::Scorer(ScoreStop::Cancelled)) && !token.is_cancelled() {
            tracing::warn!(%error, "comparison scoring stopped");
        }
    }
}

fn scorer() -> Result<Client, String> {
    let data_dir = vertebrae_installer::data_dir().map_err(|e| e.to_string())?;
    let program = crate::install::resolve_sidecar_path(SCORER_BIN).map_err(|e| e.message)?;

    Ok(Client::new(data_dir, program, Priority::Interactive))
}

#[tauri::command]
#[specta::specta]
pub async fn stop_comparison_scoring(app: AppHandle, id: String) {
    app.state::<Jobs>().cancel(&id);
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
