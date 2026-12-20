use super::mock::mock_services;
use super::{add_section, create_task, exec_json};
use crate::mock::id as tid;
use vertebrae_cli::commands::add::AddCommand;
use vertebrae_cli::commands::blockers::BlockersCommand;
use vertebrae_cli::commands::delete::DeleteCommand;
use vertebrae_cli::commands::depend::DependCommand;
use vertebrae_cli::commands::list::ListCommand;
use vertebrae_cli::commands::path::PathCommand;
use vertebrae_cli::commands::ready::ReadyCommand;
use vertebrae_cli::commands::r#ref::RefCommand;
use vertebrae_cli::commands::section::SectionCommand;
use vertebrae_cli::commands::show::ShowCommand;
use vertebrae_cli::commands::undepend::UndependCommand;
use vertebrae_cli::commands::update::UpdateCommand;
use vertebrae_cli::commands::workflow::{
    WorkflowAssignCommand, WorkflowCommand, WorkflowListCommand, WorkflowUnassignCommand,
};
use vertebrae_cli::commands::{Command, CommandResult};
use vertebrae_core::{CreateWorkflowOptions, Level, Priority, SectionType, Step};

#[tokio::test]
async fn task_crud_dispatch_and_json_contracts() {
    let services = mock_services();

    let add_json = exec_json(
        Command::Add(AddCommand {
            title: "Parent Epic".into(),
            level: Some(Level::Epic),
            priority: Some(Priority::High),
            tags: vec!["backend".into(), "api".into()],
            description: Some("Root".into()),
            ..Default::default()
        }),
        &services,
    )
    .await;
    assert_eq!(add_json["command"], "add");
    assert_eq!(add_json["status"], "created");
    assert!(add_json.get("output").is_none());
    let parent_id = add_json["task_id"].as_str().unwrap().to_string();

    let child_msg = Command::Add(AddCommand {
        title: "Child Task 🚀 日本語".into(),
        level: Some(Level::Task),
        tags: vec!["unicode-🏷️".into()],
        parent: Some(parent_id.clone()),
        ..Default::default()
    })
    .execute(&services)
    .await
    .unwrap();
    assert!(child_msg.to_string().starts_with("Created task: "));
    let child_id = child_msg
        .to_string()
        .trim_start_matches("Created task: ")
        .to_string();

    assert!(AddCommand::default().execute(&services).await.is_err());

    let show_json = exec_json(
        Command::Show(ShowCommand {
            id: child_id.clone(),
        }),
        &services,
    )
    .await;
    assert_eq!(show_json["title"], "Child Task 🚀 日本語");
    assert_eq!(show_json["parent"]["id"], parent_id);
    assert!(show_json.get("output").is_none());

    let list_json = exec_json(Command::List(ListCommand::default()), &services).await;
    assert_eq!(list_json.as_array().unwrap().len(), 2);
    assert!(list_json.to_string().contains("Child Task 🚀 日本語"));

    let wf_id = services
        .create_workflow(CreateWorkflowOptions::new("Flow", vec![]))
        .await
        .unwrap();
    let step = services
        .create_step(&Step::new("Draft", wf_id))
        .await
        .unwrap();
    let step_id = step.id.unwrap();
    WorkflowAssignCommand {
        task_id: child_id.clone(),
        workflow_id: wf_id.to_string(),
    }
    .execute(&services)
    .await
    .unwrap();
    services
        .set_current_step(tid(&child_id), step_id)
        .await
        .unwrap();

    let filtered = ListCommand {
        step: Some(step_id.to_string()),
        ..Default::default()
    }
    .execute(&services)
    .await
    .unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, child_id);

    let wf_list_json = exec_json(
        Command::Workflow(WorkflowCommand::List(WorkflowListCommand {})),
        &services,
    )
    .await;
    assert!(
        wf_list_json
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["name"] == "Flow")
    );

    WorkflowUnassignCommand {
        task_id: child_id.clone(),
    }
    .execute(&services)
    .await
    .unwrap();

    let upd = Command::Update(UpdateCommand {
        id: child_id.clone(),
        title: Some("Renamed Child".into()),
        ..Default::default()
    })
    .execute(&services)
    .await
    .unwrap();
    assert!(upd.to_string().contains(&child_id));

    let del = Command::Delete(DeleteCommand {
        id: parent_id.clone(),
        cascade: true,
        force: true,
    })
    .execute(&services)
    .await
    .unwrap();
    assert!(matches!(del, CommandResult::Message(_)));
    assert!(
        ShowCommand { id: child_id }
            .execute(&services)
            .await
            .is_err()
    );
    assert!(
        DeleteCommand {
            id: vertebrae_core::fixture_id("missing"),
            cascade: false,
            force: true,
        }
        .execute(&services)
        .await
        .is_err()
    );
}

