//! Integration tests for workflow subcommands
//!
//! Tests the workflow command dispatch and individual workflow command execution
//! against mock service implementations. Focuses on CLI-level behavior verification
//! with strong assertions on actual data values.

use super::mock::mock_services;
use crate::mock::MOCK_ID_PREFIX;
use crate::mock::id as tid;
use std::sync::atomic::{AtomicU64, Ordering};
use vertebrae_cli::commands::workflow::*;
use vertebrae_core::{CreateWorkflowOptions, Step, VertebraeServices, WorkflowBundleManifest};

static IMPORT_TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

// ============================================================================
// Helper functions
// ============================================================================

/// Create a test workflow with given name and optional description
async fn create_workflow(
    services: &VertebraeServices,
    name: &str,
    description: Option<&str>,
) -> String {
    let options = CreateWorkflowOptions {
        name: name.to_string(),
        description: description.map(|d| d.to_string()),
        steps: vec![],
        order: 0,
        is_default: false,
        kanban_column: None,
        factory_name: None,
    };
    services
        .workflows()
        .create_workflow(options)
        .await
        .unwrap()
        .to_string()
}

// ============================================================================
// WorkflowShowCommand tests
// ============================================================================

#[tokio::test]
async fn test_workflow_show_existing_workflow() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Review Workflow", Some("Peer review")).await;

    let cmd = WorkflowShowCommand { id: wf_id.clone() };
    let output = cmd.execute(&services).await.unwrap();

    // Verify output contains workflow details
    assert!(output.contains("Review Workflow"));
    assert!(output.contains("Peer review"));
    assert!(output.contains(&wf_id));
}

#[tokio::test]
async fn test_workflow_show_nonexistent_workflow() {
    let services = mock_services();

    let cmd = WorkflowShowCommand {
        id: vertebrae_core::fixture_id("nonexistent"),
    };
    let result = cmd.execute(&services).await;

    assert!(result.is_err());
}

#[tokio::test]
async fn test_workflow_show_captures_workflow_name() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Integration Testing Workflow", None).await;

    let cmd = WorkflowShowCommand { id: wf_id };
    let output = cmd.execute(&services).await.unwrap();

    // Verify the exact workflow name appears in output
    assert!(output.contains("Integration Testing Workflow"));
}

// ============================================================================
// WorkflowListCommand tests
// ============================================================================

#[tokio::test]
async fn test_workflow_list_empty() {
    let services = mock_services();

    let cmd = WorkflowListCommand {};
    let output = cmd.execute(services.workflows()).await.unwrap();

    assert_eq!(output, "No workflows found");
}

#[tokio::test]
async fn test_workflow_list_single_workflow() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Testing Workflow", None).await;

    let cmd = WorkflowListCommand {};
    let output = cmd.execute(services.workflows()).await.unwrap();

    assert!(output.contains(&wf_id));
    assert!(output.contains("Testing Workflow"));
    assert!(output.contains("0 steps"));
}

#[tokio::test]
async fn test_workflow_list_multiple_workflows() {
    let services = mock_services();
    let wf1_id = create_workflow(&services, "QA Workflow", None).await;
    let wf2_id = create_workflow(&services, "Deployment Workflow", Some("Deploy to prod")).await;

    let cmd = WorkflowListCommand {};
    let output = cmd.execute(services.workflows()).await.unwrap();

    // Both workflows should appear
    assert!(output.contains(&wf1_id));
    assert!(output.contains(&wf2_id));
    assert!(output.contains("QA Workflow"));
    assert!(output.contains("Deployment Workflow"));
    assert!(output.contains("Deploy to prod"));
}

#[tokio::test]
async fn test_workflow_list_shows_default_marker() {
    let services = mock_services();
    let options = CreateWorkflowOptions {
        name: "Default Workflow".to_string(),
        description: None,
        steps: vec![],
        order: 0,
        is_default: true,
        kanban_column: None,
        factory_name: None,
    };
    let wf_id = services.workflows().create_workflow(options).await.unwrap();

    let cmd = WorkflowListCommand {};
    let output = cmd.execute(services.workflows()).await.unwrap();

    assert!(output.contains(&wf_id.to_string()));
    assert!(output.contains("Default Workflow"));
    assert!(
        output.contains("[default]"),
        "expected [default] marker in output: {}",
        output
    );
}

