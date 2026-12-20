use super::*;
use crate::commands::test_support::build_app_with_services;
use crate::commands::test_support::build_app_without_services;
use crate::commands::test_support::test_scope;
use tauri::Manager;

#[tokio::test]
async fn list_tasks_no_project_returns_error() {
    let app = build_app_without_services();
    let state: tauri::State<'_, AppState> = app.state();
    let result = list_tasks(state, None, None).await;
    assert!(result.is_err());
    assert!(result.unwrap_err().message.contains("No project selected"));
}

#[tokio::test]
async fn get_task_no_project_returns_error() {
    let app = build_app_without_services();
    let state: tauri::State<'_, AppState> = app.state();
    let result = get_task(state, "id".to_string(), None).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn create_task_no_project_returns_error() {
    let app = build_app_without_services();
    let state: tauri::State<'_, AppState> = app.state();
    let result = create_task(
        state,
        crate::events::ProjectScope {
            project_id: "a".into(),
            connection_id: "test".into(),
        },
        "Test".to_string(),
        None,
        None,
        None,
    )
    .await;
    assert!(result.is_err());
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
    let scope = crate::events::ProjectScope {
        connection_id: "retired".into(),
        ..test_scope()
    };
    let err = create_task(state, scope, "Task".into(), None, None, None)
        .await
        .unwrap_err();
    assert!(err.message.contains("retired connection"));
}

#[tokio::test]
async fn create_task_returns_id() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "My Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    assert!(!id.is_empty());
}

#[tokio::test]
async fn create_task_with_description_and_level() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Epic Task".to_string(),
        Some("Description".to_string()),
        Some("epic".to_string()),
        None,
    )
    .await
    .unwrap();
    assert!(!id.is_empty());
}

#[tokio::test]
async fn create_task_invalid_level_returns_error() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let result = create_task(
        state.clone(),
        test_scope(),
        "Bad".to_string(),
        None,
        Some("invalid_level".to_string()),
        None,
    )
    .await;
    assert!(result.is_err());
    assert!(result.unwrap_err().message.contains("Invalid level"));
}

#[tokio::test]
async fn create_task_with_parent() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let parent_id = create_task(
        state.clone(),
        test_scope(),
        "Parent".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let child_id = create_task(
        state.clone(),
        test_scope(),
        "Child".to_string(),
        None,
        None,
        Some(parent_id.clone()),
    )
    .await
    .unwrap();
    assert!(!child_id.is_empty());
}

#[tokio::test]
async fn create_task_with_nonexistent_parent_returns_error() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let result = create_task(
        state.clone(),
        test_scope(),
        "Orphan".to_string(),
        None,
        Some("nonexistent".to_string()),
        None,
    )
    .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn get_task_returns_task_details() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Detail Task".to_string(),
        Some("desc".to_string()),
        None,
        None,
    )
    .await
    .unwrap();
    let task = get_task(state, id.clone(), None).await.unwrap();
    assert_eq!(task.title, "Detail Task");
    assert_eq!(task.id.to_string(), id);
}

#[tokio::test]
async fn get_task_nonexistent_returns_error() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let result = get_task(state, "nonexistent".to_string(), None).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn list_tasks_returns_created_tasks() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    create_task(
        state.clone(),
        test_scope(),
        "Task 1".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    create_task(
        state.clone(),
        test_scope(),
        "Task 2".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let tasks = list_tasks(state, None, None).await.unwrap();
    assert_eq!(tasks.len(), 2);
}

#[tokio::test]
async fn list_tasks_with_filter() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    create_task(
        state.clone(),
        test_scope(),
        "An Epic".to_string(),
        None,
        Some("epic".to_string()),
        None,
    )
    .await
    .unwrap();
    create_task(
        state.clone(),
        test_scope(),
        "A Task".to_string(),
        None,
        Some("task".to_string()),
        None,
    )
    .await
    .unwrap();
    let filter = crate::types::TaskFilterOptions {
        levels: Some(vec![vertebrae_core::Level::Epic]),
        ..Default::default()
    };
    let tasks = list_tasks(state, Some(filter), None).await.unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].title, "An Epic");
}

