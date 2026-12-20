use super::*;
use crate::commands::test_support::{
    build_app_with_services, build_app_without_services, test_scope,
};
use crate::events::ProjectScope;
use crate::types::{TaskFilterOptions, UpdateTaskOptions};
use tauri::{Manager, State};
use vertebrae_core::{CodeRef, CreateTaskOptions, Level, Priority, Task};

async fn new_task(state: &State<'_, AppState>, title: &str) -> String {
    create_task(state.clone(), test_scope(), title.into(), None, None, None)
        .await
        .unwrap()
}

async fn fetch(state: &State<'_, AppState>, id: &str) -> Task {
    get_task(state.clone(), id.into(), None).await.unwrap()
}

async fn add_item(state: &State<'_, AppState>, id: &str, kind: &str, content: &str) {
    add_section(
        state.clone(),
        test_scope(),
        id.into(),
        kind.into(),
        Some(content.into()),
    )
    .await
    .unwrap();
}

fn code_ref(path: &str) -> CodeRef {
    CodeRef {
        path: path.into(),
        line_start: None,
        line_end: None,
        name: None,
        description: None,
    }
}

#[tokio::test]
async fn commands_without_project_return_error() {
    let app = build_app_without_services();
    let state: State<'_, AppState> = app.state();

    let err = list_tasks(state.clone(), None, None).await.unwrap_err();
    assert!(err.message.contains("No project selected"));

    assert!(get_task(state.clone(), "id".into(), None).await.is_err());

    let scope = ProjectScope {
        project_id: "a".into(),
        connection_id: "test".into(),
    };
    assert!(create_task(state, scope, "Test".into(), None, None, None)
        .await
        .is_err());
}

#[tokio::test]
async fn create_task_rejects_a_retired_connection() {
    let app = build_app_with_services();
    let state = app.state::<AppState>();
    let client =
        vertebrae_sacrum_client::GraphqlClient::new(vertebrae_sacrum_client::SacrumConfig::new(
            "http://localhost".into(),
            "token".into(),
            vertebrae_core::fixture_id("mock-project"),
        ));
    *state.sacrum_client.write().await = Some(std::sync::Arc::new(client));

    let scope = ProjectScope {
        connection_id: "retired".into(),
        ..test_scope()
    };
    let err = create_task(state, scope, "Task".into(), None, None, None)
        .await
        .unwrap_err();
    assert!(err.message.contains("retired connection"));
}

#[tokio::test]
async fn create_task_handles_valid_and_invalid_inputs() {
    let app = build_app_with_services();
    let state: State<'_, AppState> = app.state();

    let basic = new_task(&state, "My Task").await;
    assert!(!basic.is_empty());

    let epic = create_task(
        state.clone(),
        test_scope(),
        "Epic Task".into(),
        Some("Description".into()),
        Some("epic".into()),
        None,
    )
    .await
    .unwrap();
    assert!(!epic.is_empty());

    let parent_id = new_task(&state, "Parent").await;
    let child_id = create_task(
        state.clone(),
        test_scope(),
        "Child".into(),
        None,
        None,
        Some(parent_id),
    )
    .await
    .unwrap();
    assert!(!child_id.is_empty());

    for (title, level, expected_err) in [
        ("Bad", "invalid_level", Some("Invalid level")),
        ("Orphan", "nonexistent", None),
    ] {
        let err = create_task(
            state.clone(),
            test_scope(),
            title.into(),
            None,
            Some(level.into()),
            None,
        )
        .await
        .unwrap_err();
        if let Some(msg) = expected_err {
            assert!(err.message.contains(msg));
        }
    }
}

#[tokio::test]
async fn get_and_list_tasks() {
    let app = build_app_with_services();
    let state: State<'_, AppState> = app.state();

    assert!(get_task(state.clone(), "nonexistent".into(), None)
        .await
        .is_err());

    let id = create_task(
        state.clone(),
        test_scope(),
        "Detail Task".into(),
        Some("desc".into()),
        Some("epic".into()),
        None,
    )
    .await
    .unwrap();
    let task = fetch(&state, &id).await;
    assert_eq!(task.title, "Detail Task");
    assert_eq!(task.id.to_string(), id);

    create_task(
        state.clone(),
        test_scope(),
        "A Task".into(),
        None,
        Some("task".into()),
        None,
    )
    .await
    .unwrap();

    assert_eq!(
        list_tasks(state.clone(), None, None).await.unwrap().len(),
        2
    );

    let filter = TaskFilterOptions {
        levels: Some(vec![Level::Epic]),
        ..Default::default()
    };
    let filtered = list_tasks(state, Some(filter), None).await.unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].title, "Detail Task");
}