#[tokio::test]
async fn test_workflow_list_no_default_marker_when_not_default() {
    let services = mock_services();
    create_workflow(&services, "Regular Workflow", None).await;

    let cmd = WorkflowListCommand {};
    let output = cmd.execute(services.workflows()).await.unwrap();

    assert!(output.contains("Regular Workflow"));
    assert!(
        !output.contains("[default]"),
        "unexpected [default] marker in output: {}",
        output
    );
}

#[tokio::test]
async fn test_workflow_list_includes_step_count() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Counted Workflow", None).await;

    for name in ["Review", "Deploy"] {
        let step = Step::new(name, tid(&wf_id));
        services.steps().create_step(&step).await.unwrap();
    }

    let cmd = WorkflowListCommand {};
    let output = cmd.execute(services.workflows()).await.unwrap();

    assert!(output.contains("2 steps"));
}

// ============================================================================
// WorkflowUpdateCommand tests
// ============================================================================

#[tokio::test]
async fn test_workflow_update_name() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Old Name", None).await;

    let cmd = WorkflowUpdateCommand {
        id: wf_id.clone(),
        name: Some("New Name".to_string()),
        description: None,
        clear_description: false,
        default: false,
        no_default: false,
        kanban_column: None,
        factory_name: None,
    };
    let output = cmd.execute(services.workflows()).await.unwrap();

    // Verify success message
    assert!(output.contains("Updated workflow"));
    assert!(output.contains(&wf_id));

    // Verify the update actually happened
    let updated = services
        .workflows()
        .get_workflow(tid(&wf_id))
        .await
        .unwrap();
    assert_eq!(updated.name, "New Name");
}

#[tokio::test]
async fn test_workflow_update_description() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Workflow", None).await;

    let cmd = WorkflowUpdateCommand {
        id: wf_id.clone(),
        name: None,
        description: Some("Updated description".to_string()),
        clear_description: false,
        default: false,
        no_default: false,
        kanban_column: None,
        factory_name: None,
    };
    let output = cmd.execute(services.workflows()).await.unwrap();

    assert!(output.contains("Updated workflow"));

    // Verify description was set
    let updated = services
        .workflows()
        .get_workflow(tid(&wf_id))
        .await
        .unwrap();
    assert_eq!(updated.description, Some("Updated description".to_string()));
}

#[tokio::test]
async fn test_workflow_update_multiple_fields() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Multi Update", None).await;

    let cmd = WorkflowUpdateCommand {
        id: wf_id.clone(),
        name: Some("Updated Multi Workflow".to_string()),
        description: Some("Multiple fields updated".to_string()),
        clear_description: false,
        default: false,
        no_default: false,
        kanban_column: None,
        factory_name: None,
    };
    let output = cmd.execute(services.workflows()).await.unwrap();

    assert!(output.contains("Updated workflow"));

    // Verify all updates applied
    let updated = services
        .workflows()
        .get_workflow(tid(&wf_id))
        .await
        .unwrap();
    assert_eq!(updated.name, "Updated Multi Workflow");
    assert_eq!(
        updated.description,
        Some("Multiple fields updated".to_string())
    );
}

#[tokio::test]
async fn test_workflow_update_no_updates_fails() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Workflow", None).await;

    let cmd = WorkflowUpdateCommand {
        id: wf_id,
        name: None,
        description: None,
        clear_description: false,
        default: false,
        no_default: false,
        kanban_column: None,
        factory_name: None,
    };
    let result = cmd.execute(services.workflows()).await;

    assert!(result.is_err());
}

#[tokio::test]
async fn test_workflow_update_nonexistent_workflow() {
    let services = mock_services();

    let cmd = WorkflowUpdateCommand {
        id: vertebrae_core::fixture_id("nonexistent"),
        name: Some("New Name".to_string()),
        description: None,
        clear_description: false,
        default: false,
        no_default: false,
        kanban_column: None,
        factory_name: None,
    };
    let result = cmd.execute(services.workflows()).await;

    assert!(result.is_err());
}

// ============================================================================
// WorkflowCommand dispatch tests
// ============================================================================