#[tokio::test]
async fn delete_task_removes_task() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Doomed".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    delete_task(state.clone(), test_scope(), id.clone(), false)
        .await
        .unwrap();
    let result = get_task(state, id, None).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn delete_task_cascade() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let parent_id = create_task(
        state.clone(),
        test_scope(),
        "Parent".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let _child_id = create_task(
        state.clone(),
        test_scope(),
        "Child".to_string(),
        None,
        None,
        Some(parent_id.clone()),
    )
    .await
    .unwrap();
    delete_task(state.clone(), test_scope(), parent_id, true)
        .await
        .unwrap();
    let tasks = list_tasks(state, None, None).await.unwrap();
    assert!(tasks.is_empty());
}

#[tokio::test]
async fn delete_nonexistent_task_returns_error() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let result = delete_task(
        state.clone(),
        test_scope(),
        "nonexistent".to_string(),
        false,
    )
    .await;
    assert!(result.is_err());
}

// ========================================================================
// update_task tests
// ========================================================================

#[tokio::test]
async fn update_task_changes_title() {
    let app = build_app_with_services();
    let state = app.state::<AppState>();
    let services = state.services.read().await.clone().unwrap();
    let id = services
        .create_task(vertebrae_core::CreateTaskOptions::new(
            "Original".to_string(),
        ))
        .await
        .unwrap();

    let opts = crate::types::UpdateTaskOptions {
        title: Some("New".to_string()),
        ..Default::default()
    };
    update_task(state, test_scope(), id.clone().to_string(), opts)
        .await
        .unwrap();

    let task = services.get_task(id).await.unwrap();
    assert_eq!(task.title, "New");
}

#[tokio::test]
async fn update_task_changes_priority() {
    let app = build_app_with_services();
    let state = app.state::<AppState>();
    let services = state.services.read().await.clone().unwrap();
    let id = services
        .create_task(vertebrae_core::CreateTaskOptions::new("Task".to_string()))
        .await
        .unwrap();

    let opts = crate::types::UpdateTaskOptions {
        priority: Some(Some("high".to_string())),
        ..Default::default()
    };
    update_task(state, test_scope(), id.clone().to_string(), opts)
        .await
        .unwrap();

    let task = services.get_task(id).await.unwrap();
    assert_eq!(task.priority, Some(vertebrae_core::Priority::High));
}

#[tokio::test]
async fn update_task_clears_priority() {
    let app = build_app_with_services();
    let state = app.state::<AppState>();
    let services = state.services.read().await.clone().unwrap();
    let id = services
        .create_task(vertebrae_core::CreateTaskOptions::new("Task".to_string()))
        .await
        .unwrap();

    let opts = crate::types::UpdateTaskOptions {
        priority: Some(None),
        ..Default::default()
    };
    update_task(state, test_scope(), id.clone().to_string(), opts)
        .await
        .unwrap();

    let task = services.get_task(id).await.unwrap();
    assert_eq!(task.priority, None);
}

