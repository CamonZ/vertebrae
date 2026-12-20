use super::mock::mock_services;
use super::{add_section, create_task};
use vertebrae_cli::commands::check_item::CheckItemCommand;
use vertebrae_cli::commands::uncheck_item::UncheckItemCommand;
use vertebrae_core::SectionType;

#[tokio::test]
async fn checklist_check_uncheck_roundtrip_and_bounds_validation() {
    let services = mock_services();
    let empty_task = create_task(&services, "No Checklist").await;
    let task_id = create_task(&services, "Checklist Task").await;

    add_section(&services, &task_id, SectionType::Constraint, "Keep small").await;
    add_section(
        &services,
        &task_id,
        SectionType::ChecklistItem,
        "First item",
    )
    .await;
    add_section(
        &services,
        &task_id,
        SectionType::ChecklistItem,
        "Second item",
    )
    .await;

    let checked1 = CheckItemCommand {
        id: task_id.to_uppercase(),
        index: 1,
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(checked1.to_string().contains("First item"));

    let checked2 = CheckItemCommand {
        id: task_id.clone(),
        index: 2,
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(checked2.to_string().contains("Second item"));

    let unchecked1 = UncheckItemCommand {
        id: task_id.to_uppercase(),
        index: 1,
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(unchecked1.to_string().contains("First item"));

    assert!(
        UncheckItemCommand {
            id: task_id.clone(),
            index: 1
        }
        .execute(&services)
        .await
        .is_err()
    );

    let rechecked1 = CheckItemCommand {
        id: task_id.clone(),
        index: 1,
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(rechecked1.to_string().contains("First item"));

    let missing = vertebrae_core::fixture_id("missing");
    for (id, index) in [
        (task_id.clone(), 0),
        (task_id.clone(), 9),
        (empty_task.clone(), 1),
        (missing.clone(), 1),
    ] {
        assert!(
            CheckItemCommand {
                id: id.clone(),
                index
            }
            .execute(&services)
            .await
            .is_err()
        );
        assert!(
            UncheckItemCommand { id, index }
                .execute(&services)
                .await
                .is_err()
        );
    }
}
