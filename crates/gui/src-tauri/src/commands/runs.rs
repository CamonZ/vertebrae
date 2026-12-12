use super::*;
use vertebrae_sacrum_client::GraphqlClient;

// ============================================================================
// Workflow Execution Commands
// ============================================================================

async fn run_workflow_inner(
    service: &GraphqlClient,
    task_id: &str,
    max_concurrency: Option<i32>,
) -> Result<TaskRun, CommandError> {
    let run = service
        .run_workflow(crate::commands::parse_id(task_id)?, max_concurrency)
        .await?;
    Ok(run)
}

async fn stop_run_inner(
    service: &GraphqlClient,
    target: StopRunTarget,
) -> Result<Option<TaskRun>, CommandError> {
    let stopped = service.stop_run(target).await?;
    Ok(stopped)
}

/// Start or schedule a durable TaskRun workflow via Sacrum.
#[tauri::command]
#[specta::specta]
pub async fn run_workflow(
    state: State<'_, AppState>,
    task_id: String,
    max_concurrency: Option<i32>,
) -> Result<TaskRun, CommandError> {
    log::info!(
        "run_workflow called for task: {}, max_concurrency: {:?}",
        task_id,
        max_concurrency
    );

    let service_guard = state.services.read().await;
    let service = service_guard
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;

    let run = run_workflow_inner(service, &task_id, max_concurrency).await?;

    log::info!("TaskRun started for task: {}, run: {}", task_id, run.id);
    Ok(run)
}