#[tokio::test]
async fn test_workflow_command_dispatch_show() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Dispatch Show", None).await;

    let cmd = WorkflowCommand::Show(WorkflowShowCommand { id: wf_id.clone() });
    let output = cmd.execute(&services).await.unwrap();

    assert!(output.contains("Dispatch Show"));
    assert!(output.contains(&wf_id));
}

#[tokio::test]
async fn test_workflow_command_dispatch_list() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Dispatch List", None).await;

    let cmd = WorkflowCommand::List(WorkflowListCommand {});
    let output = cmd.execute(&services).await.unwrap();

    assert!(output.contains(&wf_id));
    assert!(output.contains("Dispatch List"));
}

#[tokio::test]
async fn test_workflow_command_dispatch_update() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Dispatch Update", None).await;

    let cmd = WorkflowCommand::Update(WorkflowUpdateCommand {
        id: wf_id.clone(),
        name: Some("Updated via dispatch".to_string()),
        description: None,
        clear_description: false,
        default: false,
        no_default: false,
        kanban_column: None,
        factory_name: None,
    });
    let output = cmd.execute(&services).await.unwrap();

    assert!(output.contains("Updated workflow"));

    // Verify the update was applied
    let updated = services
        .workflows()
        .get_workflow(tid(&wf_id))
        .await
        .unwrap();
    assert_eq!(updated.name, "Updated via dispatch");
}

// ============================================================================
// Cross-command workflow scenarios
// ============================================================================

#[tokio::test]
async fn test_workflow_show_after_update() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Original", Some("Original description")).await;

    // Update workflow
    let update_cmd = WorkflowUpdateCommand {
        id: wf_id.clone(),
        name: Some("Modified".to_string()),
        description: Some("Modified description".to_string()),
        clear_description: false,
        default: false,
        no_default: false,
        kanban_column: None,
        factory_name: None,
    };
    update_cmd.execute(services.workflows()).await.unwrap();

    // Show workflow to verify updates persisted
    let show_cmd = WorkflowShowCommand { id: wf_id };
    let output = show_cmd.execute(&services).await.unwrap();

    assert!(output.contains("Modified"));
    assert!(output.contains("Modified description"));
    assert!(!output.contains("Original description"));
}

#[tokio::test]
async fn test_workflow_list_after_multiple_creates() {
    let services = mock_services();

    // Create multiple workflows
    let wf1 = create_workflow(&services, "Workflow 1", None).await;
    let wf2 = create_workflow(&services, "Workflow 2", Some("With description")).await;
    let wf3 = create_workflow(&services, "Workflow 3", None).await;

    // List and verify all appear
    let cmd = WorkflowListCommand {};
    let output = cmd.execute(services.workflows()).await.unwrap();

    assert!(output.contains(&wf1));
    assert!(output.contains(&wf2));
    assert!(output.contains(&wf3));
    assert!(output.contains("Workflow 1"));
    assert!(output.contains("Workflow 2"));
    assert!(output.contains("Workflow 3"));
    assert!(output.contains("With description"));
}