#[tokio::test]
async fn dependencies_blockers_path_ready_sections_and_refs_lifecycle() {
    let services = mock_services();
    let a = create_task(&services, "Task A").await;
    let b = create_task(&services, "Task B").await;
    let c = create_task(&services, "Task C").await;
    let d = create_task(&services, "Task D").await;

    DependCommand {
        id: b.clone(),
        blocker_id: a.clone(),
    }
    .execute(&services)
    .await
    .unwrap();
    DependCommand {
        id: b.clone(),
        blocker_id: a.clone(),
    }
    .execute(&services)
    .await
    .unwrap();
    DependCommand {
        id: c.clone(),
        blocker_id: b.clone(),
    }
    .execute(&services)
    .await
    .unwrap();

    assert!(
        DependCommand {
            id: a.clone(),
            blocker_id: a.clone()
        }
        .execute(&services)
        .await
        .is_err()
    );
    assert!(
        DependCommand {
            id: a.clone(),
            blocker_id: vertebrae_core::fixture_id("ghost"),
        }
        .execute(&services)
        .await
        .is_err()
    );

    let blockers = BlockersCommand {
        id: c.clone(),
        all: false,
        depth: None,
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(!blockers.blockers.is_empty());

    let path = PathCommand {
        from_id: a.clone(),
        to_id: c.clone(),
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(path.to_string().contains(&a) && path.to_string().contains(&c));

    let no_path = PathCommand {
        from_id: a.clone(),
        to_id: d.clone(),
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(no_path.path.is_none());

    let self_path = PathCommand {
        from_id: a.clone(),
        to_id: a.clone(),
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(self_path.path.is_some());

    let ready = ReadyCommand {}.execute(&services).await.unwrap();
    let ready_ids: Vec<String> = ready
        .backlog_ready
        .iter()
        .map(|t| t.id.to_string())
        .collect();
    assert!(ready_ids.contains(&a) && ready_ids.contains(&d));
    assert!(!ready_ids.contains(&b));

    UndependCommand {
        id: b.clone(),
        blocker_id: a.clone(),
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(
        BlockersCommand {
            id: b.clone(),
            all: false,
            depth: None
        }
        .execute(&services)
        .await
        .unwrap()
        .blockers
        .is_empty()
    );

    add_section(&services, &a, SectionType::Goal, "First goal").await;
    add_section(&services, &a, SectionType::Goal, "Replaced goal").await;
    add_section(&services, &a, SectionType::ChecklistItem, "Item 1").await;
    add_section(&services, &a, SectionType::Constraint, "Keep fast").await;
    assert!(
        SectionCommand {
            id: a.clone(),
            section_type: SectionType::Goal,
            content: "".into(),
        }
        .execute(&services)
        .await
        .is_err()
    );
    assert!(
        SectionCommand {
            id: vertebrae_core::fixture_id("missing"),
            section_type: SectionType::Goal,
            content: "x".into(),
        }
        .execute(&services)
        .await
        .is_err()
    );

    RefCommand {
        id: a.clone(),
        file_spec: "src/lib.rs:10-20".into(),
        name: Some("entry".into()),
        description: Some("main entry".into()),
    }
    .execute(&services)
    .await
    .unwrap();

    let detail = ShowCommand { id: a }.execute(&services).await.unwrap();
    assert_eq!(detail.code_refs.len(), 1);
    assert!(detail.sections.iter().any(|s| s.content == "Replaced goal"));
    assert!(!detail.sections.iter().any(|s| s.content == "First goal"));
}
