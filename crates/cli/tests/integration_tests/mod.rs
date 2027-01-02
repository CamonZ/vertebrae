mod add_tests;
mod artifact_tests;
mod basic_tests;
mod checklist_tests;
mod delete_tests;
mod flow_validate_tests;
mod location_tests;
mod place_tests;
mod placement_explanation_tests;
use vertebrae_sacrum_client::test_support as mock;
mod ready_tests;
mod refs_tests;
mod requirements_tests;
mod resolve_ids_tests;
mod run_wait_tests;
mod run_workflow_tests;
mod sections_tests;
mod show_tests;
mod step_tests;
mod update_tests;
mod upgrade_tests;
mod workflow_cmd_tests;

pub async fn create_task(services: &vertebrae_sacrum_client::GraphqlClient, title: &str) -> String {
    vertebrae_cli::commands::add::AddCommand {
        title: title.to_string(),
        ..Default::default()
    }
    .execute(services)
    .await
    .unwrap()
}

pub async fn add_section(
    services: &vertebrae_sacrum_client::GraphqlClient,
    task_id: &str,
    section_type: vertebrae_core::SectionType,
    content: &str,
) {
    vertebrae_cli::commands::section::SectionCommand {
        id: task_id.to_string(),
        section_type,
        content: content.to_string(),
    }
    .execute(services)
    .await
    .unwrap();
}

pub async fn exec_json(
    cmd: vertebrae_cli::commands::Command,
    services: &vertebrae_sacrum_client::GraphqlClient,
) -> serde_json::Value {
    match cmd.execute_json(services).await.unwrap() {
        vertebrae_cli::commands::CommandResult::Json(v) => v,
        other => panic!("expected json output, got {other}"),
    }
}
