//! Comparison scoring RPC handlers for `local-server`.
//!
//! Resolves target tickets strictly against the daemon's active Sacrum
//! client (never `app-state.json`), runs scoring jobs via
//! `vertebrae_review_engine::comparison_scoring`, streams score results over
//! the multiplexed WebSocket broadcast channel, and tracks cancellation tokens
//! inside `LocalServerState::comparison_scoring_jobs`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use vertebrae_code_scoring::pinned;
use vertebrae_installer::{SCORER_BIN, bin_dir_in, data_dir};
use vertebrae_review_engine::comparison_scoring::{
    ComparisonScore, ScoreTarget, run_scoring_job, scorer_client,
};
use vertebrae_sacrum_client::GraphqlClient;
use vertebrae_worktree_changes::{
    comparison::{ComparisonSnapshot, WorktreeChange},
    scores::{PullRequest, Run, Scored},
};

use crate::local_server::handlers::LocalServerState;
use crate::local_server::protocol::{
    ApiError, ComparisonScoreEventDto, LocalServerResult, WsEventPayload,
};

pub(super) struct StartScoringInput {
    pub worktree_path: String,
    pub comparison: ComparisonSnapshot,
    pub files: Vec<WorktreeChange>,
    pub target: Option<ScoreTarget>,
    pub job_id: Option<String>,
}

/// Resolve the target ticket against the daemon's current Sacrum project.
///
/// Exported to tests so project-switch behavior can be verified directly
/// without requiring a live `vtb-scorer` binary.
pub(crate) async fn resolve_target(
    state: &LocalServerState,
    target: &ScoreTarget,
) -> Result<(String, Arc<GraphqlClient>), ApiError> {
    let services = state.require_sacrum().await?;
    let task_id = target
        .task_id()
        .parse()
        .map_err(|e: vertebrae_core::InvalidId| ApiError::bad_request(e.to_string()))?;
    let task = services
        .get_task_without_lookups(task_id)
        .await
        .map_err(|e| ApiError::sacrum(e.to_string()))?;
    if task.project_id.as_ref().map(ToString::to_string).as_deref() != Some(services.project_id()) {
        return Err(ApiError::bad_request(
            "Code scores require a ticket in the current project.",
        ));
    }
    Ok((task.title, services))
}

fn resolve_scorer_program(data_root: &Path) -> Result<PathBuf, ApiError> {
    let installed = bin_dir_in(data_root).join(SCORER_BIN);
    if installed.is_file() {
        return Ok(installed);
    }
    if let Some(sibling) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(SCORER_BIN)))
        .filter(|path| path.is_file())
    {
        return Ok(sibling);
    }
    Err(ApiError::internal(format!(
        "Scorer binary '{SCORER_BIN}' not found at {}",
        installed.display()
    )))
}

fn build_run(input: StartScoringInput, title: String) -> Run {
    let scored = Scored::new(
        &input.comparison,
        input
            .target
            .as_ref()
            .and_then(ScoreTarget::pr)
            .map(PullRequest::from),
        input.worktree_path.clone(),
    );
    Run {
        root: PathBuf::from(input.worktree_path),
        comparison: input.comparison,
        files: input.files,
        title,
        scored,
    }
}