#[tokio::test]
async fn test_workflow_import_commits_and_reports_mappings() {
    let services = mock_services();
    let mut bundle = WorkflowBundleManifest::empty();
    let mut workflow = vertebrae_core::WorkflowManifest::new("build", "Build");
    workflow
        .steps
        .push(vertebrae_core::StepManifest::new("compile", "Compile"));
    bundle.workflows.push(workflow);

    let path = std::env::temp_dir().join(format!(
        "vertebrae-workflow-import-test-{}-{}.json",
        std::process::id(),
        IMPORT_TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, serde_json::to_vec(&bundle).unwrap()).unwrap();

    let output = WorkflowImportCommand {
        input: path.clone(),
        dry_run: false,
    }
    .execute(services.workflows())
    .await
    .unwrap();

    assert!(output.contains("Workflow bundle import committed"));
    assert!(output.contains(&format!("build -> {MOCK_ID_PREFIX}")));
    assert!(output.contains(&format!("build/compile -> {MOCK_ID_PREFIX}")));
    assert!(
        services
            .workflows()
            .list_workflows_full()
            .await
            .unwrap()
            .iter()
            .any(|workflow| workflow.name == "Build")
    );
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn test_workflow_import_dry_run_does_not_create_workflows() {
    let services = mock_services();
    let mut bundle = WorkflowBundleManifest::empty();
    bundle
        .workflows
        .push(vertebrae_core::WorkflowManifest::new("build", "Build"));
    let path = std::env::temp_dir().join(format!(
        "vertebrae-workflow-dry-run-test-{}-{}.json",
        std::process::id(),
        IMPORT_TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, serde_json::to_vec(&bundle).unwrap()).unwrap();

    let output = WorkflowImportCommand {
        input: path.clone(),
        dry_run: true,
    }
    .execute(services.workflows())
    .await
    .unwrap();

    assert!(output.contains("Workflow bundle import dry-run"));
    assert!(output.contains("does not reserve workflow names"));
    assert!(
        services
            .workflows()
            .list_workflows_full()
            .await
            .unwrap()
            .is_empty()
    );
    std::fs::remove_file(path).unwrap();
}

// ============================================================================
// list_workflows_full tests
// ============================================================================

#[tokio::test]
async fn test_list_workflows_full_empty() {
    let services = mock_services();
    let result = services.workflows().list_workflows_full().await.unwrap();
    assert!(result.is_empty());
}

#[tokio::test]
async fn test_list_workflows_full_returns_complete_workflow_objects() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Full Workflow", Some("Detailed description")).await;

    let workflows = services.workflows().list_workflows_full().await.unwrap();

    assert_eq!(workflows.len(), 1);
    let wf = &workflows[0];
    assert_eq!(wf.id, Some(tid(&wf_id)));
    assert_eq!(wf.name, "Full Workflow");
    assert_eq!(wf.description, Some("Detailed description".to_string()));
    // Full workflows have timestamps that summaries don't
    assert!(wf.created_at.is_some());
    assert!(wf.updated_at.is_some());
}

// ============================================================================
// WorkflowAddCommand tests
// ============================================================================

#[tokio::test]
async fn test_workflow_add_basic() {
    let services = mock_services();
    let cmd = WorkflowAddCommand {
        name: "Basic Workflow".to_string(),
        description: None,
        steps: vec![],
        order: 0,
        default: false,
        kanban_column: None,
        factory_name: None,
    };
    let output = cmd.execute(services.workflows()).await.unwrap();
    assert!(output.starts_with("Created workflow: "));
}

#[tokio::test]
async fn test_workflow_add_with_kanban_column() {
    let services = mock_services();
    let cmd = WorkflowAddCommand {
        name: "Kanban Workflow".to_string(),
        description: None,
        steps: vec![],
        order: 0,
        default: false,
        kanban_column: Some("In Progress".to_string()),
        factory_name: None,
    };
    let output = cmd.execute(services.workflows()).await.unwrap();
    let wf_id = output.strip_prefix("Created workflow: ").unwrap().trim();

    let wf = services.workflows().get_workflow(tid(wf_id)).await.unwrap();
    assert_eq!(wf.kanban_column, Some("In Progress".to_string()));
}

#[tokio::test]
async fn test_workflow_add_with_factory_name() {
    let services = mock_services();
    let cmd = WorkflowAddCommand {
        name: "Factory Workflow".to_string(),
        description: None,
        steps: vec![],
        order: 0,
        default: false,
        kanban_column: None,
        factory_name: Some("Shared Factory".to_string()),
    };
    let output = cmd.execute(services.workflows()).await.unwrap();
    let wf_id = output.strip_prefix("Created workflow: ").unwrap().trim();

    let workflow = services.workflows().get_workflow(tid(wf_id)).await.unwrap();
    assert_eq!(workflow.factory_name.as_deref(), Some("Shared Factory"));
}

#[tokio::test]
async fn test_workflow_add_with_kanban_column_and_options() {
    let services = mock_services();
    let cmd = WorkflowAddCommand {
        name: "Full Workflow".to_string(),
        description: Some("A fully specified workflow".to_string()),
        steps: vec![],
        order: 5,
        default: false,
        kanban_column: Some("Review".to_string()),
        factory_name: None,
    };
    let output = cmd.execute(services.workflows()).await.unwrap();
    let wf_id = output.strip_prefix("Created workflow: ").unwrap().trim();

    let wf = services.workflows().get_workflow(tid(wf_id)).await.unwrap();
    assert_eq!(wf.name, "Full Workflow");
    assert_eq!(
        wf.description,
        Some("A fully specified workflow".to_string())
    );
    assert_eq!(wf.kanban_column, Some("Review".to_string()));
}

#[tokio::test]
async fn test_workflow_update_factory_name_and_clear() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Factory Workflow", None).await;

    let set_cmd = WorkflowUpdateCommand {
        id: wf_id.clone(),
        name: None,
        description: None,
        clear_description: false,
        default: false,
        no_default: false,
        kanban_column: None,
        factory_name: Some("Updated Factory".to_string()),
    };
    set_cmd.execute(services.workflows()).await.unwrap();
    let workflow = services
        .workflows()
        .get_workflow(tid(&wf_id))
        .await
        .unwrap();
    assert_eq!(workflow.factory_name.as_deref(), Some("Updated Factory"));

    let clear_cmd = WorkflowUpdateCommand {
        id: wf_id.clone(),
        name: None,
        description: None,
        clear_description: false,
        default: false,
        no_default: false,
        kanban_column: None,
        factory_name: Some(String::new()),
    };
    clear_cmd.execute(services.workflows()).await.unwrap();
    let workflow = services
        .workflows()
        .get_workflow(tid(&wf_id))
        .await
        .unwrap();
    assert!(workflow.factory_name.is_none());
}

#[tokio::test]
async fn test_workflow_add_without_kanban_column() {
    let services = mock_services();
    let cmd = WorkflowAddCommand {
        name: "Plain Workflow".to_string(),
        description: None,
        steps: vec![],
        order: 0,
        default: false,
        kanban_column: None,
        factory_name: None,
    };
    let output = cmd.execute(services.workflows()).await.unwrap();
    let wf_id = output.strip_prefix("Created workflow: ").unwrap().trim();

    let wf = services.workflows().get_workflow(tid(wf_id)).await.unwrap();
    assert!(wf.kanban_column.is_none());
}

#[tokio::test]
async fn test_workflow_add_with_default_flag() {
    let services = mock_services();
    let cmd = WorkflowAddCommand {
        name: "Default Workflow".to_string(),
        description: None,
        steps: vec![],
        order: 0,
        default: true,
        kanban_column: None,
        factory_name: None,
    };
    let output = cmd.execute(services.workflows()).await.unwrap();
    let wf_id = output.strip_prefix("Created workflow: ").unwrap().trim();

    let wf = services.workflows().get_workflow(tid(wf_id)).await.unwrap();
    assert!(wf.is_default, "expected workflow to be marked as default");
}

#[tokio::test]
async fn test_workflow_add_without_default_flag() {
    let services = mock_services();
    let cmd = WorkflowAddCommand {
        name: "Regular Workflow".to_string(),
        description: None,
        steps: vec![],
        order: 0,
        default: false,
        kanban_column: None,
        factory_name: None,
    };
    let output = cmd.execute(services.workflows()).await.unwrap();
    let wf_id = output.strip_prefix("Created workflow: ").unwrap().trim();

    let wf = services.workflows().get_workflow(tid(wf_id)).await.unwrap();
    assert!(
        !wf.is_default,
        "expected workflow to NOT be marked as default"
    );
}

#[tokio::test]
async fn test_workflow_update_default_flag() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Workflow", None).await;

    let cmd = WorkflowUpdateCommand {
        id: wf_id.clone(),
        name: None,
        description: None,
        clear_description: false,
        default: true,
        no_default: false,
        kanban_column: None,
        factory_name: None,
    };
    let output = cmd.execute(services.workflows()).await.unwrap();
    assert!(output.contains("Updated workflow"));

    let updated = services
        .workflows()
        .get_workflow(tid(&wf_id))
        .await
        .unwrap();
    assert!(
        updated.is_default,
        "expected workflow to be marked as default after update"
    );
}

