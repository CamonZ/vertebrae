//! Tickets that need what another ticket produced, possibly elsewhere.
//!
//! The steps play the owner: only they commit, push and fetch. A build that
//! needs commits fails if it cannot read them, so a ticket that starts too
//! early cannot complete.

use std::collections::BTreeSet;
use std::time::Instant;

use cucumber::{given, then, when};
use serde_json::{Value, json};
use vertebrae_sacrum_client::PlacementReason;

use super::distributed_execution::{POLL, RUN_LIMIT, Site, build_log, distributed, home, logged};
use crate::DaemonWorld;
use crate::support::git_fixture::git;
use crate::support::standalone_daemon::StandaloneDaemon;

// Dependencies

#[given(expr = "ticket {int} depends on ticket {int}")]
async fn depends(world: &mut DaemonWorld, dependent: usize, blocker: usize) {
    let dependent = distributed(world).ticket(dependent);
    let blocker = distributed(world).ticket(blocker);
    world
        .run_vtb_ok(&["depend", &dependent, "--on", &blocker], "depend")
        .await;
}

/// Vertebrae has no command for what a dependency needs.
async fn set_input(
    world: &mut DaemonWorld,
    dependent: usize,
    blocker: usize,
    input: &str,
    artifact: Option<&str>,
) {
    depends(world, dependent, blocker).await;
    let variables = json!({
        "task": distributed(world).ticket(dependent),
        "on": distributed(world).ticket(blocker),
        "input": input,
        "artifact": artifact,
    });
    let _: Value = world
        .graphql()
        .execute(
            "mutation($task: Uuid4!, $on: Uuid4!, $input: DependencyInput!, $artifact: String) { set_task_dependency_input(task_id: $task, depends_on_id: $on, input: $input, artifact_name: $artifact) { input } }",
            variables,
            "set_task_dependency_input",
        )
        .await
        .expect("set what the dependency needs");
}

#[given(expr = "ticket {int} depends on ticket {int} only for the order")]
async fn depends_for_order(world: &mut DaemonWorld, dependent: usize, blocker: usize) {
    set_input(world, dependent, blocker, "CONTROL", None).await;
}

#[given(expr = "ticket {int} depends on ticket {int} for its artifact {string}")]
async fn depends_for_artifact(
    world: &mut DaemonWorld,
    dependent: usize,
    blocker: usize,
    artifact: String,
) {
    set_input(world, dependent, blocker, "ARTIFACT", Some(&artifact)).await;
}

#[when(expr = "I attach the artifact {string} to ticket {int}")]
async fn attach(world: &mut DaemonWorld, name: String, number: usize) {
    let ticket = distributed(world).ticket(number);
    let args = [
        "artifact",
        "add",
        "report.md",
        "--body",
        "All good",
        "--subject-type",
        "task",
        "--subject-id",
        &ticket,
        "--logical-name",
        &name,
    ];
    world.run_vtb_ok(&args, "artifact add").await;
}

// Publishing

fn branch_of(ticket: &str) -> String {
    format!("ticket-{ticket}")
}

/// Commit and push the worktree of a ticket, state the commit in Sacrum, and
/// have every build that depends on it read it.
#[when(expr = "I publish what ticket {int} built")]
async fn publish(world: &mut DaemonWorld, number: usize) {
    let ticket = distributed(world).ticket(number);
    let worktree = [Site::Desktop, Site::Headless]
        .map(|site| distributed(world).at(site).worktree_of(&ticket))
        .into_iter()
        .find(|worktree| worktree.exists())
        .expect("the ticket was built");
    let base = git(distributed(world).origin.path(), &["rev-parse", "master"]).await;
    assert_eq!(
        git(&worktree, &["rev-parse", "HEAD"]).await,
        base,
        "nobody committed the work before"
    );

    git(&worktree, &["add", "result.txt"]).await;
    git(&worktree, &["commit", "-q", "-m", "Publish the ticket"]).await;
    git(&worktree, &["push", "-q", "origin", "HEAD"]).await;
    let commit = git(&worktree, &["rev-parse", "HEAD"]).await;

    let log = build_log(world);
    for dependent in distributed(world)
        .tickets
        .iter()
        .filter(|id| **id != ticket)
    {
        let path = log.join(format!("{dependent}.needs"));
        let needed = std::fs::read_to_string(&path).unwrap_or_default();
        std::fs::write(path, format!("{needed}{commit}\n")).expect("write what a build needs");
    }

    let _: Value = world
        .graphql()
        .execute(
            "mutation($task: Uuid4!, $revisions: [String!]!) { set_task_published_revisions(task_id: $task, revisions: $revisions) { id } }",
            json!({ "task": ticket, "revisions": [commit] }),
            "set_task_published_revisions",
        )
        .await
        .expect("state the published commit");
}

