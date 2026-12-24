use super::*;

// ============================================================================
// Execution Commands
// ============================================================================

/// Get all step executions for a task
///
/// Returns a chronological list of all step executions for the given task.
/// This shows how the task has progressed through workflow steps over time.
#[tauri::command]
#[specta::specta]
pub async fn get_task_executions(
    state: State<'_, AppState>,
    task_id: vertebrae_core::TaskId,
    scope: Option<crate::events::ProjectScope>,
) -> Result<Vec<StepExecution>, CommandError> {
    log::info!("get_task_executions called for task: {}", task_id);
    let service = state.read_services(scope.as_ref()).await?;

    match service.list_executions_for_task(task_id).await {
        Ok(executions) => {
            log::info!(
                "get_task_executions returned {} executions",
                executions.len()
            );
            Ok(executions)
        }
        Err(e) => {
            log::error!("get_task_executions error: {:?}", e);
            Err(e.into())
        }
    }
}

/// Fetch a single step execution by ID with full detail.
///
/// Returns the full StepExecution struct (including prompt, output, context,
/// transition_result, model, tokens, cost, duration_ms, handoff, session_id)
/// or `None` when no execution matches the given ID.
#[tauri::command]
#[specta::specta]
pub async fn get_execution(
    state: State<'_, AppState>,
    execution_id: vertebrae_core::StepExecutionId,
    scope: Option<crate::events::ProjectScope>,
) -> Result<Option<StepExecution>, CommandError> {
    log::info!("get_execution called for execution: {}", execution_id);
    let service = state.read_services(scope.as_ref()).await?;

    match service.get_execution(execution_id).await {
        Ok(execution) => {
            log::info!(
                "get_execution returned {}",
                if execution.is_some() { "Some" } else { "None" }
            );
            Ok(execution)
        }
        Err(e) => {
            log::error!("get_execution error: {:?}", e);
            Err(e.into())
        }
    }
}

/// Get all session logs for a step execution
///
/// Returns a chronological list of all session logs for the given execution.
/// This shows the content recorded during the step execution.
#[tauri::command]
#[specta::specta]
pub async fn get_execution_logs(
    state: State<'_, AppState>,
    execution_id: vertebrae_core::StepExecutionId,
    scope: Option<crate::events::ProjectScope>,
) -> Result<Vec<SessionLog>, CommandError> {
    log::info!("get_execution_logs called for execution: {}", execution_id);
    let service = state.read_services(scope.as_ref()).await?;

    match service.list_logs_for_execution(execution_id).await {
        Ok(logs) => {
            log::info!("get_execution_logs returned {} logs", logs.len());
            Ok(logs)
        }
        Err(e) => {
            log::error!("get_execution_logs error: {:?}", e);
            Err(e.into())
        }
    }
}

/// Get the active TaskRun for a task, if one is currently active.
#[tauri::command]
#[specta::specta]
pub async fn get_active_run(
    state: State<'_, AppState>,
    task_id: vertebrae_core::TaskId,
) -> Result<Option<TaskRun>, CommandError> {
    log::info!("get_active_run called for task: {}", task_id);
    let service_guard = state.services.read().await;
    let service = service_guard
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;

    Ok(service.active_run(task_id).await?)
}

/// List durable TaskRuns for a task.
#[tauri::command]
#[specta::specta]
pub async fn get_task_runs(
    state: State<'_, AppState>,
    task_id: vertebrae_core::TaskId,
    scope: Option<crate::events::ProjectScope>,
) -> Result<Vec<TaskRun>, CommandError> {
    log::info!("get_task_runs called for task: {}", task_id);
    let service = state.read_services(scope.as_ref()).await?;

    Ok(service.task_runs(task_id).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn get_task_subtree_execution_summary(
    state: State<'_, AppState>,
    task_id: vertebrae_core::TaskId,
    scope: Option<crate::events::ProjectScope>,
) -> Result<TaskSubtreeExecutionSummary, CommandError> {
    let service = state.read_services(scope.as_ref()).await?;

    Ok(service.task_subtree_execution_summary(task_id).await?)
}

/// Page through the current project's run history in one request.
///
/// `limit` defaults to Sacrum's page size. Without `include_completed`, runs
/// of completed tasks and runs that finished completed or stopped are left
/// out; `hidden_completed_count` counts only the finished runs of open tasks.
#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_arguments,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub async fn get_task_run_history(
    state: State<'_, AppState>,
    include_completed: bool,
    search: Option<String>,
    after: Option<TaskRunHistoryCursor>,
    limit: Option<u32>,
    scope: crate::events::ProjectScope,
) -> Result<TaskRunHistoryPage, CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    let page = service
        .task_run_history(vertebrae_core::TaskRunHistoryQuery {
            after,
            limit: limit.map(|limit| limit as usize),
            include_completed,
            search,
        })
        .await?;
    Ok(page)
}