#[tokio::test]
async fn test_workflow_update_no_default_flag() {
    let services = mock_services();

    // Create a default workflow
    let options = CreateWorkflowOptions {
        name: "Default WF".to_string(),
        description: None,
        steps: vec![],
        order: 0,
        is_default: true,
        kanban_column: None,
        factory_name: None,
    };
    let wf_id = services.workflows().create_workflow(options).await.unwrap();

    // Verify it's default
    let wf = services.workflows().get_workflow(wf_id).await.unwrap();
    assert!(wf.is_default);

    // Unmark as default
    let cmd = WorkflowUpdateCommand {
        id: wf_id.clone().to_string(),
        name: None,
        description: None,
        clear_description: false,
        default: false,
        no_default: true,
        kanban_column: None,
        factory_name: None,
    };
    let output = cmd.execute(services.workflows()).await.unwrap();
    assert!(output.contains("Updated workflow"));

    let updated = services.workflows().get_workflow(wf_id).await.unwrap();
    assert!(
        !updated.is_default,
        "expected workflow to NOT be marked as default after --no-default"
    );
}

#[tokio::test]
async fn test_workflow_show_displays_default_yes() {
    let services = mock_services();

    let options = CreateWorkflowOptions {
        name: "Default Show WF".to_string(),
        description: None,
        steps: vec![],
        order: 0,
        is_default: true,
        kanban_column: None,
        factory_name: None,
    };
    let wf_id = services.workflows().create_workflow(options).await.unwrap();

    let cmd = WorkflowShowCommand {
        id: wf_id.to_string(),
    };
    let output = cmd.execute(&services).await.unwrap();
    assert!(
        output.contains("Default: Yes"),
        "expected 'Default: Yes' in show output: {}",
        output
    );
}