pub(super) async fn start_comparison_scoring(
    state: &LocalServerState,
    input: StartScoringInput,
) -> Result<LocalServerResult, ApiError> {
    let data_root = data_dir().map_err(|e| ApiError::internal(e.to_string()))?;
    if pinned::installed_directory(&pinned::models_root(&data_root)).is_none() {
        return Ok(LocalServerResult::OptionalString(None));
    }

    let program = resolve_scorer_program(&data_root)?;
    let scorer = scorer_client(program).map_err(ApiError::internal)?;

    if let Some(pr) = input.target.as_ref().and_then(ScoreTarget::pr) {
        pr.validate()
            .map_err(|e| ApiError::bad_request(e.message))?;
    }

    let (title, services) = match &input.target {
        Some(target) => {
            let (title, services) = resolve_target(state, target).await?;
            (title, Some(services))
        }
        None => (String::new(), None),
    };

    let id = input
        .job_id
        .clone()
        .filter(|raw| !raw.trim().is_empty())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let token = state.comparison_scoring_jobs.register(&id);
    let job_id = id.clone();

    let store_target = input
        .target
        .as_ref()
        .zip(services)
        .map(|(target, services)| (target.task_id().to_owned(), services));
    let run = build_run(input, title);

    let jobs_for_task = Arc::clone(&state.comparison_scoring_jobs);
    let emit_tx = state.review_event_tx.clone();
    let emit_job_id = id.clone();
    tokio::spawn(async move {
        run_scoring_job(
            run,
            scorer,
            move |score: ComparisonScore| {
                let _ = emit_tx.send(WsEventPayload::ComparisonScore(ComparisonScoreEventDto {
                    job_id: emit_job_id.clone(),
                    score: score.into(),
                }));
                Ok(())
            },
            store_target,
            token,
        )
        .await;
        jobs_for_task.finish(&job_id);
    });

    Ok(LocalServerResult::OptionalString(Some(id)))
}

pub(super) fn stop_comparison_scoring(state: &LocalServerState, id: &str) -> LocalServerResult {
    state.comparison_scoring_jobs.cancel(id);
    LocalServerResult::Unit
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{LocalHost, WorkflowHostState};
    use crate::local_server::auth::LocalServerConfig;
    use crate::local_server::handlers::projects::set_current_project;
    use tokio::sync::watch;
    use vertebrae_chat_runtime::{LocalChatSessionManager, PathAuthorizer};
    use vertebrae_sacrum_client::SacrumConfig;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn resolve_target_uses_daemon_switched_project_not_app_state() {
        let server = MockServer::start().await;
        let project_a = uuid::Uuid::new_v4().to_string();
        let project_b = uuid::Uuid::new_v4().to_string();
        let task_id = uuid::Uuid::new_v4().to_string();
        let task_id_clone = task_id.clone();
        let project_b_clone = project_b.clone();

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(move |_req: &wiremock::Request| {
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "data": {
                        "task": {
                            "id": task_id_clone,
                            "project_id": project_b_clone,
                            "number": 1,
                            "key": "B-1",
                            "title": "Project B Task",
                            "description": null,
                            "level": "ticket",
                            "priority": "medium",
                            "tags": [],
                            "workflow_id": null,
                            "current_step_id": null,
                            "run_controls": null,
                            "rejection_reason": null,
                            "archived": false,
                            "worktree": null,
                            "parent_id": null,
                            "started_at": null,
                            "completed_at": null,
                            "inserted_at": "2026-01-01T00:00:00Z",
                            "updated_at": "2026-01-01T00:00:00Z",
                            "sections": [],
                            "code_refs": []
                        }
                    }
                }))
            })
            .mount(&server)
            .await;

        let manager = Arc::new(LocalChatSessionManager::with_harnesses(Vec::new()));
        let local_host = Arc::new(LocalHost::with_manager(manager));
        let (_wf_tx, wf_rx) = watch::channel(WorkflowHostState::Unenrolled);
        let client_a = Arc::new(GraphqlClient::new(SacrumConfig::new(
            server.uri(),
            "tok".to_string(),
            project_a.clone(),
        )));
        let state = LocalServerState::new(
            LocalServerConfig::new(),
            local_host,
            wf_rx,
            PathAuthorizer::with_roots(Vec::new()),
        )
        .with_sacrum_client(client_a)
        .await;

        let target = ScoreTarget::Ticket { ticket_id: task_id };

        // While daemon active project is A, a task owned by B is rejected.
        let err = resolve_target(&state, &target)
            .await
            .err()
            .expect("task from project B must be rejected while project A is active");
        assert!(err.message.contains("current project"));

        // Switch daemon active project to B via the same handler the RPC uses.
        set_current_project(&state, &project_b)
            .await
            .expect("switch to project B");

        // Now resolve_target succeeds against project B without touching app-state.json.
        let (title, resolved_client) = resolve_target(&state, &target)
            .await
            .expect("task from project B must resolve after switch");
        assert_eq!(title, "Project B Task");
        assert_eq!(resolved_client.project_id(), project_b);
    }
}
