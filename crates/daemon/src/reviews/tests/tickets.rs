//! Which ticket each review is for.

use vertebrae_core::Level;
use vertebrae_sacrum_client::TaskCheckout;

use super::*;

fn task(number: u128, level: Level, worktree: &Path) -> TaskCheckout {
    TaskCheckout {
        id: Uuid::from_u128(number).into(),
        key: Some(format!("VTB-{number}").parse().unwrap()),
        level,
        archived: false,
        worktree: Some(worktree.to_str().unwrap().into()),
    }
}

/// The keys shown for `reviews`, given the project's tasks.
async fn keys(
    world: &World,
    reviews: &[&BranchReview],
    tasks: &[TaskCheckout],
) -> Vec<Option<String>> {
    let ids = reviews.iter().map(|opened| opened.review.id.clone());
    world
        .service
        .tickets(PROJECT.into(), ids.collect(), tasks.to_vec())
        .await
        .unwrap()
        .into_iter()
        .map(|ticket| ticket.map(|ticket| ticket.key))
        .collect()
}

fn key(number: u128) -> Option<String> {
    Some(format!("VTB-{number}"))
}

#[tokio::test]
async fn a_review_is_for_the_one_ticket_whose_worktree_is_on_its_branch() {
    let world = World::new();
    let main = world.open("main").await.unwrap();
    let feature = world.open("feature").await.unwrap();
    let path = path_of(&feature);
    let ticket = task(1, Level::Ticket, &path);
    let archived = TaskCheckout {
        archived: true,
        ..task(4, Level::Ticket, &path)
    };
    let others = [
        task(2, Level::Task, &path),
        task(3, Level::Epic, &path),
        archived,
        task(5, Level::Ticket, &world.root().join("gone")),
        TaskCheckout {
            worktree: None,
            ..task(6, Level::Ticket, &path)
        },
    ];
    let both = [&feature, &main];

    assert_eq!(keys(&world, &both, &others).await, [None, None]);
    let one = [&others[..], &[ticket]].concat();
    assert_eq!(keys(&world, &both, &one).await, [key(1), None]);
    let several = [&one[..], &[task(7, Level::Ticket, &path)]].concat();
    assert_eq!(keys(&world, &both, &several).await, [None, None]);

    // The worktree moves on to another branch.
    git(&path, &["checkout", "-q", "-b", "next"]);
    assert_eq!(keys(&world, &both, &one).await, [None, None]);
}

#[tokio::test]
async fn the_ticket_a_review_names_wins_over_its_branch() {
    let world = World::new();
    let named = TaskCheckout {
        archived: true,
        ..task(1, Level::Ticket, &world.root().join("gone"))
    };
    let request = OpenReviewRequest {
        branch: "feature".into(),
        ticket_id: Some(named.id.to_string()),
        ..OpenReviewRequest::default()
    };
    let opened = world.service.open(PROJECT.into(), request).await.unwrap();
    let on_branch = task(2, Level::Ticket, &path_of(&opened));

    let tasks = [on_branch.clone(), named];
    assert_eq!(keys(&world, &[&opened], &tasks).await, [key(1)]);
    // One that no longer exists is not replaced by a guess.
    assert_eq!(keys(&world, &[&opened], &[on_branch]).await, [None]);
}