async fn fetch(world: &DaemonWorld, site: Site) {
    let checkout = distributed(world).at(site).checkout.path();
    git(checkout, &["fetch", "-q", "origin"]).await;
}

#[when("I fetch the published commits at the desktop")]
async fn fetch_at_desktop(world: &mut DaemonWorld) {
    fetch(world, Site::Desktop).await;
}

#[when("I fetch the published commits at the headless installation")]
async fn fetch_at_headless(world: &mut DaemonWorld) {
    fetch(world, Site::Headless).await;
}

/// The remote has only what the owner pushed. Each checkout is at the commit it
/// was cloned at and has, besides the branches of its own tickets, no new ones.
#[then("nobody but me wrote to the repositories")]
async fn no_implicit_writes(world: &mut DaemonWorld) {
    let distributed = distributed(world);
    let heads = ["for-each-ref", "--format=%(refname:short)", "refs/heads"];
    let base = git(distributed.origin.path(), &["rev-parse", "master"]).await;
    let pushed: BTreeSet<String> = lines(&git(distributed.origin.path(), &heads).await);

    for site in [Site::Desktop, Site::Headless] {
        let here = distributed.at(site);
        let mut expected = BTreeSet::from(["master".to_owned()]);
        for ticket in &distributed.tickets {
            let worktree = here.worktree_of(ticket);
            if !worktree.exists() {
                continue;
            }
            let branch = branch_of(ticket);
            let head = git(&worktree, &["rev-parse", "HEAD"]).await;
            assert_eq!(head != base, pushed.contains(&branch), "{branch}");
            expected.insert(branch);
        }

        let checkout = here.checkout.path();
        assert_eq!(lines(&git(checkout, &heads).await), expected, "{site:?}");
        assert_eq!(git(checkout, &["rev-parse", "HEAD"]).await, base);
        assert!(
            !checkout.join(".git/FETCH_HEAD").exists(),
            "{site:?} fetched by itself"
        );
    }
}

fn lines(text: &str) -> BTreeSet<String> {
    text.lines().map(str::to_owned).collect()
}

#[then(expr = "ticket {int} was built from the work of tickets {string}")]
async fn built_from(world: &mut DaemonWorld, number: usize, inputs: String) {
    let distributed = distributed(world);
    let ticket = distributed.ticket(number);
    let read = [Site::Desktop, Site::Headless]
        .iter()
        .find_map(|site| {
            let inputs = distributed
                .at(*site)
                .worktree_of(&ticket)
                .join("inputs.txt");
            std::fs::read_to_string(inputs).ok()
        })
        .expect("the build read its inputs");
    let expected = distributed
        .numbered(&inputs)
        .iter()
        .map(|input| format!("built by {input}"))
        .collect();

    assert_eq!(lines(&read), expected);
}

// Waiting

/// Sacrum names `input` as what keeps the ticket from `site`, and the command
/// line tells the owner. The ticket has not started.
async fn waits_for(world: &mut DaemonWorld, number: usize, site: Site, input: &str) {
    let ticket = distributed(world).ticket(number);
    let daemon_id = distributed(world).at(site).daemon_uuid();

    let deadline = Instant::now() + RUN_LIMIT;
    loop {
        let explained = world
            .graphql()
            .explain_placements(&[crate::id(&ticket)])
            .await
            .expect("read the placement");
        let decision = explained[0]
            .decisions
            .iter()
            .find(|decision| decision.daemon_id == daemon_id);
        let is_waiting = decision.is_some_and(|decision| {
            decision.reason == Some(PlacementReason::DependencyInputsUnavailable)
                && decision.unmet.iter().any(|unmet| unmet == input)
        });
        if is_waiting {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "ticket {number} does not wait for {input}: {explained:?}"
        );
        tokio::time::sleep(POLL).await;
    }

    world.run_vtb_ok(&["place", &ticket], "place").await;
    assert!(
        world
            .last_stdout
            .lines()
            .any(|line| line.contains("blocked") && line.contains(input)),
        "{}",
        world.last_stdout
    );
    assert!(!logged(world, ".started").contains(&ticket));
}

