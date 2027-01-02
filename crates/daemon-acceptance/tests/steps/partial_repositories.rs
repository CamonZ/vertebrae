//! A project of several repositories, of which an installation can miss some,
//! and tasks that follow their ticket to its installation.

use std::path::{Path, PathBuf};
use std::time::Instant;

use cucumber::{given, then, when};
use serde_json::{Value, json};
use vertebrae_sacrum_client::{PlacementDecision, PlacementReason};

use super::distributed_execution::{
    POLL, RUN_LIMIT, Site, add_task, assert_built_once_at, build_log, create_build_step,
    create_epic, create_origin, create_ticket_worktree_step, distributed, install_at,
};
use super::execute::{connect, create_step, create_workflow};
use super::local_api::project_id;
use crate::DaemonWorld;
use crate::support::git_fixture::{ProjectFolder, git};

const PROJECTS_OWN: &str = "market";

fn remote(repository: &str) -> String {
    format!("https://git.test/team/{repository}.git")
}

/// Repositories are recognized by their remote, whose URL names no real host.
async fn clone_into(folder: &Path, origin: &Path, repository: &str) {
    let path = folder.join(repository).display().to_string();
    let from = origin.display().to_string();
    git(folder, &["clone", "-q", &from, &path]).await;
    let url = remote(repository);
    git(
        &folder.join(repository),
        &["remote", "set-url", "origin", &url],
    )
    .await;
}

fn names(listed: &str) -> impl Iterator<Item = &str> {
    listed.split(',').map(str::trim)
}

#[given(
    expr = "a desktop with the repositories {string} and a headless installation with {string}"
)]
async fn installations(world: &mut DaemonWorld, desktop: String, headless: String) {
    let origin = create_origin().await;
    let folders = [ProjectFolder::create(), ProjectFolder::create()];
    for (folder, repositories) in folders.iter().zip([&desktop, &headless]) {
        for repository in names(repositories) {
            clone_into(folder.path(), origin.path(), repository).await;
        }
    }
    install_at(
        world,
        origin,
        folders,
        true,
        None,
        Some(&remote(PROJECTS_OWN)),
    )
    .await;

    let project = project_id(world);
    for repository in names(&desktop) {
        let url = remote(repository);
        let args = [
            "requirements",
            "repository",
            "declare",
            &project,
            repository,
            &url,
        ];
        world.run_vtb_ok(&args, "declare a repository").await;
    }
}

#[given(expr = "an epic with {int} tickets that build in the folder")]
async fn tickets_in_folder(world: &mut DaemonWorld, count: usize) {
    let workflow = build_workflow(world).await;
    create_epic(world, count, &workflow).await;
}

async fn build_workflow(world: &mut DaemonWorld) -> String {
    let workflow = create_workflow(world).await;
    let build = create_build_step(world, &workflow, 0).await;
    let finish = create_step(world, &workflow, "finish", "finish", 1, Value::Null).await;
    connect(world, &build, &finish).await;
    workflow
}

#[given(expr = "tickets {string} need the repository {string}")]
async fn need_repository(world: &mut DaemonWorld, numbers: String, repository: String) {
    for ticket in distributed(world).numbered(&numbers) {
        let args = [
            "requirements",
            "set",
            "--ticket",
            &ticket,
            "--repository",
            &repository,
            "--save",
        ];
        world.run_vtb_ok(&args, "require a repository").await;
    }
}

#[when(expr = "the repository {string} is cloned at the headless installation")]
async fn clone_later(world: &mut DaemonWorld, repository: String) {
    let distributed = distributed(world);
    let folder = distributed.at(Site::Headless).checkout.path();
    clone_into(folder, distributed.origin.path(), &repository).await;
}