#[tokio::test]
async fn update_task_applies_tag_changes() {
    let app = build_app_with_services();
    let state = app.state::<AppState>();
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
    let cleared: crate::types::UpdateTaskOptions =
        serde_json::from_str(r#"{"title":null,"description":null,"priority":null,"level":null,"archived":null,"worktree":null}"#).unwrap();
    let untouched: crate::types::UpdateTaskOptions = serde_json::from_str("{}").unwrap();

    assert_eq!(cleared.priority, Some(None));
    assert_eq!(cleared.description, Some(None));
    assert_eq!(untouched.priority, None);
    assert_eq!(untouched.description, None);
}

#[tokio::test]
async fn update_task_nonexistent_returns_error() {
    let app = build_app_with_services();
    let state = app.state::<AppState>();
    let opts = crate::types::UpdateTaskOptions {
        title: Some("New".to_string()),
        ..Default::default()
    };
    let result = update_task(state, test_scope(), "nonexistent".into(), opts).await;
    assert!(result.is_err());
}

// ========================================================================
// Relationship tests
// ========================================================================

#[tokio::test]
async fn set_parent_and_get_relations() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let parent_id = create_task(
        state.clone(),
        test_scope(),
        "Parent".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let child_id = create_task(
        state.clone(),
        test_scope(),
        "Child".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    set_parent(
        state.clone(),
        test_scope(),
        child_id.clone(),
        parent_id.clone(),
    )
    .await
    .unwrap();

    let child = get_task(state, child_id, None).await.unwrap();
    assert_eq!(child.parent_id.map(|id| id.to_string()), Some(parent_id));
}

#[tokio::test]
async fn remove_parent_clears_relation() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let parent_id = create_task(
        state.clone(),
        test_scope(),
        "Parent".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let child_id = create_task(
        state.clone(),
        test_scope(),
        "Child".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    set_parent(state.clone(), test_scope(), child_id.clone(), parent_id)
        .await
        .unwrap();
    remove_parent(state.clone(), test_scope(), child_id.clone())
        .await
        .unwrap();

    let child = get_task(state, child_id, None).await.unwrap();
    assert_eq!(child.parent_id, None);
}

#[tokio::test]
async fn add_and_remove_dependency() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let task_a = create_task(
        state.clone(),
        test_scope(),
        "A".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let task_b = create_task(
        state.clone(),
        test_scope(),
        "B".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    add_dependency(state.clone(), test_scope(), task_a.clone(), task_b.clone())
        .await
        .unwrap();
    let task = get_task(state.clone(), task_a.clone(), None).await.unwrap();
    assert!(task.dependency_ids.contains(&task_b.parse().unwrap()));

    remove_dependency(state.clone(), test_scope(), task_a.clone(), task_b.clone())
        .await
        .unwrap();
    let task = get_task(state, task_a, None).await.unwrap();
    assert!(!task.dependency_ids.contains(&task_b.parse().unwrap()));
}

#[tokio::test]
async fn sync_dependencies_replaces_dependency_set() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let task_a = create_task(
        state.clone(),
        test_scope(),
        "A".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let task_b = create_task(
        state.clone(),
        test_scope(),
        "B".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    sync_dependencies(
        state.clone(),
        test_scope(),
        task_a.clone(),
        vec![task_b.clone()],
    )
    .await
    .unwrap();
    let task = get_task(state.clone(), task_a.clone(), None).await.unwrap();
    assert_eq!(task.dependency_ids, vec![task_b.parse().unwrap()]);

    sync_dependencies(state.clone(), test_scope(), task_a.clone(), vec![])
        .await
        .unwrap();
    let task = get_task(state, task_a, None).await.unwrap();
    assert!(task.dependency_ids.is_empty());
}

#[tokio::test]
async fn sync_dependencies_nonexistent_returns_error() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let task_id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    let result = sync_dependencies(
        state.clone(),
        test_scope(),
        task_id,
        vec!["nonexistent".to_string()],
    )
    .await;

    assert!(result.is_err());
}

#[tokio::test]
async fn set_parent_nonexistent_returns_error() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let task_id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let result = set_parent(
        state.clone(),
        test_scope(),
        task_id,
        "nonexistent".to_string(),
    )
    .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn add_dependency_nonexistent_returns_error() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let task_id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let result = add_dependency(
        state.clone(),
        test_scope(),
        task_id,
        "nonexistent".to_string(),
    )
    .await;
    assert!(result.is_err());
}

// ========================================================================
// Section tests
// ========================================================================

#[tokio::test]
async fn add_section_to_task() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    add_section(
        state.clone(),
        test_scope(),
        id.clone(),
        "checklist_item".to_string(),
        Some("Do the thing".to_string()),
    )
    .await
    .unwrap();

    let task = get_task(state, id, None).await.unwrap();
    assert_eq!(task.sections.len(), 1);
    assert_eq!(task.sections[0].content, "Do the thing");
}

#[tokio::test]
async fn add_section_invalid_type_returns_error() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let result = add_section(
        state.clone(),
        test_scope(),
        id,
        "bad_type".to_string(),
        None,
    )
    .await;
    assert!(result.is_err());
    assert!(result.unwrap_err().message.contains("invalid section type"));
}

#[tokio::test]
async fn add_section_all_valid_types() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    let types = vec![
        "goal",
        "context",
        "current_behavior",
        "desired_behavior",
        "checklist_item",
        "testing_criterion",
        "anti_pattern",
        "failure_test",
        "constraint",
    ];
    for section_type in types {
        add_section(
            state.clone(),
            test_scope(),
            id.clone(),
            section_type.to_string(),
            Some("content".to_string()),
        )
        .await
        .unwrap();
    }

    let task = get_task(state, id, None).await.unwrap();
    assert_eq!(task.sections.len(), 9);
}