#[tokio::test]
async fn delete_task_removes_single_cascade_and_rejects_missing() {
    let app = build_app_with_services();
    let state: State<'_, AppState> = app.state();

    assert!(
        delete_task(state.clone(), test_scope(), "nonexistent".into(), false)
            .await
            .is_err()
    );

    let doomed = new_task(&state, "Doomed").await;
    delete_task(state.clone(), test_scope(), doomed.clone(), false)
        .await
        .unwrap();
    assert!(get_task(state.clone(), doomed, None).await.is_err());

    let parent_id = new_task(&state, "Parent").await;
    create_task(
        state.clone(),
        test_scope(),
        "Child".into(),
        None,
        None,
        Some(parent_id.clone()),
    )
    .await
    .unwrap();
    delete_task(state.clone(), test_scope(), parent_id, true)
        .await
        .unwrap();
    assert!(list_tasks(state, None, None).await.unwrap().is_empty());
}

#[tokio::test]
async fn update_task_applies_fields_and_rejects_missing() {
    let app = build_app_with_services();
    let state = app.state::<AppState>();
    let services = state.services.read().await.clone().unwrap();
    let id = services
        .create_task(CreateTaskOptions::new("Original"))
        .await
        .unwrap();

    for (opts, expected_title, expected_priority) in [
        (
            UpdateTaskOptions {
                title: Some("New".into()),
                ..Default::default()
            },
            "New",
            None,
        ),
        (
            UpdateTaskOptions {
                priority: Some(Some("high".into())),
                ..Default::default()
            },
            "New",
            Some(Priority::High),
        ),
        (
            UpdateTaskOptions {
                priority: Some(None),
                ..Default::default()
            },
            "New",
            None,
        ),
    ] {
        update_task(state.clone(), test_scope(), id.to_string(), opts)
            .await
            .unwrap();
        let task = services.get_task(id).await.unwrap();
        assert_eq!(task.title, expected_title);
        assert_eq!(task.priority, expected_priority);
    }

    let missing_opts = UpdateTaskOptions {
        title: Some("New".into()),
        ..Default::default()
    };
    assert!(
        update_task(state, test_scope(), "nonexistent".into(), missing_opts)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn parent_and_dependency_relations() {
    let app = build_app_with_services();
    let state: State<'_, AppState> = app.state();
    let a = new_task(&state, "A").await;
    let b = new_task(&state, "B").await;

    set_parent(state.clone(), test_scope(), b.clone(), a.clone())
        .await
        .unwrap();
    assert_eq!(
        fetch(&state, &b).await.parent_id.map(|id| id.to_string()),
        Some(a.clone())
    );

    remove_parent(state.clone(), test_scope(), b.clone())
        .await
        .unwrap();
    assert_eq!(fetch(&state, &b).await.parent_id, None);

    add_dependency(state.clone(), test_scope(), a.clone(), b.clone())
        .await
        .unwrap();
    assert!(fetch(&state, &a)
        .await
        .dependency_ids
        .contains(&b.parse().unwrap()));

    remove_dependency(state.clone(), test_scope(), a.clone(), b.clone())
        .await
        .unwrap();
    assert!(!fetch(&state, &a)
        .await
        .dependency_ids
        .contains(&b.parse().unwrap()));

    sync_dependencies(state.clone(), test_scope(), a.clone(), vec![b.clone()])
        .await
        .unwrap();
    assert_eq!(
        fetch(&state, &a).await.dependency_ids,
        vec![b.parse().unwrap()]
    );

    sync_dependencies(state.clone(), test_scope(), a.clone(), vec![])
        .await
        .unwrap();
    assert!(fetch(&state, &a).await.dependency_ids.is_empty());

    assert!(
        set_parent(state.clone(), test_scope(), a.clone(), "nonexistent".into())
            .await
            .is_err()
    );
    assert!(
        add_dependency(state.clone(), test_scope(), a.clone(), "nonexistent".into())
            .await
            .is_err()
    );
    assert!(
        sync_dependencies(state, test_scope(), a, vec!["nonexistent".into()])
            .await
            .is_err()
    );
}

#[tokio::test]
async fn section_crud_and_checklist_toggle() {
    let app = build_app_with_services();
    let state: State<'_, AppState> = app.state();
    let id = new_task(&state, "Task").await;

    add_item(&state, &id, "checklist_item", "Do the thing").await;
    let task = fetch(&state, &id).await;
    assert_eq!(task.sections.len(), 1);
    assert_eq!(task.sections[0].content, "Do the thing");

    edit_section(
        state.clone(),
        test_scope(),
        id.clone(),
        "checklist_item".into(),
        0,
        "Updated content".into(),
    )
    .await
    .unwrap();
    assert_eq!(
        fetch(&state, &id).await.sections[0].content,
        "Updated content"
    );

    toggle_section_done(
        state.clone(),
        test_scope(),
        id.clone(),
        "checklist_item".into(),
        0,
    )
    .await
    .unwrap();
    assert_eq!(fetch(&state, &id).await.sections[0].done, Some(true));

    remove_section(
        state.clone(),
        test_scope(),
        id.clone(),
        "checklist_item".into(),
        0,
    )
    .await
    .unwrap();
    assert!(fetch(&state, &id).await.sections.is_empty());
}

#[tokio::test]
async fn update_task_applies_tag_changes() {
    let app = build_app_with_services();
    let state: State<'_, AppState> = app.state();
    let services = state.services.read().await.clone().unwrap();
    let id = services
        .create_task(vertebrae_core::CreateTaskOptions::new("Task".to_string()).with_tag("old"))
        .await
        .unwrap();

    let opts = crate::types::UpdateTaskOptions {
        add_tags: vec!["ui".to_string()],
        remove_tags: vec!["old".to_string()],
        ..Default::default()
    };
    update_task(state, test_scope(), id.clone().to_string(), opts)
        .await
        .unwrap();

    let task = services.get_task(id).await.unwrap();
    assert_eq!(task.tags, vec!["ui".to_string()]);
}

#[test]
fn update_options_read_null_as_clear_and_absent_as_unchanged() {
    let cleared: crate::types::UpdateTaskOptions = serde_json::from_str(
        r#"{"title":null,"description":null,"priority":null,"level":null,"archived":null,"worktree":null}"#,
    )
    .unwrap();
    let untouched: crate::types::UpdateTaskOptions = serde_json::from_str("{}").unwrap();

    assert_eq!(cleared.priority, Some(None));
    assert_eq!(cleared.description, Some(None));
    assert_eq!(untouched.priority, None);
    assert_eq!(untouched.description, None);
}

#[tokio::test]
async fn toggle_section_done_toggles_only_the_named_section_type() {
    let app = build_app_with_services();
    let state: State<'_, AppState> = app.state();
    let id = new_task(&state, "Task").await;

    for section_type in ["checklist_item", "testing_criterion"] {
        add_item(&state, &id, section_type, "Do it").await;
    }

    toggle_section_done(
        state.clone(),
        test_scope(),
        id.clone(),
        "testing_criterion".into(),
        0,
    )
    .await
    .unwrap();

    let task = fetch(&state, &id).await;
    let done = |section_type: vertebrae_core::SectionType| {
        task.sections
            .iter()
            .find(|section| section.section_type == section_type)
            .and_then(|section| section.done)
    };
    assert_eq!(
        done(vertebrae_core::SectionType::TestingCriterion),
        Some(true)
    );
    assert_ne!(done(vertebrae_core::SectionType::ChecklistItem), Some(true));
}

#[tokio::test]
async fn swap_sections_exchanges_the_two_orders() {
    let app = build_app_with_services();
    let state: State<'_, AppState> = app.state();
    let id = new_task(&state, "Task").await;

    for content in ["First", "Second"] {
        add_item(&state, &id, "constraint", content).await;
    }

    swap_sections(
        state.clone(),
        test_scope(),
        id.clone(),
        "constraint".into(),
        (0, 1),
    )
    .await
    .unwrap();

    let task = fetch(&state, &id).await;
    let mut constraints: Vec<_> = task
        .sections
        .iter()
        .map(|section| (section.order, section.content.as_str()))
        .collect();
    constraints.sort();
    assert_eq!(constraints, vec![(Some(0), "Second"), (Some(1), "First")]);
}

#[tokio::test]
async fn section_type_validation() {
    let app = build_app_with_services();
    let state: State<'_, AppState> = app.state();
    let id = new_task(&state, "Task").await;

    let err = add_section(
        state.clone(),
        test_scope(),
        id.clone(),
        "bad_type".into(),
        None,
    )
    .await
    .unwrap_err();
    assert!(err.message.contains("invalid section type"));
    assert!(edit_section(
        state.clone(),
        test_scope(),
        id.clone(),
        "bad_type".into(),
        0,
        "x".into()
    )
    .await
    .is_err());
    assert!(remove_section(
        state.clone(),
        test_scope(),
        id.clone(),
        "bad_type".into(),
        0
    )
    .await
    .is_err());

    for section_type in [
        "goal",
        "context",
        "current_behavior",
        "desired_behavior",
        "checklist_item",
        "testing_criterion",
        "anti_pattern",
        "failure_test",
        "constraint",
    ] {
        add_item(&state, &id, section_type, "content").await;
    }
    assert_eq!(fetch(&state, &id).await.sections.len(), 9);
}

#[tokio::test]
async fn code_refs_crud() {
    let app = build_app_with_services();
    let state: State<'_, AppState> = app.state();
    let id = new_task(&state, "Task").await;

    add_code_ref(
        state.clone(),
        test_scope(),
        id.clone(),
        CodeRef {
            name: Some("main fn".into()),
            ..code_ref("src/main.rs")
        },
    )
    .await
    .unwrap();
    let task = fetch(&state, &id).await;
    assert_eq!(task.code_refs.len(), 1);
    assert_eq!(task.code_refs[0].path, "src/main.rs");

    replace_code_refs(
        state.clone(),
        test_scope(),
        id.clone(),
        vec![CodeRef {
            line_start: Some(10),
            line_end: Some(20),
            name: Some("lib".into()),
            ..code_ref("src/lib.rs")
        }],
    )
    .await
    .unwrap();
    let task = fetch(&state, &id).await;
    assert_eq!(task.code_refs.len(), 1);
    assert_eq!(task.code_refs[0].path, "src/lib.rs");

    remove_code_refs(state.clone(), test_scope(), id.clone(), None)
        .await
        .unwrap();
    assert!(fetch(&state, &id).await.code_refs.is_empty());

    for path in ["a.rs", "b.rs", "c.rs"] {
        add_code_ref(state.clone(), test_scope(), id.clone(), code_ref(path))
            .await
            .unwrap();
    }
    remove_code_refs(state.clone(), test_scope(), id.clone(), Some(vec![1]))
        .await
        .unwrap();
    let paths: Vec<_> = fetch(&state, &id)
        .await
        .code_refs
        .into_iter()
        .map(|r| r.path)
        .collect();
    assert_eq!(paths, ["a.rs", "c.rs"]);
}

#[tokio::test]
async fn criterion_refs_crud() {
    let app = build_app_with_services();
    let state: State<'_, AppState> = app.state();
    let id = new_task(&state, "Task").await;

    let err = add_criterion_ref(
        state.clone(),
        test_scope(),
        id.clone(),
        0,
        "test.rs".into(),
        None,
        None,
    )
    .await
    .unwrap_err();
    assert!(err.message.contains("Testing criterion section"));

    add_item(&state, &id, "testing_criterion", "It should work").await;
    add_criterion_ref(
        state.clone(),
        test_scope(),
        id.clone(),
        0,
        "tests/test.rs".into(),
        Some(10),
        Some("test_fn".into()),
    )
    .await
    .unwrap();
    let task = fetch(&state, &id).await;
    assert_eq!(task.sections[0].refs.len(), 1);
    assert_eq!(task.sections[0].refs[0].path, "tests/test.rs");
}
