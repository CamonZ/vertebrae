//! Thin Tauri command wrappers over `vertebrae_review_engine::comparison_scoring`.

use crate::commands::{require_active_task, AppState};
use crate::install::SCORER_BIN;
use crate::vertebrae_model::VertebraeModel;
use std::path::PathBuf;
use tauri::{ipc::Channel, AppHandle, Manager};
use vertebrae_sacrum_client::GraphqlClient;
use vertebrae_worktree_changes::{
    comparison::{ComparisonSnapshot, WorktreeChange},
    scores::{PullRequest, Run, Scored},
};

pub use vertebrae_review_engine::comparison_scoring::{
    run_scoring_job, scorer_client, ComparisonScore, Jobs, ScoreTarget,
};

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

    let program = crate::install::resolve_sidecar_path(SCORER_BIN).map_err(|e| e.message)?;
    let scorer = scorer_client(program)?;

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
        run_scoring_job(
            run,
            scorer,
            move |score| results.send(score).map_err(|e| e.to_string()),
            store_target,
            token,
        )
        .await;
        app.state::<Jobs>().finish(&job);
    });

    Ok(Some(id))
}

#[tauri::command]
#[specta::specta]
pub async fn stop_comparison_scoring(app: AppHandle, id: String) {
    app.state::<Jobs>().cancel(&id);
}