#[tokio::test]
async fn test_workflow_show_displays_default_no() {
    let services = mock_services();
    let wf_id = create_workflow(&services, "Regular Show WF", None).await;

    let cmd = WorkflowShowCommand { id: wf_id };
    let output = cmd.execute(&services).await.unwrap();
    assert!(
        output.contains("Default: No"),
        "expected 'Default: No' in show output: {}",
        output
    );
}

#[tokio::test]
async fn test_workflow_show_does_not_render_terminal_workflow_flag() {
    let services = mock_services();

    let options = CreateWorkflowOptions::new("Terminal Workflow", vec![]);
    let wf_id = services.workflows().create_workflow(options).await.unwrap();

    let cmd = WorkflowShowCommand {
        id: wf_id.to_string(),
    };
    let output = cmd.execute(&services).await.unwrap();

    assert!(
        !output.contains("Final:"),
        "unexpected terminal workflow output: {}",
        output
    );
}

#[tokio::test]
async fn test_workflow_show_json_includes_finish_step_ids() {
    let services = mock_services();

    let options = CreateWorkflowOptions::new("JSON Workflow", vec![]);
    let wf_id = services.workflows().create_workflow(options).await.unwrap();

    let review_step = Step::new("review", wf_id);
    let review_step = services.steps().create_step(&review_step).await.unwrap();
    let review_step_id = review_step.id.unwrap();

    let done_step = Step::new("done", wf_id).with_kind(vertebrae_core::StepKind::Finish);
    let done_step = services.steps().create_step(&done_step).await.unwrap();
    let done_step_id = done_step.id.unwrap();

    let cmd = WorkflowShowCommand {
        id: wf_id.to_string(),
    };
    let detail = cmd.execute_detail(&services).await.unwrap();
    let json = serde_json::to_value(&detail).unwrap();

    let mut steps = json["steps"].as_array().unwrap().clone();
    steps.sort_by_key(|step| step["name"].as_str().unwrap().to_string());
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["id"], done_step_id.to_string());
    assert_eq!(steps[0]["name"], "done");
    assert_eq!(steps[1]["id"], review_step_id.to_string());
    assert_eq!(steps[1]["name"], "review");
}

#[tokio::test]
async fn test_list_workflows_full_returns_all_workflows() {
    let services = mock_services();
    let id1 = create_workflow(&services, "WF Alpha", None).await;
    let id2 = create_workflow(&services, "WF Beta", Some("Beta desc")).await;
    let id3 = create_workflow(&services, "WF Gamma", Some("Gamma desc")).await;

    let workflows = services.workflows().list_workflows_full().await.unwrap();

    assert_eq!(workflows.len(), 3);
    let ids: Vec<vertebrae_core::WorkflowId> = workflows.iter().filter_map(|w| w.id).collect();
    assert!(ids.contains(&tid(&id1)));
    assert!(ids.contains(&tid(&id2)));
    assert!(ids.contains(&tid(&id3)));
}