#[tauri::command]
#[specta::specta]
pub async fn get_run_log_page(
    state: State<'_, AppState>,
    run: vertebrae_core::TaskRunId,
    before: Option<String>,
    scope: Option<crate::events::ProjectScope>,
) -> Result<vertebrae_core::execution_service::RunLogPage, CommandError> {
    let service = state.read_services(scope.as_ref()).await?;
    Ok(service.run_log_page(run, before).await?)
}

/// Get the trace for a single TaskRun.
///
/// `root_task_run_id` is a legacy parameter name; Sacrum accepts any TaskRun
/// id and returns that run's scoped trace.
#[tauri::command]
#[specta::specta]
pub async fn get_task_run_trace(
    state: State<'_, AppState>,
    root_task_run_id: vertebrae_core::TaskRunId,
    scope: Option<crate::events::ProjectScope>,
) -> Result<TaskRunTrace, CommandError> {
    log::info!(
        "get_task_run_trace called for task run: {}",
        root_task_run_id
    );
    let service = state.read_services(scope.as_ref()).await?;

    Ok(service.task_run_trace(root_task_run_id).await?)
}

/// Read the draft of a waiting human_input gate. `None` when the gate is not
/// draftable, which Sacrum decides from its `output_schema`.
#[tauri::command]
#[specta::specta]
pub async fn get_human_input_draft(
    state: State<'_, AppState>,
    execution_id: vertebrae_core::StepExecutionId,
) -> Result<Option<crate::local_chat::gate::GateDraft>, CommandError> {
    let service_guard = state.services.read().await;
    let service = service_guard
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;
    match service.human_input_draft(execution_id).await {
        Ok(draft) => Ok(Some(draft.into())),
        Err(vertebrae_core::ServiceError::HumanInputRejected(
            vertebrae_core::HumanInputRejection::NotDraftable { .. },
        )) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Merge answers into a waiting gate's draft; a null value clears a field.
#[tauri::command]
#[specta::specta]
pub async fn set_human_input_draft(
    state: State<'_, AppState>,
    execution_id: vertebrae_core::StepExecutionId,
    values: serde_json::Value,
) -> Result<crate::local_chat::gate::GateDraft, CommandError> {
    let serde_json::Value::Object(values) = values else {
        return Err(CommandError {
            message: "Draft values must be a JSON object".to_string(),
        });
    };
    let service_guard = state.services.read().await;
    let service = service_guard
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;
    let draft = service.set_human_input_draft(execution_id, values).await?;
    Ok(draft.into())
}

/// Resolve a waiting gate from its complete draft.
#[tauri::command]
#[specta::specta]
pub async fn submit_human_input_draft(
    state: State<'_, AppState>,
    execution_id: vertebrae_core::StepExecutionId,
) -> Result<crate::local_chat::gate::GateDraft, CommandError> {
    let service_guard = state.services.read().await;
    let service = service_guard
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;
    let draft = service.submit_human_input_draft(execution_id).await?;
    Ok(draft.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support::{
        build_app_with_services, build_app_without_services, create_task_with_workflow,
    };
    use tauri::Manager;

    // ========================================================================
    // Execution tests
    // ========================================================================

    #[tokio::test]
    async fn execution_queries_handle_empty_and_missing_project() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        assert!(
            get_task_executions(state.clone(), vertebrae_core::TaskId::fixture("t"), None)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(get_execution_logs(
            state.clone(),
            vertebrae_core::StepExecutionId::fixture("e"),
            None
        )
        .await
        .unwrap()
        .is_empty());
        assert!(get_execution(
            state,
            vertebrae_core::StepExecutionId::fixture("missing"),
            None,
        )
        .await
        .unwrap()
        .is_none());

        let no_proj = build_app_without_services();
        let state: tauri::State<'_, AppState> = no_proj.state();
        assert!(
            get_task_executions(state.clone(), vertebrae_core::TaskId::nil(), None)
                .await
                .is_err()
        );
        assert!(
            get_execution_logs(state.clone(), vertebrae_core::StepExecutionId::nil(), None)
                .await
                .is_err()
        );
        assert!(
            get_execution(state, vertebrae_core::StepExecutionId::nil(), None)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn get_execution_returns_full_field_set() {
        let app = build_app_with_services();
        let task_id = create_task_with_workflow(&app).await;
        let state: tauri::State<'_, AppState> = app.state();

        let run = run_workflow(state.clone(), task_id.clone(), None)
            .await
            .expect("run workflow succeeds");
        let exec_id = run
            .latest_step_execution_id
            .expect("workflow creates a step execution");

        let fetched = get_execution(state, exec_id, None)
            .await
            .unwrap()
            .expect("execution found");
        assert_eq!(fetched.id, Some(exec_id));
        assert_eq!(fetched.task_id.to_string(), task_id);
        let Some(vertebrae_core::StepConfig::LlmInference(config)) = &fetched.config else {
            panic!("expected llm_inference config");
        };
        assert_eq!(config.prompt.as_deref(), Some("mock prompt"));
        assert_eq!(fetched.output.as_deref(), Some("mock output"));
        assert_eq!(fetched.context.as_deref(), Some(r#"{"mock":"context"}"#));
        assert_eq!(fetched.transition_result.as_deref(), Some("mock_next_step"));
        assert_eq!(fetched.model_used.as_deref(), Some("claude-opus-4"));
        assert_eq!(fetched.model_provider.as_deref(), Some("anthropic"));
        assert_eq!(fetched.session_id.as_deref(), Some("mock-session-id"));
        let usage = fetched.token_usage.as_ref().expect("token usage");
        assert_eq!(usage.input_tokens, 123);
        assert_eq!(usage.output_tokens, 45);
        assert_eq!(fetched.cost_usd, Some(0.001));
        assert_eq!(fetched.duration_ms, Some(250));
        assert_eq!(
            fetched.handoff.as_deref(),
            Some(r#"{"to":"mock_next_step"}"#)
        );
    }

    #[tokio::test]
    async fn active_run_and_history_commands_return_task_runs() {
        let app = build_app_with_services();
        let task_id = create_task_with_workflow(&app).await;
        let typed_task_id: vertebrae_core::TaskId = task_id.parse().unwrap();
        let state: tauri::State<'_, AppState> = app.state();

        assert!(get_active_run(state.clone(), typed_task_id)
            .await
            .expect("active run command succeeds before run")
            .is_none());

        let run = run_workflow(state.clone(), task_id, None)
            .await
            .expect("run workflow succeeds");
        let active = get_active_run(state.clone(), typed_task_id)
            .await
            .expect("active run command succeeds")
            .expect("active run exists");
        let history = get_task_runs(state, typed_task_id, None)
            .await
            .expect("task run history command succeeds");

        assert_eq!(active.id, run.id);
        assert_eq!(active.task_id, typed_task_id);
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, run.id);
    }

    #[tokio::test]
    async fn task_run_trace_serializes_runs_and_step_execution_links() {
        let app = build_app_with_services();
        let task_id = create_task_with_workflow(&app).await;
        let state: tauri::State<'_, AppState> = app.state();

        let run = run_workflow(state.clone(), task_id, None)
            .await
            .expect("run workflow succeeds");
        let trace = get_task_run_trace(state, run.id, None)
            .await
            .expect("trace command succeeds");

        assert_eq!(trace.root_task_run_id, run.id);
        assert_eq!(trace.task_runs.len(), 1);
        assert_eq!(trace.task_runs[0].id, run.id);
        assert_eq!(trace.step_executions.len(), 1);
        assert_eq!(trace.step_executions[0].task_run_id, Some(run.id));

        let value = serde_json::to_value(&trace).expect("serialize trace");
        assert_eq!(value["root_task_run_id"], run.id.to_string());
        assert!(value.get("rootTaskRunId").is_none());
        assert_eq!(value["task_runs"][0]["id"], run.id.to_string());
        assert_eq!(
            value["step_executions"][0]["task_run_id"],
            run.id.to_string()
        );
    }

    #[tokio::test]
    async fn subtree_execution_summary_command_returns_counts_and_latest_run() {
        let app = build_app_with_services();
        let task_id = create_task_with_workflow(&app).await;
        let typed_task_id: vertebrae_core::TaskId = task_id.parse().unwrap();
        let state: tauri::State<'_, AppState> = app.state();

        let empty = get_task_subtree_execution_summary(state.clone(), typed_task_id, None)
            .await
            .expect("empty summary succeeds");
        assert_eq!(empty.total_runs, 0);
        assert_eq!(empty.total_executions, 0);
        assert!(empty.latest_run.is_none());

        let run = run_workflow(state.clone(), task_id, None)
            .await
            .expect("run workflow succeeds");
        let populated = get_task_subtree_execution_summary(state, typed_task_id, None)
            .await
            .expect("populated summary succeeds");

        assert_eq!(populated.total_runs, 1);
        assert_eq!(populated.total_executions, 1);
        assert_eq!(
            populated.latest_run,
            Some(vertebrae_core::TaskSubtreeRunTarget {
                task_id: typed_task_id,
                task_run_id: run.id,
            })
        );
    }
}
