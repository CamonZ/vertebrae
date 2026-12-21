use super::*;
use vertebrae_sacrum_client::GraphqlClient;

// ============================================================================
// Step Commands (First-Class Workflow Steps)
// ============================================================================

/// List all steps for a workflow
///
/// Returns all first-class Step entities associated with the given workflow ID.
#[tauri::command]
#[specta::specta]
pub async fn list_steps_for_workflow(
    state: State<'_, AppState>,
    workflow_id: String,
) -> Result<Vec<Step>, CommandError> {
    log::info!(
        "list_steps_for_workflow called for workflow: {}",
        workflow_id
    );
    let service_guard = state.services.read().await;
    let service = service_guard
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;

    match service
        .list_steps_for_workflow(crate::commands::parse_id(&workflow_id)?)
        .await
    {
        Ok(steps) => {
            log::info!("list_steps_for_workflow returned {} steps", steps.len());
            Ok(steps)
        }
        Err(e) => {
            log::error!("list_steps_for_workflow error: {:?}", e);
            Err(e.into())
        }
    }
}

/// Get a single step by ID
///
/// Returns the Step entity with the given ID.
#[tauri::command]
#[specta::specta]
pub async fn get_step(
    state: State<'_, AppState>,
    step_id: String,
    scope: Option<crate::events::ProjectScope>,
) -> Result<Option<Step>, CommandError> {
    log::info!("get_step called for step: {}", step_id);
    let service = state.read_services(scope.as_ref()).await?;

    match service.get_step(crate::commands::parse_id(&step_id)?).await {
        Ok(step) => {
            log::info!("get_step returned: {:?}", step.is_some());
            Ok(step)
        }
        Err(e) => {
            log::error!("get_step error: {:?}", e);
            Err(e.into())
        }
    }
}

/// Create a new step for a workflow
///
/// Creates a new first-class Step entity with the given properties.
#[tauri::command]
#[specta::specta]
pub async fn create_step(
    state: State<'_, AppState>,
    options: crate::types::CreateStepOptions,
    scope: crate::events::ProjectScope,
) -> Result<Step, CommandError> {
    log::info!(
        "create_step called: workflow={}, name={}, order={}",
        options.workflow_id,
        options.name,
        options.order
    );
    let service = state.read_services(Some(&scope)).await?;

    let step = options.into_step()?;

    match service.create_step(&step).await {
        Ok(created) => {
            log::info!("create_step succeeded: {:?}", created.id);
            Ok(created)
        }
        Err(e) => {
            log::error!("create_step error: {:?}", e);
            Err(e.into())
        }
    }
}

/// Update an existing step
///
/// Updates the step with the given ID. Only fields that are Some will be updated.
#[tauri::command]
#[specta::specta]
pub async fn update_step(
    state: State<'_, AppState>,
    options: crate::types::UpdateStepOptions,
    scope: crate::events::ProjectScope,
) -> Result<(), CommandError> {
    log::info!(
        "update_step called with step_id: '{}', name: {:?}, goal: {:?}, config: {:?}",
        options.step_id,
        options.name,
        options.goal,
        options.config,
    );
    let step_id = options.step_id;
    let service = state.read_services(Some(&scope)).await?;

    update_step_inner(&service, step_id, options.into()).await?;
    Ok(())
}

/// Inner logic for update_step, separated for testability.
/// Returns the step's workflow_id for event emission.
pub(crate) async fn update_step_inner(
    service: &GraphqlClient,
    step_id: vertebrae_core::StepId,
    update: vertebrae_core::StepUpdate,
) -> Result<String, CommandError> {
    let workflow_id = service.update_step(step_id, &update).await?;
    log::info!("update_step succeeded for step: {}", step_id);
    Ok(workflow_id.to_string())
}

/// Delete a step
///
/// Deletes the step with the given ID.
#[tauri::command]
#[specta::specta]
pub async fn delete_step(
    state: State<'_, AppState>,
    step_id: String,
    scope: crate::events::ProjectScope,
) -> Result<(), CommandError> {
    log::info!("delete_step called for step: {}", step_id);
    let service = state.read_services(Some(&scope)).await?;

    delete_step_inner(&service, &step_id).await?;
    Ok(())
}

