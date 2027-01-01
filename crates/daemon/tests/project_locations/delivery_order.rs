//! A connection learns which projects are enabled and which checkouts exist from
//! two exchanges. Whichever ends first, it reports what was discovered, without
//! waiting for a heartbeat or another connection.

use super::*;

#[derive(Clone, Copy, Debug)]
enum Delivery {
    MembershipsFirst,
    DiscoveryFirst,
    /// Discovery ends after the memberships, in a round of the connection before.
    EarlierRound,
}

#[tokio::test]
async fn checkouts_discovered_after_the_memberships_are_reported() {
    follow_a_checkout(Delivery::MembershipsFirst).await;
}

#[tokio::test]
async fn checkouts_discovered_before_the_memberships_are_reported() {
    follow_a_checkout(Delivery::DiscoveryFirst).await;
}

#[tokio::test]
async fn checkouts_discovered_by_an_earlier_round_are_reported() {
    follow_a_checkout(Delivery::EarlierRound).await;
}

/// A checkout appears, moves with a new commit and goes, each on a connection of
/// its own. Another enabled project never has one.
async fn follow_a_checkout(delivery: Delivery) {
    let sacrum = Sacrum::start().await;
    for (project, origin) in PROJECTS.into_iter().zip(ORIGINS) {
        sacrum.authorize(project, Some(origin));
    }
    let core = Core::boot(CORES[0], &sacrum).await;
    discovered(&sacrum, 1).await;
    core.discover_under(&core.code());
    for project in PROJECTS {
        sacrum.set(core.id, project, true);
    }

    let first = core.code().join("team/app");
    let moved = core.code().join("moved");

    reconnect(&sacrum, &core, delivery, || {
        core.clone_of(ORIGINS[0], "team/app");
    })
    .await;
    expect(&sacrum, &core, Some(&first)).await;

    reconnect(&sacrum, &core, delivery, || {
        std::fs::rename(&first, &moved).unwrap();
        git(&moved, &["commit", "-q", "--allow-empty", "-m", "moved"]);
    })
    .await;
    expect(&sacrum, &core, Some(&moved)).await;

    reconnect(&sacrum, &core, delivery, || {
        std::fs::remove_dir_all(&moved).unwrap();
    })
    .await;
    expect(&sacrum, &core, None).await;
}

/// Connect again after `change` to the disk, and end both exchanges in the order
/// of `delivery`.
async fn reconnect(sacrum: &Sacrum, core: &Core, delivery: Delivery, change: impl FnOnce()) {
    match delivery {
        Delivery::DiscoveryFirst => {
            change();
            sacrum.change(|state| state.hold_list = true);
            let connection = connect(sacrum, core).await;
            discovered(sacrum, connection).await;

            sacrum.change(|state| assert!(!state.hold_list, "no memberships were requested"));
            sacrum.push(core.id, Push::Deliver);
        }
        Delivery::MembershipsFirst => {
            change();
            let round = hold_round(sacrum);
            connect(sacrum, core).await;
            round_started(sacrum).await;

            memberships_end_first(sacrum, core).await;
            round.notify_one();
        }
        Delivery::EarlierRound => {
            let round = hold_round(sacrum);
            connect(sacrum, core).await;
            round_started(sacrum).await;

            change();
            connect(sacrum, core).await;
            memberships_end_first(sacrum, core).await;
            round.notify_one();
        }
    }
}

async fn connect(sacrum: &Sacrum, core: &Core) -> usize {
    let next = sacrum.change(|state| state.connections[core.id].0) + 1;
    sacrum.push(core.id, Push::Disconnect);
    sacrum
        .until("the daemon to join again", |state| {
            state.joined[core.id] == next
        })
        .await;
    next
}

fn hold_round(sacrum: &Sacrum) -> Arc<Notify> {
    let held = Arc::new(Notify::new());
    sacrum.change(|state| state.hold_origins = Some(Arc::clone(&held)));
    held
}

async fn round_started(sacrum: &Sacrum) {
    sacrum
        .until("the round to start", |state| state.hold_origins.is_none())
        .await;
}

/// Without the round that is held, no project has a checkout where it was.
async fn memberships_end_first(sacrum: &Sacrum, core: &Core) {
    let connection = sacrum.change(|state| state.connections[core.id].0);
    sacrum
        .until("a report for every membership", |state| {
            state.reconciled(core.id, connection - 1)
        })
        .await;

    sacrum.change(|state| {
        assert!(state.inventories[core.id].connection < connection);
        for (project, membership) in state.of(core.id) {
            assert_eq!(membership.observed, Some(None), "{project}");
        }
    });
}

async fn discovered(sacrum: &Sacrum, connection: usize) {
    sacrum
        .until("the inventory", |state| {
            let inventory = state.inventories.get(CORES[0]);
            inventory.is_some_and(|inventory| inventory.connection == connection)
        })
        .await;
}

/// The inventory, the memberships and the reports of this connection all agree
/// on `checkout`, which runs the first project's work.
async fn expect(sacrum: &Sacrum, core: &Core, checkout: Option<&Path>) {
    let [project, unconfigured] = PROJECTS;
    let (connection, generations) = sacrum.change(|state| {
        let generations =
            PROJECTS.map(|id| state.memberships[&key(core.id, id)].generation.clone());
        (state.connections[core.id].0, generations)
    });
    let revision = checkout.map(|checkout| git(checkout, &["rev-parse", "HEAD"]));

    discovered(sacrum, connection).await;
    let listed: Vec<_> = checkout.map(|_| project.to_owned()).into_iter().collect();
    assert_eq!(sacrum.inventory(core.id), listed);

    sacrum
        .until("what was discovered to be reported", |state| {
            let reported = |id| &state.memberships[&key(core.id, id)];
            state.reconciled(core.id, connection - 1)
                && reported(project).observed == Some(revision.clone())
                && reported(unconfigured).observed == Some(None)
        })
        .await;

    if let Some(checkout) = checkout {
        let step = sacrum.run(core.id, project, "pwd -P");
        let output = sacrum.status(&step, "completed").await;
        assert!(output.contains(checkout.to_str().unwrap()), "{output}");
    }

    sacrum.change(|state| {
        let seen = state.seen();
        let now = PROJECTS.map(|id| state.memberships[&key(core.id, id)].generation.clone());
        assert_eq!(now, generations, "{seen}");
        assert_eq!(state.connections[core.id].0, connection, "{seen}");
        assert_eq!(state.heartbeats, 0, "{seen}");
        assert!(state.refused.is_empty(), "{seen}");
    });
}
