//! Scores the snapshot Changes displays, in process, through the shared
//! worktree-changes crate: it cuts and routes the units, reuses the
//! ticket's `code-scores` artifact by key, and replaces it once a run is
//! complete. Each caller owns its job and channel.
use crate::commands::{require_active_ticket, AppState, ReviewStoryPr};
use crate::install::SCORER_BIN;
use crate::vertebrae_model::VertebraeModel;
use serde::Deserialize;
use std::{collections::HashMap, path::PathBuf, sync::Mutex};
use tauri::{ipc::Channel, AppHandle, Manager};
use tokio_util::sync::CancellationToken;
use vertebrae_code_scoring::{scorer::Client, wire::Priority, Scores, Signal};
use vertebrae_worktree_changes::{
    comparison::{ComparisonSnapshot, WorktreeChange},
    scores::{self, PullRequest, Run, RunOutcome, Scored, Store, UnitScore},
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
        self.entries().remove(id);
    }
}

/// The ticket whose artifact keeps a comparison's scores.
#[derive(Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScoreTarget {
    /// Whatever snapshot is shown.
    Ticket { ticket_id: String },
    /// The shown snapshot is `pr`'s published base and head.
    PullRequest {
        ticket_id: String,
        pr: ReviewStoryPr,
    },
}

impl ScoreTarget {
    fn ticket_id(&self) -> &str {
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
    /// The review signals `scores` fire, strongest first.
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

/// The target ticket's title for hunk prompts (validating it is a ticket
/// of the active project) and what its artifact will record.
async fn ticket(state: &AppState, target: &ScoreTarget) -> Result<String, String> {
    let services = state.services.read().await;
    let service = services.as_ref().ok_or("No project selected")?;
    let clients = state.sacrum_client.read().await;
    let client = clients.as_ref().ok_or("No project selected")?;
    let ticket = require_active_ticket(
        service,
        client.project_id(),
        target.ticket_id(),
        "Code scores",
    )
    .await
    .map_err(|e| e.message)?;
    Ok(ticket.title)
}

async fn previous(state: &AppState, ticket: &str) -> Option<scores::Document> {
    let services = state.services.read().await;
    let artifacts = services.as_ref()?.artifacts();
    Store { artifacts, ticket }
        .load()
        .await
        .inspect_err(|error| tracing::warn!(%error, %ticket, "Could not load code scores"))
        .ok()?
}

async fn save(state: &AppState, ticket: &str, document: &scores::Document) -> Result<(), String> {
    let services = state.services.read().await;
    let service = services.as_ref().ok_or("No project selected")?;
    Store {
        artifacts: service.artifacts(),
        ticket,
    }
    .save(document)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub async fn start_comparison_scoring(
    app: AppHandle,
    worktree_path: String,
    comparison: ComparisonSnapshot,
    files: Vec<WorktreeChange>,
    results: Channel<ComparisonScore>,
    target: Option<ScoreTarget>,
) -> Result<Option<String>, String> {
    // The scorer resolves the model itself; this only skips the run when
    // no model is installed.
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
    // Hunk prompts carry the ticket's title, never the PR's.
    let title = match &target {
        Some(target) => ticket(&app.state::<AppState>(), target).await?,
        None => String::new(),
    };
    let id = uuid::Uuid::new_v4().to_string();
    let token = app.state::<Jobs>().register(&id);
    let job = id.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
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
        app.state::<Jobs>()
            .run(&job, token, async {
                let ticket = target.as_ref().map(ScoreTarget::ticket_id);
                let previous = match ticket {
                    Some(ticket) => previous(&state, ticket).await,
                    None => None,
                };
                let outcome = scores::score(
                    run,
                    previous.as_ref(),
                    |job| scorer.try_score(job),
                    |unit| results.send(unit.into()).map_err(|e| e.to_string()),
                )
                .await
                .map_err(|error| error.to_string())?;
                let Some(ticket) = ticket else {
                    return Ok(());
                };
                match outcome {
                    RunOutcome::Complete(document) => save(&state, ticket, &document).await,
                    RunOutcome::Incomplete(_) => Err(
                        "Code scoring was incomplete; keeping the previous score artifact".into(),
                    ),
                }
            })
            .await;
    });
    Ok(Some(id))
}

/// A client of the `vtb-scorer` bundled with this GUI, so the wire it speaks
/// always matches; it starts the scorer when none is listening.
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
