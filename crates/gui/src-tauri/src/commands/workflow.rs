use super::*;

// ============================================================================
// Workflow Commands
// ============================================================================

/// List all workflows
///
/// Returns a list of all workflows in the database.
#[tauri::command]
#[specta::specta]
pub async fn list_workflows(
    state: State<'_, AppState>,
    scope: Option<crate::events::ProjectScope>,
) -> Result<Vec<Workflow>, CommandError> {
    log::info!("list_workflows called");
    let service = state.read_services(scope.as_ref()).await?;

    match service.list_workflows_full().await {
        Ok(workflows_full) => {
            log::info!("list_workflows returned {} workflows", workflows_full.len());
            Ok(workflows_full)
        }
        Err(e) => {
            log::error!("list_workflows error: {:?}", e);
            Err(e.into())
        }
    }
}

/// Get a single workflow by ID
///
/// Returns the full workflow details including steps.
#[tauri::command]
#[specta::specta]
pub async fn get_workflow(
    state: State<'_, AppState>,
    id: String,
) -> Result<Workflow, CommandError> {
    let service_guard = state.services.read().await;
    let service = service_guard
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;

    let workflow = service
        .get_workflow(crate::commands::parse_id(&id)?)
        .await?;

    Ok(workflow)
}

/// List all workflow transitions
///
/// Returns all defined transitions between workflows, including workflow names
/// from the same workflow fetch.
#[tauri::command]
#[specta::specta]
pub async fn list_workflow_transitions(
    state: State<'_, AppState>,
    scope: Option<crate::events::ProjectScope>,
) -> Result<Vec<crate::types::WorkflowTransitionDetails>, CommandError> {
    log::info!("list_workflow_transitions called");
    let service = state.read_services(scope.as_ref()).await?;

    // Get all transitions and workflow names from one workflow list response.
    let (transitions, workflow_names) = service.list_workflow_transitions_with_names(None).await?;

    // Convert to GUI type with workflow names
    let result: Vec<crate::types::WorkflowTransitionDetails> = transitions
        .into_iter()
        .map(|t| {
            let from_id = &t.from_workflow;
            let to_id = &t.to_workflow;
            crate::types::WorkflowTransitionDetails {
                id: t.id.map(|id| id.to_string()),
                from_workflow_id: from_id.clone().to_string(),
                from_workflow_name: workflow_names
                    .get(from_id)
                    .cloned()
                    .unwrap_or_else(|| from_id.clone().to_string()),
                to_workflow_id: to_id.clone().to_string(),
                to_workflow_name: workflow_names
                    .get(to_id)
                    .cloned()
                    .unwrap_or_else(|| to_id.clone().to_string()),
                label: t.label,
                target_step_id: t.target_step.map(|id| id.to_string()),
            }
        })
        .collect();

    log::info!(
        "list_workflow_transitions returned {} transitions",
        result.len()
    );
    Ok(result)
}

/// Create a workflow-to-workflow transition. Sacrum broadcasts the change over the
/// project channel; clients refresh from the broadcast rather than this command.
#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_arguments,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub async fn create_workflow_transition(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    from_workflow_id: String,
    to_workflow_id: String,
    label: Option<String>,
    target_step_id: Option<String>,
) -> Result<(), CommandError> {
    let service = state.read_services(Some(&scope)).await?;

    service
        .create_workflow_transition(
            crate::commands::parse_id(&from_workflow_id)?,
            crate::commands::parse_id(&to_workflow_id)?,
            label.as_deref().unwrap_or(""),
            target_step_id
                .as_deref()
                .map(crate::commands::parse_id)
                .transpose()?,
        )
        .await
        .map_err(map_workflow_transition_error)?;

    Ok(())
}

/// Delete a workflow-to-workflow transition. Sacrum broadcasts the change.
#[tauri::command]
#[specta::specta]
pub async fn delete_workflow_transition(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    from_workflow_id: String,
    to_workflow_id: String,
) -> Result<(), CommandError> {
    let service = state.read_services(Some(&scope)).await?;

    service
        .delete_workflow_transition(
            crate::commands::parse_id(&from_workflow_id)?,
            crate::commands::parse_id(&to_workflow_id)?,
        )
        .await
        .map_err(map_workflow_transition_error)?;

    Ok(())
}

/// Translate Sacrum-side workflow transition errors into user-readable messages.
fn map_workflow_transition_error(err: vertebrae_core::ServiceError) -> CommandError {
    let raw = err.to_string();
    let lower = raw.to_lowercase();

    let friendly = if lower.contains("transition already exists")
        || lower.contains("has already been taken")
    {
        "A transition between these workflows already exists.".to_string()
    } else {
        raw
    };

    CommandError { message: friendly }
}