/// Inner logic for delete_step, separated for testability.
/// Returns the workflow_id of the deleted step.
pub(crate) async fn delete_step_inner(
    service: &GraphqlClient,
    step_id: &str,
) -> Result<String, CommandError> {
    // Verify step exists and capture workflow_id before deletion
    let existing = service
        .get_step(crate::commands::parse_id(step_id)?)
        .await?;
    let step = existing.ok_or_else(|| CommandError {
        message: format!("Step not found: {}", step_id),
    })?;
    let workflow_id = step.workflow_id;

    service
        .delete_step(crate::commands::parse_id(step_id)?)
        .await?;
    log::info!("delete_step succeeded for step: {}", step_id);
    Ok(workflow_id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support::build_app_with_services;
    use crate::mock::mock_services;
    use tauri::Manager;

    // ========================================================================
    // Step tests (first-class workflow steps)
    // ========================================================================

    #[tokio::test]
    async fn list_steps_for_workflow_empty() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        let steps = list_steps_for_workflow(state, vertebrae_core::fixture_id("wf-id"))
            .await
            .unwrap();
        assert!(steps.is_empty());
    }

    #[tokio::test]
    async fn create_and_get_step() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        let step = create_step(
            state.clone(),
            crate::types::CreateStepOptions {
                workflow_id: vertebrae_core::WorkflowId::fixture("wf-1"),
                name: "Review".to_string(),
                goal: Some("Review the code".to_string()),
                order: 0,
                transitions_to: vec![],
                transition_sessions: Default::default(),
                step_type: Default::default(),
                harness: None,
                config: serde_json::json!({
                    "prompt": "Review the code carefully",
                    "agents": ["sonnet"]
                })
                .as_object()
                .cloned(),
                persistence_options: Some(serde_json::json!({
                    "artifact": { "logical_name": "review-result" }
                })),
            },
            crate::commands::test_support::test_scope(),
        )
        .await
        .unwrap();
        assert_eq!(step.name, "Review");
        assert!(step.id.is_some());
        let Some(vertebrae_core::StepConfig::LlmInference(config)) = step.config() else {
            panic!("expected llm_inference config");
        };
        assert_eq!(config.prompt.as_deref(), Some("Review the code carefully"));
        assert_eq!(config.agents, vec!["sonnet"]);
        assert_eq!(
            step.persistence_options,
            Some(serde_json::json!({ "artifact": { "logical_name": "review-result" } }))
        );

        let fetched = get_step(state, step.id.unwrap().to_string(), None)
            .await
            .unwrap();
        assert!(fetched.is_some());
        assert_eq!(fetched.unwrap().name, "Review");
    }

    #[tokio::test]
    async fn create_route_step_rejects_undeclared_config_fields() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();

        let result = create_step(
            state,
            crate::types::CreateStepOptions {
                workflow_id: vertebrae_core::WorkflowId::fixture("wf-route"),
                name: "Router".to_string(),
                goal: None,
                order: 0,
                transitions_to: vec![],
                transition_sessions: Default::default(),
                step_type: vertebrae_core::StepType::Route,
                harness: None,
                config: serde_json::json!({"prompt": "route prompt"})
                    .as_object()
                    .cloned(),
                persistence_options: None,
            },
            crate::commands::test_support::test_scope(),
        )
        .await;

        assert!(result
            .unwrap_err()
            .message
            .contains("$.prompt: is not supported for route steps"));
    }

    #[tokio::test]
    async fn create_finish_step_preserves_terminal_type_without_legacy_final_flag() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        let step = create_step(
            state,
            crate::types::CreateStepOptions {
                workflow_id: vertebrae_core::WorkflowId::fixture("wf-finish"),
                name: "Finish".to_string(),
                goal: None,
                order: 0,
                transitions_to: vec![],
                transition_sessions: Default::default(),
                step_type: vertebrae_core::StepType::Finish,
                harness: None,
                persistence_options: None,
                config: None,
            },
            crate::commands::test_support::test_scope(),
        )
        .await
        .unwrap();

        assert_eq!(step.step_type(), vertebrae_core::StepType::Finish);
        assert!(step.transitions_to.is_empty());
    }

    #[tokio::test]
    async fn create_stop_step_has_no_config() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        let step = create_step(
            state,
            crate::types::CreateStepOptions {
                workflow_id: vertebrae_core::WorkflowId::fixture("wf-stop"),
                name: "Pause run".to_string(),
                goal: Some("Pause this TaskRun".to_string()),
                order: 1,
                transitions_to: vec![vertebrae_core::StepId::fixture("next-step")],
                transition_sessions: Default::default(),
                step_type: vertebrae_core::StepType::Stop,
                harness: None,
                config: None,
                persistence_options: None,
            },
            crate::commands::test_support::test_scope(),
        )
        .await
        .unwrap();

        assert_eq!(step.step_type(), vertebrae_core::StepType::Stop);
        assert!(step.config().is_none());
        assert_eq!(
            step.transitions_to,
            vec![vertebrae_core::Id::fixture("next-step")]
        );
    }

    #[tokio::test]
    async fn get_step_nonexistent_returns_none() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        let step = get_step(state, vertebrae_core::fixture_id("nonexistent"), None)
            .await
            .unwrap();
        assert!(step.is_none());
    }

    #[tokio::test]
    async fn list_steps_for_workflow_returns_created_steps() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        create_step(
            state.clone(),
            crate::types::CreateStepOptions {
                workflow_id: vertebrae_core::WorkflowId::fixture("wf-x"),
                name: "Step1".to_string(),
                goal: None,
                order: 0,
                transitions_to: vec![],
                transition_sessions: Default::default(),
                step_type: Default::default(),
                harness: None,
                persistence_options: None,
                config: None,
            },
            crate::commands::test_support::test_scope(),
        )
        .await
        .unwrap();
        create_step(
            state.clone(),
            crate::types::CreateStepOptions {
                workflow_id: vertebrae_core::WorkflowId::fixture("wf-x"),
                name: "Step2".to_string(),
                goal: None,
                order: 1,
                transitions_to: vec![],
                transition_sessions: Default::default(),
                step_type: Default::default(),
                harness: None,
                persistence_options: None,
                config: None,
            },
            crate::commands::test_support::test_scope(),
        )
        .await
        .unwrap();
        let steps = list_steps_for_workflow(state, vertebrae_core::fixture_id("wf-x"))
            .await
            .unwrap();
        assert_eq!(steps.len(), 2);
    }

    // ========================================================================
    // update_step_inner / delete_step_inner tests
    // ========================================================================

    #[tokio::test]
    async fn update_step_inner_succeeds() {
        let services = mock_services();
        let step = vertebrae_core::Step::new("Original", vertebrae_core::Id::fixture("wf-1"));
        let created = services.create_step(&step).await.unwrap();
        let step_id = created.id.unwrap();

        let update = vertebrae_core::StepUpdate::new()
            .with_name("Updated")
            .with_goal("New goal");
        let wf_id = update_step_inner(&services, step_id, update).await.unwrap();
        assert_eq!(wf_id, vertebrae_core::fixture_id("wf-1"));
    }

    #[tokio::test]
    async fn update_step_config_patch_keeps_unsent_fields() {
        let services = mock_services();
        let step = vertebrae_core::Step::new("Implement", vertebrae_core::Id::fixture("wf-1"))
            .with_prompt("first")
            .with_skills(vec!["rust".to_string()]);
        let created = services.create_step(&step).await.unwrap();
        let step_id = created.id.unwrap();

        update_step_inner(
            &services,
            step_id,
            vertebrae_core::StepUpdate::new().with_prompt("second"),
        )
        .await
        .unwrap();
        let updated = services.get_step(step_id).await.unwrap().unwrap();
        assert_eq!(updated.prompt(), Some("second"));
        assert_eq!(updated.skills(), ["rust"]);

        let result = update_step_inner(
            &services,
            step_id,
            vertebrae_core::StepUpdate::new().with_route_config(Some(serde_json::json!({}))),
        )
        .await;
        assert!(result
            .unwrap_err()
            .message
            .contains("$.route_config: is not supported for llm_inference steps"));
    }

    #[tokio::test]
    async fn update_step_inner_sets_and_clears_persistence_options() {
        let services = mock_services();
        let step = vertebrae_core::Step::new("Persisted", vertebrae_core::Id::fixture("wf-1"));
        let created = services.create_step(&step).await.unwrap();
        let step_id = created.id.unwrap();

        update_step_inner(
            &services,
            step_id,
            vertebrae_core::StepUpdate::new().with_persistence_options(Some(
                serde_json::json!({ "artifact": { "logical_name": "result" } }),
            )),
        )
        .await
        .unwrap();
        assert_eq!(
            services
                .get_step(step_id)
                .await
                .unwrap()
                .unwrap()
                .persistence_options,
            Some(serde_json::json!({ "artifact": { "logical_name": "result" } }))
        );

        update_step_inner(
            &services,
            step_id,
            vertebrae_core::StepUpdate::new().with_persistence_options(None),
        )
        .await
        .unwrap();
        assert!(services
            .get_step(step_id)
            .await
            .unwrap()
            .unwrap()
            .persistence_options
            .is_none());
    }

    #[tokio::test]
    async fn update_step_inner_nonexistent_returns_error() {
        let services = mock_services();
        let update = vertebrae_core::StepUpdate::new().with_name("Name");
        let result = update_step_inner(
            &services,
            vertebrae_core::StepId::fixture("nonexistent"),
            update,
        )
        .await;
        assert!(result.is_err());
        assert!(result.unwrap_err().message.contains("Step not found"));
    }

    #[tokio::test]
    async fn delete_step_inner_succeeds() {
        let services = mock_services();
        let step = vertebrae_core::Step::new("Doomed", vertebrae_core::Id::fixture("wf-1"));
        let created = services.create_step(&step).await.unwrap();
        let step_id = created.id.unwrap();

        let wf_id = delete_step_inner(&services, &step_id.to_string())
            .await
            .unwrap();
        assert_eq!(wf_id, vertebrae_core::fixture_id("wf-1"));

        let fetched = services.get_step(step_id).await.unwrap();
        assert!(fetched.is_none());
    }

    #[tokio::test]
    async fn delete_step_inner_nonexistent_returns_error() {
        let services = mock_services();
        let result = delete_step_inner(&services, &vertebrae_core::fixture_id("nonexistent")).await;
        assert!(result.is_err());
        assert!(result.unwrap_err().message.contains("Step not found"));
    }
}
