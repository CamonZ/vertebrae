use super::create_task;
use super::mock::mock_services;
use crate::mock::id as tid;
use vertebrae_cli::commands::add::AddCommand;
use vertebrae_cli::commands::delete::DeleteCommand;
use vertebrae_cli::commands::depend::DependCommand;
use vertebrae_cli::commands::show::ShowCommand;

async fn create_child(
    services: &vertebrae_sacrum_client::GraphqlClient,
    title: &str,
    parent: &str,
) -> String {
    AddCommand {
        title: title.to_string(),
        parent: Some(parent.to_string()),
        ..Default::default()
    }
    .execute(services)
    .await
    .unwrap()
}

#[tokio::test]
async fn delete_single_case_insensitive_and_nonexistent() {
    let services = mock_services();
    let id = create_task(&services, "Solo").await;

    let msg = DeleteCommand {
        id: id.to_uppercase(),
        cascade: false,
        force: true,
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(msg.contains("Deleted") && msg.contains(&id));
    assert!(ShowCommand { id }.execute(&services).await.is_err());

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
async fn delete_cascade_vs_orphan_and_relationship_cleanup() {
    let services = mock_services();
    let root = create_task(&services, "Root").await;
    let mid = create_child(&services, "Mid", &root).await;
    let leaf1 = create_child(&services, "Leaf 1", &mid).await;
    let leaf2 = create_child(&services, "Leaf 2", &mid).await;
    let blocker = create_task(&services, "Blocker").await;
    let blocked = create_task(&services, "Blocked").await;

    DependCommand {
        id: mid.clone(),
        blocker_id: blocker.clone(),
    }
    .execute(&services)
    .await
    .unwrap();
    DependCommand {
        id: blocked.clone(),
        blocker_id: mid.clone(),
    }
    .execute(&services)
    .await
    .unwrap();

    let msg = DeleteCommand {
        id: mid.clone(),
        cascade: true,
        force: true,
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(msg.contains("3") || msg.contains("Deleted"));

    for gone in [&mid, &leaf1, &leaf2] {
        assert!(
            ShowCommand { id: gone.clone() }
                .execute(&services)
                .await
                .is_err()
        );
    }
    let root_detail = ShowCommand { id: root.clone() }
        .execute(&services)
        .await
        .unwrap();
    assert!(root_detail.children.is_empty());
    let blocked_detail = ShowCommand { id: blocked }
        .execute(&services)
        .await
        .unwrap();
    assert!(blocked_detail.blocked_by.is_empty());

    let parent2 = create_task(&services, "Parent 2").await;
    let orphan = create_child(&services, "Orphan", &parent2).await;
    DeleteCommand {
        id: parent2,
        cascade: false,
        force: true,
    }
    .execute(&services)
    .await
    .unwrap();
    let orphan_task = services.get_task(tid(&orphan)).await.unwrap();
    assert_eq!(orphan_task.title, "Orphan");
}