/// Update an existing workflow. Only fields that are Some will be updated.
#[tauri::command]
#[specta::specta]
pub async fn update_workflow(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    options: crate::types::UpdateWorkflowOptions,
) -> Result<(), CommandError> {
    log::info!(
        "update_workflow called for workflow_id: '{}'",
        options.workflow_id,
    );
    let workflow_id = options.workflow_id.clone();
    let service = state.read_services(Some(&scope)).await?;

    let core_options: vertebrae_core::UpdateWorkflowOptions = options.into();
    service
        .update_workflow(crate::commands::parse_id(&workflow_id)?, core_options)
        .await?;

    Ok(())
}

/// Create a workflow without steps and return its ID. Sacrum broadcasts the change.
#[tauri::command]
#[specta::specta]
pub async fn create_workflow(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    options: crate::types::CreateWorkflowOptions,
) -> Result<String, CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    let workflow_id = service.create_workflow(options.into()).await?;

    Ok(workflow_id.to_string())
}

/// Delete a workflow with its steps and transitions. Sacrum leaves the tasks
/// that were assigned to it without a workflow and broadcasts the change.
#[tauri::command]
#[specta::specta]
pub async fn delete_workflow(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    workflow_id: String,
) -> Result<(), CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    service
        .delete_workflow(crate::commands::parse_id(&workflow_id)?)
        .await?;

    Ok(())
}

/// Get a workflow with its associated tasks
///
/// Returns the workflow along with all tasks that reference this workflow.
#[tauri::command]
#[specta::specta]
pub async fn get_workflow_with_tasks(
    state: State<'_, AppState>,
    id: String,
    scope: Option<crate::events::ProjectScope>,
) -> Result<WorkflowWithTasks, CommandError> {
    let service = state.read_services(scope.as_ref()).await?;

    let bundle = service
        .get_workflow_with_tasks(crate::commands::parse_id(&id)?)
        .await?;
    Ok(WorkflowWithTasks {
        workflow: bundle.workflow,
        tasks: bundle.tasks,
    })
}

/// Get a workflow with its associated tasks including full details and relations
///
/// Returns the workflow along with all tasks that reference this workflow,
/// including full task details (sections, refs) and relations (parent, children, dependencies).
/// Uses optimized single-query database access via graph traversal.
#[tauri::command]
#[specta::specta]
pub async fn get_workflow_with_task_details(
    state: State<'_, AppState>,
    id: String,
) -> Result<WorkflowWithTasks, CommandError> {
    log::info!(
        "[get_workflow_with_task_details] Starting for workflow: {}",
        id
    );
    let start_time = std::time::Instant::now();

    let service_guard = state.services.read().await;
    let service = service_guard
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;

    // Get the workflow
    let wf_start = std::time::Instant::now();
    let workflow = service
        .get_workflow(crate::commands::parse_id(&id)?)
        .await?;
    log::info!(
        "[get_workflow_with_task_details] get_workflow took {}ms",
        wf_start.elapsed().as_millis()
    );

    // Get the workflow_id string for filtering
    let workflow_id = workflow.id.ok_or_else(|| CommandError {
        message: "Workflow has no id".to_string(),
    })?;

    // Query tasks with filter for the workflow
    let query_start = std::time::Instant::now();
    let filter = vertebrae_core::TaskFilter::new().with_workflow_id(workflow_id);
    let tasks = service.list_tasks(&filter).await?;
    log::info!(
        "[get_workflow_with_task_details] Fetched {} tasks in {}ms",
        tasks.len(),
        query_start.elapsed().as_millis()
    );

    log::info!(
        "[get_workflow_with_task_details] Total time: {}ms",
        start_time.elapsed().as_millis()
    );

    Ok(WorkflowWithTasks { workflow, tasks })
}