/// Orchestrate a task through its entire workflow via the TaskRun path.
///
/// Compatibility shim for existing frontend call sites. New code should call
/// `run_workflow`, which returns the durable TaskRun.
#[tauri::command]
#[specta::specta]
pub async fn orchestrate_task(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<(), CommandError> {
    log::info!("orchestrate_task called for task: {}", task_id);

    let service_guard = state.services.read().await;
    let service = service_guard
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;

    let run = run_workflow_inner(service, &task_id, None).await?;

    log::info!(
        "Workflow orchestration started for task: {}, run: {}",
        task_id,
        run.id
    );
    Ok(())
}

/// Stop a durable TaskRun by explicit run ID or by active task ID.
///
/// If both IDs are provided, `task_run_id` takes precedence.
#[tauri::command]
#[specta::specta]
pub async fn stop_run(
    state: State<'_, AppState>,
    request: StopRunRequest,
) -> Result<Option<TaskRun>, CommandError> {
    let service_guard = state.services.read().await;
    let service = service_guard
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;

    let task_run_id = request.task_run_id.filter(|id| !id.trim().is_empty());
    let task_id = request.task_id.filter(|id| !id.trim().is_empty());
    let target = match (task_run_id, task_id) {
        (Some(task_run_id), _) => {
            StopRunTarget::TaskRunId(crate::commands::parse_id(&task_run_id)?)
        }
        (None, Some(task_id)) => StopRunTarget::TaskId(crate::commands::parse_id(&task_id)?),
        (None, None) => {
            return Err(CommandError {
                message: "stop_run requires either task_run_id or task_id".to_string(),
            });
        }
    };

    let stopped = stop_run_inner(service, target).await?;

    if let Some(run) = stopped.as_ref() {
        log::info!("TaskRun stop requested for run: {}", run.id);
    } else {
        log::info!("TaskRun stop requested but no active run matched");
    }

    Ok(stopped)
}

/// Stop the running TaskRun for a task via Sacrum.
///
/// Idempotent: if no orchestrator is running for the task, the call still
/// resolves successfully. The daemon receives the corresponding cancel_step
/// event and terminates any in-flight child process.
#[tauri::command]
#[specta::specta]
pub async fn stop_orchestrator(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<(), CommandError> {
    let service_guard = state.services.read().await;
    let service = service_guard
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;

    stop_run_inner(
        service,
        StopRunTarget::TaskId(crate::commands::parse_id(&task_id.clone())?),
    )
    .await?;

    log::info!("Workflow TaskRun stop requested for task: {}", task_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support::{
        assert_no_project_error, build_app_with_services, build_app_without_services,
        create_task_with_workflow,
    };
    use tauri::Manager;

    #[tokio::test]
    async fn task_run_commands_no_project_return_errors() {
        let app = build_app_without_services();
        let state: tauri::State<'_, AppState> = app.state();

        assert_no_project_error(get_active_run(state.clone(), vertebrae_core::TaskId::nil()).await);
        assert_no_project_error(
            get_task_runs(state.clone(), vertebrae_core::TaskId::nil(), None).await,
        );
        assert_no_project_error(
            get_task_run_trace(state.clone(), vertebrae_core::TaskRunId::nil(), None).await,
        );
        assert_no_project_error(run_workflow(state.clone(), "task-1".to_string(), None).await);
        assert_no_project_error(
            stop_run(
                state,
                StopRunRequest {
                    task_run_id: Some("run-1".to_string()),
                    task_id: None,
                },
            )
            .await,
        );
    }

    #[tokio::test]
    async fn run_workflow_returns_task_run_serialized_with_snake_case_fields() {
        let app = build_app_with_services();
        let task_id = create_task_with_workflow(&app).await;
        let state: tauri::State<'_, AppState> = app.state();

        let run = run_workflow(state, task_id.clone(), None)
            .await
            .expect("run workflow succeeds");

        assert_eq!(run.task_id.to_string(), task_id);
        assert_eq!(run.project_id, vertebrae_core::Id::fixture("mock-project"));
        assert_eq!(run.status, vertebrae_core::TaskRunStatus::Executing);
        assert!(run.started_at.is_some());
        assert!(run.latest_step_execution_id.is_some());

        let value = serde_json::to_value(&run).expect("serialize task run");
        assert_eq!(value["task_id"].as_str(), Some(task_id.as_str()));
        assert_eq!(
            value["project_id"],
            vertebrae_core::fixture_id("mock-project")
        );
        assert_eq!(value["status"].as_str(), Some("executing"));
        assert!(value.get("taskId").is_none());
        assert!(value.get("projectId").is_none());
        assert!(value["latest_step_execution_id"].as_str().is_some());
    }

    #[tokio::test]
    async fn run_workflow_passes_and_returns_max_concurrency() {
        let app = build_app_with_services();
        let task_id = create_task_with_workflow(&app).await;
        let state: tauri::State<'_, AppState> = app.state();

        let run = run_workflow(state, task_id, Some(3))
            .await
            .expect("run workflow succeeds");

        assert_eq!(run.max_concurrency, Some(3));
    }

    #[tokio::test]
    async fn stop_run_by_task_run_id_returns_serialized_task_run() {
        let app = build_app_with_services();
        let task_id = create_task_with_workflow(&app).await;
        let state: tauri::State<'_, AppState> = app.state();

        let run = run_workflow(state.clone(), task_id, None)
            .await
            .expect("run workflow succeeds");
        let stopped = stop_run(
            state,
            StopRunRequest {
                task_run_id: Some(run.id.clone().to_string()),
                task_id: None,
            },
        )
        .await
        .expect("stop run command succeeds")
        .expect("stopped run returned");

        assert_eq!(stopped.id, run.id);
        assert_eq!(stopped.status, vertebrae_core::TaskRunStatus::Stopping);
        assert!(stopped.stop_requested_at.is_some());

        let value = serde_json::to_value(&stopped).expect("serialize stopped run");
        assert_eq!(value["id"], run.id.to_string());
        assert_eq!(value["status"].as_str(), Some("stopping"));
        assert!(value["stop_requested_at"].as_str().is_some());
        assert!(value.get("stopRequestedAt").is_none());
    }

    #[tokio::test]
    async fn stop_run_by_task_id_returns_active_task_run() {
        let app = build_app_with_services();
        let task_id = create_task_with_workflow(&app).await;
        let state: tauri::State<'_, AppState> = app.state();

        let run = run_workflow(state.clone(), task_id.clone(), None)
            .await
            .expect("run workflow succeeds");
        let stopped = stop_run(
            state,
            StopRunRequest {
                task_run_id: None,
                task_id: Some(task_id.clone()),
            },
        )
        .await
        .expect("stop run command succeeds")
        .expect("stopped run returned");

        assert_eq!(stopped.id, run.id);
        assert_eq!(stopped.task_id.to_string(), task_id);
        assert_eq!(stopped.status, vertebrae_core::TaskRunStatus::Stopping);
    }

    #[tokio::test]
    async fn orchestrate_task_compatibility_starts_task_run() {
        let app = build_app_with_services();
        let task_id = create_task_with_workflow(&app).await;
        let state: tauri::State<'_, AppState> = app.state();

        orchestrate_task(state.clone(), task_id.clone())
            .await
            .expect("compat orchestration command succeeds");
        let history = get_task_runs(state, task_id.parse().unwrap(), None)
            .await
            .expect("task run history command succeeds");

        assert_eq!(history.len(), 1);
        assert_eq!(history[0].task_id.to_string(), task_id);
        assert_eq!(history[0].status, vertebrae_core::TaskRunStatus::Executing);
    }

    #[tokio::test]
    async fn stop_orchestrator_no_project_returns_error() {
        let app = build_app_without_services();
        let state: tauri::State<'_, AppState> = app.state();
        let result = stop_orchestrator(state, vertebrae_core::fixture_id("task-1")).await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(err.message.contains("No project selected"));
    }

    #[tokio::test]
    async fn stop_orchestrator_succeeds() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        let result = stop_orchestrator(state, vertebrae_core::fixture_id("task-1")).await;
        assert!(result.is_ok(), "expected ok, got {:?}", result.err());
    }
}
