use super::mock::mock_services;
use super::{add_section, create_task};
use vertebrae_cli::commands::add::AddCommand;
use vertebrae_cli::commands::criterion_ref::CriterionRefCommand;
use vertebrae_cli::commands::depend::DependCommand;
use vertebrae_cli::commands::r#ref::RefCommand;
use vertebrae_cli::commands::show::ShowCommand;
use vertebrae_cli::commands::update::UpdateCommand;
use vertebrae_cli::commands::workflow::WorkflowAssignCommand;
use vertebrae_core::{CreateWorkflowOptions, Level, Priority, SectionType, Step};

#[tokio::test]
async fn show_renders_metadata_sections_refs_relationships_and_workflow() {
    let services = mock_services();
    let parent_id = create_task(&services, "Parent Epic").await;
    let blocker_id = create_task(&services, "Blocker Task").await;

    let task_id = AddCommand {
        title: "Main Task".into(),
        level: Some(Level::Ticket),
        priority: Some(Priority::High),
        tags: vec!["rust".into(), "cli".into()],
        parent: Some(parent_id.clone()),
        depends_on: vec![blocker_id.clone()],
        description: Some("Detailed description".into()),
        ..Default::default()
    }
    .execute(&services)
    .await
    .unwrap();

    let child_id = AddCommand {
        title: "Child Task".into(),
        level: Some(Level::Task),
        parent: Some(task_id.clone()),
        ..Default::default()
    }
    .execute(&services)
    .await
    .unwrap();

    let blocked_id = create_task(&services, "Blocked Downstream").await;
    DependCommand {
        id: blocked_id.clone(),
        blocker_id: task_id.clone(),
    }
    .execute(&services)
    .await
    .unwrap();

    UpdateCommand {
        id: task_id.clone(),
        worktree: Some("feature-wt".into()),
        ..Default::default()
    }
    .execute(&services)
    .await
    .unwrap();

    add_section(&services, &task_id, SectionType::Goal, "Ship cleanly").await;
    add_section(&services, &task_id, SectionType::ChecklistItem, "Step 1").await;
    add_section(&services, &task_id, SectionType::ChecklistItem, "Step 2").await;
    add_section(
        &services,
        &task_id,
        SectionType::TestingCriterion,
        "Passes tests",
    )
    .await;
    add_section(
        &services,
        &task_id,
        SectionType::Constraint,
        "Zero warnings",
    )
    .await;

    for (loc, name) in [
        ("src/a.rs", Some("file-ref")),
        ("src/b.rs:42", None),
        ("src/c.rs:10-20", Some("range-ref")),
    ] {
        RefCommand {
            id: task_id.clone(),
            file_spec: loc.into(),
            name: name.map(str::to_string),
            description: None,
        }
        .execute(&services)
        .await
        .unwrap();
    }

    CriterionRefCommand {
        id: task_id.clone(),
        index: 1,
        file_spec: "tests/spec.rs:5-15".into(),
        name: Some("spec".into()),
        description: None,
    }
    .execute(&services)
    .await
    .unwrap();

    let wf_id = services
        .create_workflow(CreateWorkflowOptions::new("Delivery", vec![]))
        .await
        .unwrap();
    services
        .create_step(&Step::new("Plan", wf_id))
        .await
        .unwrap();
    WorkflowAssignCommand {
        task_id: task_id.clone(),
        workflow_id: wf_id.to_string(),
    }
    .execute(&services)
    .await
    .unwrap();

    let detail = ShowCommand {
        id: task_id.to_uppercase(),
    }
    .execute(&services)
    .await
    .unwrap();
    assert_eq!(detail.id, task_id);
    assert_eq!(detail.worktree.as_deref(), Some("feature-wt"));
    assert_eq!(detail.parent.as_ref().unwrap().id, parent_id);
    assert_eq!(detail.children.len(), 1);
    assert_eq!(detail.children[0].id, child_id);
    assert_eq!(detail.blocked_by.len(), 1);
    assert_eq!(detail.blocks.len(), 1);
    assert_eq!(detail.code_refs.len(), 3);

    let rendered = detail.to_string();
    for needle in [
        "Main Task",
        "Worktree: feature-wt",
        "Detailed description",
        "Ship cleanly",
        "Step 1",
        "Step 2",
        "Passes tests",
        "tests/spec.rs:5-15",
        "Zero warnings",
        "Parent Epic",
        "Child Task",
        "Blocker Task",
        "Blocked Downstream",
        "Delivery",
        "src/a.rs",
        "src/b.rs:42",
        "src/c.rs:10-20",
    ] {
        assert!(
            rendered.contains(needle),
            "missing {needle} in:\n{rendered}"
        );
    }

    let plain = ShowCommand { id: parent_id }
        .execute(&services)
        .await
        .unwrap();
    assert!(!plain.to_string().contains("Worktree:"));

    assert!(
        ShowCommand {
            id: vertebrae_core::fixture_id("missing")
        }
        .execute(&services)
        .await
        .is_err()
    );
}
