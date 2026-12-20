use super::exec_json;
use super::mock::mock_services;
use vertebrae_cli::commands::Command;
use vertebrae_cli::commands::workflow::{
    WorkflowAddCommand, WorkflowCommand, WorkflowImportCommand, WorkflowListCommand,
    WorkflowShowCommand, WorkflowUpdateCommand,
};
use vertebrae_core::{CreateWorkflowOptions, Step, StepKind};

#[tokio::test]
async fn workflow_add_list_show_update_and_json_contracts() {
    let services = mock_services();

    let empty = WorkflowListCommand {}.execute(&services).await.unwrap();
    assert!(empty.contains("No workflows"));
    assert!(services.list_workflows().await.unwrap().is_empty());

    let add_out = WorkflowAddCommand {
        name: "Delivery".into(),
        description: Some("End-to-end".into()),
        steps: vec![
            vertebrae_cli::workflow::parse_step("Plan:opus").unwrap(),
            vertebrae_cli::workflow::parse_step("Build:sonnet").unwrap(),
        ],
        kanban_column: Some("in_progress".into()),
        factory_name: Some("Core Factory".into()),
        default: true,
        ..Default::default()
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(add_out.contains("Created workflow"));

    let wf_id = WorkflowAddCommand {
        name: "Backlog".into(),
        ..Default::default()
    }
    .execute_result(&services)
    .await
    .unwrap();

    let list = Command::Workflow(WorkflowCommand::List(WorkflowListCommand {}))
        .execute(&services)
        .await
        .unwrap()
        .to_string();
    assert!(list.contains("Delivery") && list.contains("Backlog"));
    assert_eq!(services.list_workflows().await.unwrap().len(), 2);

    let finish = services
        .create_step(&Step::new("Done", wf_id.parse().unwrap()).with_kind(StepKind::Finish))
        .await
        .unwrap();

    let show_text = Command::Workflow(WorkflowCommand::Show(WorkflowShowCommand {
        id: wf_id.clone(),
    }))
    .execute(&services)
    .await
    .unwrap()
    .to_string();
    assert!(show_text.contains("Backlog") && show_text.contains("Default: No"));
    assert!(!show_text.contains("Terminal"));

    let show_json = exec_json(
        Command::Workflow(WorkflowCommand::Show(WorkflowShowCommand {
            id: wf_id.clone(),
        })),
        &services,
    )
    .await;
    assert_eq!(show_json["steps"][0]["id"], finish.id.unwrap().to_string());

    Command::Workflow(WorkflowCommand::Update(WorkflowUpdateCommand {
        id: wf_id.clone(),
        name: Some("Triage".into()),
        description: Some("Updated desc".into()),
        kanban_column: Some("todo".into()),
        factory_name: Some("Factory B".into()),
        default: true,
        ..Default::default()
    }))
    .execute(&services)
    .await
    .unwrap();

    let updated_show = WorkflowShowCommand { id: wf_id.clone() }
        .execute(&services)
        .await
        .unwrap();
    assert!(
        updated_show.contains("Triage")
            && updated_show.contains("Default: Yes")
            && updated_show.contains("Factory Name: Factory B")
    );

    WorkflowUpdateCommand {
        id: wf_id.clone(),
        factory_name: Some("".into()),
        no_default: true,
        ..Default::default()
    }
    .execute(&services)
    .await
    .unwrap();
    let cleared = WorkflowShowCommand { id: wf_id.clone() }
        .execute(&services)
        .await
        .unwrap();
    assert!(cleared.contains("Default: No") && !cleared.contains("Factory Name:"));

    assert!(
        WorkflowUpdateCommand {
            id: wf_id,
            ..Default::default()
        }
        .execute(&services)
        .await
        .is_err()
    );
    assert!(
        WorkflowShowCommand {
            id: vertebrae_core::fixture_id("missing-wf")
        }
        .execute(&services)
        .await
        .is_err()
    );
}

#[tokio::test]
async fn workflow_import_dry_run_and_commit() {
    let services = mock_services();
    let _ = services
        .create_workflow(CreateWorkflowOptions::new("Existing", vec![]))
        .await
        .unwrap();

    let dir = std::env::temp_dir().join(format!("vtb-wf-import-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let bundle_path = dir.join("bundle.json");
    let mut bundle = vertebrae_core::WorkflowBundleManifest::empty();
    let mut workflow = vertebrae_core::WorkflowManifest::new("imported", "Imported Flow");
    workflow
        .steps
        .push(vertebrae_core::StepManifest::new("start", "Start"));
    bundle.workflows.push(workflow);
    std::fs::write(&bundle_path, serde_json::to_vec(&bundle).unwrap()).unwrap();

    let dry = WorkflowImportCommand {
        input: bundle_path.clone(),
        dry_run: true,
    }
    .execute_json(&services)
    .await
    .unwrap();
    assert_eq!(dry["status"], "dry-run");
    assert_eq!(services.list_workflows().await.unwrap().len(), 1);

    let commit = WorkflowImportCommand {
        input: bundle_path,
        dry_run: false,
    }
    .execute_json(&services)
    .await
    .unwrap();
    assert_eq!(commit["status"], "committed");
    assert_eq!(services.list_workflows().await.unwrap().len(), 2);

    let _ = std::fs::remove_dir_all(&dir);
}