#[tokio::test]
async fn edit_section_changes_content() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    add_section(
        state.clone(),
        test_scope(),
        id.clone(),
        "checklist_item".to_string(),
        Some("Original".to_string()),
    )
    .await
    .unwrap();

    edit_section(
        state.clone(),
        test_scope(),
        id.clone(),
        "checklist_item".to_string(),
        0,
        "Updated content".to_string(),
    )
    .await
    .unwrap();

    let task = get_task(state, id, None).await.unwrap();
    assert_eq!(task.sections[0].content, "Updated content");
}

#[tokio::test]
async fn edit_section_invalid_type_returns_error() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let result = edit_section(
        state.clone(),
        test_scope(),
        id,
        "bad_type".to_string(),
        0,
        "x".to_string(),
    )
    .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn remove_section_removes_it() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    add_section(
        state.clone(),
        test_scope(),
        id.clone(),
        "checklist_item".to_string(),
        Some("Step 1".to_string()),
    )
    .await
    .unwrap();

    remove_section(
        state.clone(),
        test_scope(),
        id.clone(),
        "checklist_item".to_string(),
        0,
    )
    .await
    .unwrap();

    let task = get_task(state, id, None).await.unwrap();
    assert!(task.sections.is_empty());
}

#[tokio::test]
async fn remove_section_invalid_type_returns_error() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let result = remove_section(state.clone(), test_scope(), id, "bad_type".to_string(), 0).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn toggle_section_done_toggles_only_the_named_section_type() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    for section_type in ["checklist_item", "testing_criterion"] {
        add_section(
            state.clone(),
            test_scope(),
            id.clone(),
            section_type.to_string(),
            Some("Do it".to_string()),
        )
        .await
        .unwrap();
    }

    toggle_section_done(
        state.clone(),
        test_scope(),
        id.clone(),
        "testing_criterion".to_string(),
        0,
    )
    .await
    .unwrap();

    let task = get_task(state, id, None).await.unwrap();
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
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    for content in ["First", "Second"] {
        add_section(
            state.clone(),
            test_scope(),
            id.clone(),
            "constraint".to_string(),
            Some(content.to_string()),
        )
        .await
        .unwrap();
    }

    swap_sections(
        state.clone(),
        test_scope(),
        id.clone(),
        "constraint".to_string(),
        (0, 1),
    )
    .await
    .unwrap();

    let task = get_task(state, id, None).await.unwrap();
    let mut constraints: Vec<_> = task
        .sections
        .iter()
        .map(|section| (section.order, section.content.as_str()))
        .collect();
    constraints.sort();
    assert_eq!(constraints, vec![(Some(0), "Second"), (Some(1), "First")]);
}

// ========================================================================
// Code reference tests
// ========================================================================