fn unpublished(world: &DaemonWorld, blocker: usize, producer: Site) -> String {
    let blocker = distributed(world).ticket(blocker);
    let location = home(world, producer).installation_id();
    format!("task:{blocker} unpublished work (on location {location})")
}

#[then(expr = "ticket {int} waits at the desktop for the unpublished work of ticket {int}")]
async fn waits_at_desktop(world: &mut DaemonWorld, number: usize, blocker: usize) {
    let input = unpublished(world, blocker, Site::Headless);
    waits_for(world, number, Site::Desktop, &input).await;
}

#[then(
    expr = "ticket {int} waits at the headless installation for the unpublished work of ticket {int}"
)]
async fn waits_at_headless(world: &mut DaemonWorld, number: usize, blocker: usize) {
    let input = unpublished(world, blocker, Site::Desktop);
    waits_for(world, number, Site::Headless, &input).await;
}

/// The desktop reported what it can read, and the commit is not part of it.
#[then(expr = "ticket {int} waits at the desktop for the commit of ticket {int}")]
async fn waits_for_commit(world: &mut DaemonWorld, number: usize, blocker: usize) {
    let blocker = distributed(world).ticket(blocker);
    let origin = distributed(world).origin.path();
    let commit = git(origin, &["rev-parse", &branch_of(&blocker)]).await;
    let input = format!("task:{blocker} revision:{commit} (missing)");
    waits_for(world, number, Site::Desktop, &input).await;
}

#[then(expr = "ticket {int} waits at the desktop for the artifact {string} of ticket {int}")]
async fn waits_for_artifact(
    world: &mut DaemonWorld,
    number: usize,
    artifact: String,
    blocker: usize,
) {
    let blocker = distributed(world).ticket(blocker);
    let input = format!("task:{blocker} artifact:{artifact} (missing)");
    waits_for(world, number, Site::Desktop, &input).await;
}

// Interruptions

#[when("the desktop installation restarts")]
async fn restart_desktop(world: &mut DaemonWorld) {
    let daemon_id = distributed(world).at(Site::Desktop).daemon_id.clone();
    world.stop_daemon_process().await;
    world.wait_for_daemon_offline(&daemon_id).await;
    world.launch_enrolled_daemon(&[]).await;
    world.wait_for_daemon_online(&daemon_id).await;
    assert!(
        world
            .daemon
            .as_mut()
            .is_some_and(StandaloneDaemon::is_running)
    );
}

#[when(expr = "the build of ticket {int} may finish")]
async fn open_build(world: &mut DaemonWorld, number: usize) {
    let ticket = distributed(world).ticket(number);
    let opened = build_log(world).join(format!("{ticket}.open"));
    std::fs::write(opened, "").expect("let the build finish");
}

async fn wait_for_log(world: &DaemonWorld, ticket: &str, kind: &str) {
    let deadline = Instant::now() + RUN_LIMIT;
    while !logged(world, kind).contains(ticket) {
        assert!(Instant::now() < deadline, "{ticket} has no {kind}");
        tokio::time::sleep(POLL).await;
    }
}

#[when(expr = "the headless installation loses its connection while it builds ticket {int}")]
async fn lose_connection(world: &mut DaemonWorld, number: usize) {
    let ticket = distributed(world).ticket(number);
    wait_for_log(world, &ticket, ".started").await;

    let link = distributed(world).link.as_ref();
    link.expect("the connection can be cut").cut();
    let daemon_id = distributed(world).at(Site::Headless).daemon_id.clone();
    world.wait_for_daemon_offline(&daemon_id).await;
}

#[then(expr = "ticket {int} is built without a connection while ticket {int} has not started")]
async fn built_offline(world: &mut DaemonWorld, number: usize, waiting: usize) {
    let ticket = distributed(world).ticket(number);
    wait_for_log(world, &ticket, ".finished").await;

    let waiting = distributed(world).ticket(waiting);
    assert!(!logged(world, ".started").contains(&waiting));
}

#[when("the headless installation is connected again")]
async fn restore_connection(world: &mut DaemonWorld) {
    let link = distributed(world).link.as_ref();
    link.expect("the connection can be cut").restore();
}
