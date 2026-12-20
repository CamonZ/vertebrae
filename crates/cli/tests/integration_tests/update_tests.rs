use super::mock::mock_services;
use super::{add_section, create_task};
use crate::mock::id as tid;
use vertebrae_cli::commands::update::UpdateCommand;
use vertebrae_core::{Priority, SectionType};

#[tokio::test]
async fn update_fields_tags_worktree_parent_and_edge_cases() {
    let services = mock_services();
    let parent_id = create_task(&services, "Parent").await;
    let task_id = create_task(&services, "Original").await;

    UpdateCommand {
        id: task_id.to_uppercase(),
        title: Some("Updated".into()),
        description: Some("Details".into()),
        priority: Some(Priority::High),
        add_tags: vec!["a".into(), "b".into()],
        remove_tags: vec![],
        parent: Some(parent_id.clone()),
        worktree: Some("wt-1".into()),
        ..Default::default()
    }
    .execute(&services)
    .await
    .unwrap();

    let task = services.get_task(tid(&task_id)).await.unwrap();
    assert_eq!(task.title, "Updated");
    assert_eq!(task.description.as_deref(), Some("Details"));
    assert_eq!(task.priority, Some(Priority::High));
    assert_eq!(task.worktree.as_deref(), Some("wt-1"));

    UpdateCommand {
        id: task_id.clone(),
        description: Some("".into()),
        add_tags: vec!["c".into()],
        remove_tags: vec!["a".into()],
        parent: Some("".into()),
        worktree: Some("".into()),
        ..Default::default()
    }
    .execute(&services)
    .await
    .unwrap();

    let cleared = services.get_task(tid(&task_id)).await.unwrap();
    assert_eq!(cleared.description, None);
    assert_eq!(cleared.worktree, None);
    assert_eq!(cleared.parent_id, None);

    assert_eq!(
        UpdateCommand {
            id: task_id.clone(),
            ..Default::default()
        }
        .execute(&services)
        .await
        .unwrap(),
        task_id
    );

    for bad in [
        UpdateCommand {
            id: task_id.clone(),
            parent: Some(task_id.clone()),
            ..Default::default()
        },
        UpdateCommand {
            id: task_id.clone(),
            parent: Some(vertebrae_core::fixture_id("missing-parent")),
            ..Default::default()
        },
        UpdateCommand {
            id: vertebrae_core::fixture_id("missing-task"),
            title: Some("Nope".into()),
            ..Default::default()
        },
    ] {
        assert!(bad.execute(&services).await.is_err());
    }
}

#[tokio::test]
async fn update_edit_and_remove_section_valid_and_invalid_inputs() {
    let services = mock_services();
    let task_id = create_task(&services, "Sections Task").await;

    add_section(&services, &task_id, SectionType::ChecklistItem, "Step 1").await;
    add_section(&services, &task_id, SectionType::ChecklistItem, "Step 2").await;
    add_section(&services, &task_id, SectionType::Constraint, "C1").await;

    let initial = services.get_task(tid(&task_id)).await.unwrap();
    let constraint_ord = initial
        .sections
        .iter()
        .find(|s| s.section_type == SectionType::Constraint)
        .and_then(|s| s.order)
        .unwrap();

    UpdateCommand {
        id: task_id.clone(),
        title: Some("Edited Title".into()),
        edit_section: Some(vec![
            "checklist_item".into(),
            "1".into(),
            "Step 2 revised".into(),
        ]),
        ..Default::default()
    }
    .execute(&services)
    .await
    .unwrap();

    UpdateCommand {
        id: task_id.clone(),
        edit_section: Some(vec![
            "constraint".into(),
            constraint_ord.to_string(),
            "C1 revised".into(),
        ]),
        ..Default::default()
    }
    .execute(&services)
    .await
    .unwrap();

    let after_edit = services.get_task(tid(&task_id)).await.unwrap();
    assert_eq!(after_edit.title, "Edited Title");
    assert!(
        after_edit
            .sections
            .iter()
            .any(|s| s.content == "Step 2 revised")
    );
    assert!(
        after_edit
            .sections
            .iter()
            .any(|s| s.content == "C1 revised")
    );

    UpdateCommand {
        id: task_id.clone(),
        remove_section: Some(vec!["checklist_item".into(), "0".into()]),
        ..Default::default()
    }
    .execute(&services)
    .await
    .unwrap();

    UpdateCommand {
        id: task_id.clone(),
        remove_section: Some(vec!["constraint".into(), constraint_ord.to_string()]),
        ..Default::default()
    }
    .execute(&services)
    .await
    .unwrap();

    let after_remove = services.get_task(tid(&task_id)).await.unwrap();
    assert!(!after_remove.sections.iter().any(|s| s.content == "Step 1"));
    assert!(
        !after_remove
            .sections
            .iter()
            .any(|s| s.content == "C1 revised")
    );

    for bad_edit in [
        vec!["checklist_item".into(), "99".into(), "x".into()],
        vec!["checklist_item".into(), "abc".into(), "x".into()],
        vec!["bogus_type".into(), "1".into(), "x".into()],
        vec!["checklist_item".into(), "1".into()],
    ] {
        assert!(
            UpdateCommand {
                id: task_id.clone(),
                edit_section: Some(bad_edit),
                ..Default::default()
            }
            .execute(&services)
            .await
            .is_err()
        );
    }

    for bad_remove in [
        vec!["checklist_item".into(), "99".into()],
        vec!["checklist_item".into(), "abc".into()],
        vec!["bogus_type".into(), "1".into()],
        vec!["checklist_item".into()],
    ] {
        assert!(
            UpdateCommand {
                id: task_id.clone(),
                remove_section: Some(bad_remove),
                ..Default::default()
            }
            .execute(&services)
            .await
            .is_err()
        );
    }
}