#[tokio::test]
async fn add_and_replace_code_refs() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    add_code_ref(
        state.clone(),
        test_scope(),
        id.clone(),
        vertebrae_core::CodeRef {
            path: "src/main.rs".to_string(),
            line_start: None,
            line_end: None,
            name: Some("main fn".to_string()),
            description: None,
        },
    )
    .await
    .unwrap();

    let task = get_task(state.clone(), id.clone(), None).await.unwrap();
    assert_eq!(task.code_refs.len(), 1);
    assert_eq!(task.code_refs[0].path, "src/main.rs");

    // Replace with new refs
    let new_refs = vec![vertebrae_core::CodeRef {
        path: "src/lib.rs".to_string(),
        line_start: Some(10),
        line_end: Some(20),
        name: Some("lib".to_string()),
        description: None,
    }];
    replace_code_refs(state.clone(), test_scope(), id.clone(), new_refs)
        .await
        .unwrap();

    let task = get_task(state, id, None).await.unwrap();
    assert_eq!(task.code_refs.len(), 1);
    assert_eq!(task.code_refs[0].path, "src/lib.rs");
}

#[tokio::test]
async fn remove_code_refs_all() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    add_code_ref(
        state.clone(),
        test_scope(),
        id.clone(),
        vertebrae_core::CodeRef {
            path: "a.rs".to_string(),
            line_start: None,
            line_end: None,
            name: None,
            description: None,
        },
    )
    .await
    .unwrap();
    add_code_ref(
        state.clone(),
        test_scope(),
        id.clone(),
        vertebrae_core::CodeRef {
            path: "b.rs".to_string(),
            line_start: None,
            line_end: None,
            name: None,
            description: None,
        },
    )
    .await
    .unwrap();

    remove_code_refs(state.clone(), test_scope(), id.clone(), None)
        .await
        .unwrap();

    let task = get_task(state, id, None).await.unwrap();
    assert!(task.code_refs.is_empty());
}

#[tokio::test]
async fn remove_code_refs_selective_keeps_survivors() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    for path in ["a.rs", "b.rs", "c.rs"] {
        add_code_ref(
            state.clone(),
            test_scope(),
            id.clone(),
            vertebrae_core::CodeRef {
                path: path.to_string(),
                line_start: None,
                line_end: None,
                name: None,
                description: None,
            },
        )
        .await
        .unwrap();
    }

    remove_code_refs(state.clone(), test_scope(), id.clone(), Some(vec![1]))
        .await
        .unwrap();

    let task = get_task(state, id, None).await.unwrap();
    assert_eq!(
        task.code_refs
            .iter()
            .map(|code_ref| code_ref.path.as_str())
            .collect::<Vec<_>>(),
        vec!["a.rs", "c.rs"]
    );
}

#[tokio::test]
async fn add_criterion_ref_to_testing_criterion() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    // Add a testing criterion section
    add_section(
        state.clone(),
        test_scope(),
        id.clone(),
        "testing_criterion".to_string(),
        Some("It should work".to_string()),
    )
    .await
    .unwrap();

    // Add a code ref to the criterion
    add_criterion_ref(
        state.clone(),
        test_scope(),
        id.clone(),
        0,
        "tests/test.rs".to_string(),
        Some(10),
        Some("test_fn".to_string()),
    )
    .await
    .unwrap();

    let task = get_task(state, id, None).await.unwrap();
    assert_eq!(task.sections[0].refs.len(), 1);
    assert_eq!(task.sections[0].refs[0].path, "tests/test.rs");
}

#[tokio::test]
async fn add_criterion_ref_nonexistent_section_returns_error() {
    let app = build_app_with_services();
    let state: tauri::State<'_, AppState> = app.state();
    let id = create_task(
        state.clone(),
        test_scope(),
        "Task".to_string(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let result = add_criterion_ref(
        state.clone(),
        test_scope(),
        id,
        0,
        "test.rs".to_string(),
        None,
        None,
    )
    .await;
    assert!(result.is_err());
    assert!(result
        .unwrap_err()
        .message
        .contains("Testing criterion section"));
}