/// Fetch the full pipeline summary in a single GraphQL round-trip.
///
/// Returns one entry per workflow with preloaded steps (each carrying
/// `pipeline_counts`/`active_count` aggregates plus their outbound
/// transitions) and inter-workflow transitions. The Sacrum resolver runs at
/// most 4 SQL queries regardless of project size.
///
/// The frontend keeps these aggregates fresh by refetching this authoritative
/// summary after Sacrum websocket events that can change pipeline counts. It
/// does NOT issue a per-task execution query on mount.
#[tauri::command]
#[specta::specta]
pub async fn get_pipeline_summary(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
) -> Result<crate::types::PipelineSummary, CommandError> {
    log::info!("[get_pipeline_summary] Starting");
    let start_time = std::time::Instant::now();

    let client = state.read_client(Some(&scope)).await?;
    let workflows = client.get_pipeline_summary().await?;

    let summary = crate::types::PipelineSummary {
        workflows: workflows
            .into_iter()
            .map(crate::types::PipelineWorkflow::from)
            .collect(),
    };

    log::info!(
        "[get_pipeline_summary] Returned {} workflows in {}ms",
        summary.workflows.len(),
        start_time.elapsed().as_millis()
    );

    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support::build_app_with_services;
    use crate::commands::test_support::build_app_without_services;
    use tauri::Manager;

    #[tokio::test]
    async fn list_workflows_no_project_returns_error() {
        let app = build_app_without_services();
        let state: tauri::State<'_, AppState> = app.state();
        let result = list_workflows(state, None).await;
        assert!(result.is_err());
    }

    // ========================================================================
    // Workflow tests
    // ========================================================================

    #[tokio::test]
    async fn list_workflows_empty() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        let workflows = list_workflows(state, None).await.unwrap();
        assert!(workflows.is_empty());
    }

    #[tokio::test]
    async fn get_workflow_nonexistent_returns_error() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        let result = get_workflow(state, "nonexistent".to_string()).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn list_workflow_transitions_empty() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        let transitions = list_workflow_transitions(state, None).await.unwrap();
        assert!(transitions.is_empty());
    }

    #[tokio::test]
    async fn assign_workflow_to_task() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();

        // Create a workflow via the service directly
        {
            let guard = state.services.read().await;
            let svc = guard.as_ref().unwrap();
            svc.create_workflow(vertebrae_core::CreateWorkflowOptions {
                name: "Test WF".to_string(),
                description: None,
                steps: vec![],
                order: 0,
                is_default: false,
                kanban_column: None,
                factory_name: None,
            })
            .await
            .unwrap();
        }

        let task_id = create_task(
            state.clone(),
            crate::commands::test_support::test_scope(),
            "Task".to_string(),
            None,
            None,
            None,
        )
        .await
        .unwrap();

        let workflows = list_workflows(state.clone(), None).await.unwrap();
        assert_eq!(workflows.len(), 1);
        let wf_id = workflows[0].id.unwrap();

        assign_workflow(
            state.clone(),
            crate::commands::test_support::test_scope(),
            task_id.clone(),
            wf_id.to_string(),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn get_workflow_with_tasks_returns_workflow() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();

        let (wf_id, other_wf_id) = {
            let guard = state.services.read().await;
            let svc = guard.as_ref().unwrap();
            let wf_id = svc
                .create_workflow(vertebrae_core::CreateWorkflowOptions {
                    name: "WF".to_string(),
                    description: None,
                    steps: vec![],
                    order: 0,
                    is_default: false,
                    kanban_column: None,
                    factory_name: None,
                })
                .await
                .unwrap();
            let other_wf_id = svc
                .create_workflow(vertebrae_core::CreateWorkflowOptions {
                    name: "Other WF".to_string(),
                    description: None,
                    steps: vec![],
                    order: 1,
                    is_default: false,
                    kanban_column: None,
                    factory_name: None,
                })
                .await
                .unwrap();
            (wf_id, other_wf_id)
        };

        let included_task = create_task(
            state.clone(),
            crate::commands::test_support::test_scope(),
            "Included".to_string(),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let excluded_task = create_task(
            state.clone(),
            crate::commands::test_support::test_scope(),
            "Excluded".to_string(),
            None,
            None,
            None,
        )
        .await
        .unwrap();

        assign_workflow(
            state.clone(),
            crate::commands::test_support::test_scope(),
            included_task.clone(),
            wf_id.clone().to_string(),
        )
        .await
        .unwrap();
        assign_workflow(
            state.clone(),
            crate::commands::test_support::test_scope(),
            excluded_task,
            other_wf_id.to_string(),
        )
        .await
        .unwrap();

        let result = get_workflow_with_tasks(state, wf_id.to_string(), None)
            .await
            .unwrap();
        assert_eq!(
            result
                .tasks
                .iter()
                .map(|task| task.id.to_string())
                .collect::<Vec<_>>(),
            vec![included_task.clone()]
        );
    }

    #[tokio::test]
    async fn get_workflow_with_task_details_returns_details() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();

        let wf_id = {
            let guard = state.services.read().await;
            let svc = guard.as_ref().unwrap();
            svc.create_workflow(vertebrae_core::CreateWorkflowOptions {
                name: "Detail WF".to_string(),
                description: None,
                steps: vec![],
                order: 0,
                is_default: false,
                kanban_column: None,
                factory_name: None,
            })
            .await
            .unwrap()
        };

        let result = get_workflow_with_task_details(state, wf_id.to_string())
            .await
            .unwrap();
        assert!(result.tasks.is_empty());
    }

    #[tokio::test]
    async fn create_update_and_delete_workflow_through_commands() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        let scope = crate::commands::test_support::test_scope;

        let id = create_workflow(
            state.clone(),
            scope(),
            crate::types::CreateWorkflowOptions {
                name: "Review".into(),
                description: Some("Checks a change".into()),
                order: 3,
                is_default: false,
                kanban_column: Some("Review".into()),
                factory_name: Some("Delivery".into()),
            },
        )
        .await
        .unwrap();

        let created = get_workflow(state.clone(), id.clone()).await.unwrap();
        assert_eq!(created.name, "Review");
        assert_eq!(created.description.as_deref(), Some("Checks a change"));
        assert_eq!(created.order, 3);
        assert_eq!(created.kanban_column.as_deref(), Some("Review"));
        assert_eq!(created.factory_name.as_deref(), Some("Delivery"));

        update_workflow(
            state.clone(),
            scope(),
            crate::types::UpdateWorkflowOptions {
                workflow_id: id.clone(),
                name: None,
                description: None,
                clear_description: true,
                order: None,
                is_default: None,
                kanban_column: None,
                clear_kanban_column: true,
                factory_name: None,
                clear_factory_name: false,
            },
        )
        .await
        .unwrap();

        let cleared = get_workflow(state.clone(), id.clone()).await.unwrap();
        assert_eq!(cleared.description, None);
        assert_eq!(cleared.kanban_column, None);
        assert_eq!(cleared.factory_name.as_deref(), Some("Delivery"));

        delete_workflow(state.clone(), scope(), id.clone())
            .await
            .unwrap();
        assert!(list_workflows(state.clone(), None)
            .await
            .unwrap()
            .is_empty());
        assert!(get_workflow(state, id).await.is_err());
    }

    #[tokio::test]
    async fn delete_workflow_rejects_an_invalid_id() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        let result = delete_workflow(
            state,
            crate::commands::test_support::test_scope(),
            "not-a-workflow".into(),
        )
        .await;
        assert!(result.is_err());
    }

    // ========================================================================
    // list_workflows_full integration tests
    // ========================================================================

    #[tokio::test]
    async fn list_workflows_returns_full_workflow_fields() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();

        // Create a workflow with description via the service directly
        {
            let guard = state.services.read().await;
            let svc = guard.as_ref().unwrap();
            svc.create_workflow(vertebrae_core::CreateWorkflowOptions {
                name: "Full Details WF".to_string(),
                description: Some("A detailed workflow".to_string()),
                steps: vec![],
                order: 0,
                is_default: false,
                kanban_column: None,
                factory_name: None,
            })
            .await
            .unwrap();
        }

        let workflows = list_workflows(state, None).await.unwrap();
        assert_eq!(workflows.len(), 1);
        let wf = &workflows[0];
        assert!(wf.id.is_some());
        assert_eq!(wf.name, "Full Details WF");
        assert_eq!(wf.description, Some("A detailed workflow".to_string()));
        assert!(wf.created_at.is_some());
    }

    #[tokio::test]
    async fn list_workflows_returns_multiple_full_workflows() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();

        {
            let guard = state.services.read().await;
            let svc = guard.as_ref().unwrap();
            svc.create_workflow(vertebrae_core::CreateWorkflowOptions {
                name: "WF One".to_string(),
                description: None,
                steps: vec![],
                order: 0,
                is_default: false,
                kanban_column: None,
                factory_name: None,
            })
            .await
            .unwrap();
            svc.create_workflow(vertebrae_core::CreateWorkflowOptions {
                name: "WF Two".to_string(),
                description: Some("Second workflow".to_string()),
                steps: vec![],
                order: 1,
                is_default: false,
                kanban_column: None,
                factory_name: None,
            })
            .await
            .unwrap();
        }

        let workflows = list_workflows(state, None).await.unwrap();
        assert_eq!(workflows.len(), 2);
        let names: Vec<&str> = workflows.iter().map(|w| w.name.as_str()).collect();
        assert!(names.contains(&"WF One"));
        assert!(names.contains(&"WF Two"));
    }

    // ========================================================================
    // get_pipeline_summary tests
    //
    // The command path requires a real Sacrum GraphQL client (it bypasses the
    // mock service trait by design — the resolver is what enforces the SQL
    // query budget). The error path is exercised here; success-path coverage
    // lives in the workflow wiremock tests.
    // ========================================================================

    #[tokio::test]
    async fn get_pipeline_summary_no_project_returns_error() {
        let app = build_app_without_services();
        let state: tauri::State<'_, AppState> = app.state();
        let result = get_pipeline_summary(
            state,
            crate::events::ProjectScope {
                connection_id: "missing".into(),
                project_id: "a".into(),
            },
        )
        .await;
        assert!(result.is_err());
        assert!(result.unwrap_err().message.contains("No project selected"));
    }
}