/// Poll until Sacrum's decisions about the desktop and the headless
/// installation are as expected.
async fn decided(
    world: &DaemonWorld,
    number: usize,
    expected: impl Fn([&PlacementDecision; 2]) -> bool,
) {
    let ticket = distributed(world).ticket(number);
    let daemons =
        [Site::Desktop, Site::Headless].map(|site| distributed(world).at(site).daemon_uuid());

    let deadline = Instant::now() + RUN_LIMIT;
    loop {
        let explained = world
            .graphql()
            .explain_placements(&[crate::id(&ticket)])
            .await
            .expect("read the placement");
        let decisions = &explained[0].decisions;
        let found = daemons.map(|id| decisions.iter().find(|it| it.daemon_id == id));
        if let [Some(desktop), Some(headless)] = found
            && expected([desktop, headless])
        {
            return;
        }
        assert!(Instant::now() < deadline, "ticket {number}: {explained:?}");
        tokio::time::sleep(POLL).await;
    }
}

#[then(
    expr = "ticket {int} can start at the desktop but not at the headless installation without {string}"
)]
async fn excluded_without(world: &mut DaemonWorld, number: usize, repository: String) {
    let absent = format!("repository:{repository} (absent)");
    decided(world, number, |[desktop, headless]| {
        desktop.reason.is_none()
            && headless.reason == Some(PlacementReason::PlacementPolicyUnmet)
            && headless.unmet == [absent.as_str()]
    })
    .await;
}

#[then(expr = "ticket {int} can start at both installations")]
async fn can_start_at_both(world: &mut DaemonWorld, number: usize) {
    decided(world, number, |both| {
        both.iter().all(|decision| decision.reason.is_none())
    })
    .await;
}

fn built_in(world: &DaemonWorld, ticket: &str) -> PathBuf {
    let path = build_log(world).join(format!("{ticket}.worktree"));
    let directory = std::fs::read_to_string(path).expect("the ticket was built");
    directory.trim().into()
}

async fn built_in_folder(world: &DaemonWorld, numbers: &str, site: Site) {
    let folder = distributed(world).at(site).checkout.path();
    for ticket in distributed(world).numbered(numbers) {
        assert_built_once_at(world, &ticket, site).await;
        assert_eq!(built_in(world, &ticket), folder);
    }
    assert!(!folder.join(".git").exists(), "the folder is no repository");
}

#[then(expr = "tickets {string} were built once in the folder at the desktop")]
async fn built_at_desktop(world: &mut DaemonWorld, numbers: String) {
    built_in_folder(world, &numbers, Site::Desktop).await;
}

#[then(expr = "tickets {string} were built once in the folder at the headless installation")]
async fn built_at_headless(world: &mut DaemonWorld, numbers: String) {
    built_in_folder(world, &numbers, Site::Headless).await;
}

// Tasks below a ticket

#[given(expr = "an epic with a ticket that has {int} tasks")]
async fn ticket_with_tasks(world: &mut DaemonWorld, count: usize) {
    let workflow = create_workflow(world).await;
    let prepare = create_ticket_worktree_step(world, &workflow).await;
    let wait = create_step(world, &workflow, "wait", "wait_children", 1, json!({})).await;
    let finish = create_step(world, &workflow, "finish", "finish", 2, Value::Null).await;
    connect(world, &prepare, &wait).await;
    connect(world, &wait, &finish).await;
    create_epic(world, 1, &workflow).await;

    let ticket = distributed(world).ticket(1);
    let workflow = build_workflow(world).await;
    for number in 1..=count {
        let title = format!("Task {number}");
        let args = [
            &title,
            "--level",
            "task",
            "--parent",
            &ticket,
            "--workflow",
            &workflow,
        ];
        let task = add_task(world, &args).await;
        world.child_task_ids.push(task);
    }
}

/// The tasks have no worktree of their own, so they work in the checkout.
#[then("both tasks were built once in the checkout of the headless installation")]
async fn tasks_at_headless(world: &mut DaemonWorld) {
    let checkout = distributed(world).at(Site::Headless).checkout.path();
    for task in &world.child_task_ids {
        assert_built_once_at(world, task, Site::Headless).await;
        assert_eq!(built_in(world, task), checkout);
    }
}
