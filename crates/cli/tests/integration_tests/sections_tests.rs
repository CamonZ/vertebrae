use super::mock::mock_services;
use super::{add_section, create_task};
use vertebrae_cli::commands::sections::SectionsCommand;
use vertebrae_cli::commands::unsection::UnsectionCommand;
use vertebrae_core::SectionType;

#[tokio::test]
async fn sections_lists_sorts_filters_and_handles_all_nine_types() {
    let services = mock_services();
    let task_id = create_task(&services, "All Sections").await;

    let empty = SectionsCommand {
        id: task_id.clone(),
        section_type: None,
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(empty.sections.is_empty());

    let types = [
        (SectionType::Constraint, "C1"),
        (SectionType::FailureTest, "FT1"),
        (SectionType::AntiPattern, "AP1"),
        (SectionType::TestingCriterion, "TC1"),
        (SectionType::ChecklistItem, "Item 1"),
        (SectionType::ChecklistItem, "Item 2"),
        (SectionType::DesiredBehavior, "DB1"),
        (SectionType::CurrentBehavior, "CB1"),
        (SectionType::Context, "Ctx1"),
        (SectionType::Goal, "Goal1"),
        (SectionType::Goal, "Goal2"),
    ];
    for (st, content) in types {
        add_section(&services, &task_id, st, content).await;
    }

    let all = SectionsCommand {
        id: task_id.to_uppercase(),
        section_type: None,
    }
    .execute(&services)
    .await
    .unwrap();
    assert_eq!(all.sections.len(), 10);
    assert_eq!(all.sections[0].section_type, SectionType::Goal);
    assert_eq!(all.sections[0].content, "Goal2");
    assert_eq!(
        all.sections.last().unwrap().section_type,
        SectionType::Constraint
    );

    let only_items = SectionsCommand {
        id: task_id.clone(),
        section_type: Some(SectionType::ChecklistItem),
    }
    .execute(&services)
    .await
    .unwrap();
    assert_eq!(only_items.sections.len(), 2);

    let empty_filter = SectionsCommand {
        id: create_task(&services, "Empty").await,
        section_type: Some(SectionType::Constraint),
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(empty_filter.sections.is_empty());

    assert!(
        SectionsCommand {
            id: vertebrae_core::fixture_id("missing"),
            section_type: None,
        }
        .execute(&services)
        .await
        .is_err()
    );
}

#[tokio::test]
async fn unsection_removes_by_ordinal_single_instance_and_rejects_invalid() {
    let services = mock_services();
    let task_id = create_task(&services, "Unsection Task").await;

    add_section(&services, &task_id, SectionType::Goal, "Main goal").await;
    add_section(&services, &task_id, SectionType::Context, "Context").await;
    add_section(&services, &task_id, SectionType::ChecklistItem, "A").await;
    add_section(&services, &task_id, SectionType::ChecklistItem, "B").await;
    add_section(&services, &task_id, SectionType::ChecklistItem, "C").await;

    let removed_goal = UnsectionCommand {
        id: task_id.to_uppercase(),
        section_type: SectionType::Goal,
        index: None,
    }
    .execute(&services)
    .await
    .unwrap();
    assert_eq!(removed_goal.removed_count, 1);
    assert!(removed_goal.to_string().contains("Removed"));

    UnsectionCommand {
        id: task_id.clone(),
        section_type: SectionType::Context,
        index: None,
    }
    .execute(&services)
    .await
    .unwrap();

    UnsectionCommand {
        id: task_id.clone(),
        section_type: SectionType::ChecklistItem,
        index: Some(1),
    }
    .execute(&services)
    .await
    .unwrap();

    let remaining = SectionsCommand {
        id: task_id.clone(),
        section_type: Some(SectionType::ChecklistItem),
    }
    .execute(&services)
    .await
    .unwrap();
    assert_eq!(remaining.sections.len(), 2);
    assert!(!remaining.sections.iter().any(|s| s.content == "B"));

    for bad in [
        UnsectionCommand {
            id: task_id.clone(),
            section_type: SectionType::ChecklistItem,
            index: None,
        },
        UnsectionCommand {
            id: task_id.clone(),
            section_type: SectionType::ChecklistItem,
            index: Some(99),
        },
        UnsectionCommand {
            id: task_id.clone(),
            section_type: SectionType::Goal,
            index: None,
        },
        UnsectionCommand {
            id: vertebrae_core::fixture_id("missing"),
            section_type: SectionType::Goal,
            index: None,
        },
    ] {
        assert!(bad.execute(&services).await.is_err());
    }
}
