//! Tickets of one epic placed at two installations.
//!
//! The desktop is the scenario's daemon and the headless installation its peer.
//! Each has its own home, location and clone of one repository. A ticket adds a
//! worktree to the checkout it runs in, builds there while holding its execution
//! slot, and is then reviewed by the provider mock in that worktree.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cucumber::{given, then, when};
use serde_json::{Value, json};
use uuid::Uuid;
use vertebrae_daemon::local_server::{LocalServerRequest, LocalServerResult};
use vertebrae_daemon::workspace_reads::{
    WorkspaceReadOperation, WorkspaceReadOutcome, WorkspaceReadTarget,
};
use vertebrae_sacrum_client::{Obstacle, TaskPlacement};

use super::execute::{connect, create_execute_step, create_step, create_workflow};
use super::fleet::connection_id;
use super::hierarchy::wait_for_tasks_completed;
use super::local_api::{self, ok};
use super::setup::{create_daemon, create_project_and_daemon};
use crate::DaemonWorld;
use crate::support::git_fixture::{ProjectFolder, git};
use crate::support::sacrum_link::SacrumLink;
use crate::support::standalone_daemon::StandaloneDaemon;

const READY_LIMIT: Duration = Duration::from_secs(60);
pub(super) const RUN_LIMIT: Duration = Duration::from_secs(120);
pub(super) const POLL: Duration = Duration::from_millis(200);
/// Longer than the five seconds between Sacrum's attempts to start waiting
/// runs, so that a ticket over the limit would have started.
const WAITING_TICKETS_RETRIED: Duration = Duration::from_secs(7);

/// Adds the worktree to the checkout of whichever installation runs this.
const PREPARE: &str = r#"
let path = ".worktrees/" + task.id;
let added = vtb::cmd::run("git", ["worktree", "add", "-q", "-b", "ticket-" + task.id, path], #{});
if added.exit_code != 0 { throw added.stderr; }

let root = vtb::cmd::run("git", ["-C", path, "rev-parse", "--show-toplevel"], #{}).stdout;
root.trim();
vtb::tasks::update(task.id, #{ worktree: root });
#{ worktree: root }
"#;

/// `$1` is the ticket and `$2` the build log. The build fails without the
/// commits it needs. It ends when the log is opened for all tickets or this
/// one, or removed with a failed scenario.
const BUILD: &str = r#"
echo attempt >> "$2/$1.attempts"
date +%s%N > "$2/$1.started"
if [ -e "$2/$1.needs" ]; then
    for commit in $(cat "$2/$1.needs"); do
        git show "$commit:result.txt" >> inputs.txt || exit 1
    done
fi
while [ -d "$2" ] && [ ! -e "$2/open" ] && [ ! -e "$2/$1.open" ]; do sleep 0.05; done
echo "built by $1" > result.txt
pwd -P > "$2/$1.worktree"
date +%s%N > "$2/$1.finished"
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Site {
    Desktop,
    Headless,
}

pub(super) struct Installation {
    pub daemon_id: String,
    pub checkout: ProjectFolder,
    limit: Option<usize>,
}

pub struct Distributed {
    desktop: Installation,
    headless: Installation,
    /// The remote that both checkouts are clones of.
    pub(super) origin: ProjectFolder,
    /// What the headless installation reaches Sacrum through, if not directly.
    pub(super) link: Option<SacrumLink>,
    pub(super) epic: String,
    pub(super) tickets: Vec<String>,
}

/// One finished build, as the ticket itself recorded it.
struct Build {
    started: u128,
    finished: u128,
    worktree: PathBuf,
}

impl Distributed {
    pub(super) fn at(&self, site: Site) -> &Installation {
        match site {
            Site::Desktop => &self.desktop,
            Site::Headless => &self.headless,
        }
    }

    /// The ticket with this number, counted from 1.
    pub(super) fn ticket(&self, number: usize) -> String {
        self.tickets[number - 1].clone()
    }

    pub(super) fn numbered(&self, numbers: &str) -> Vec<String> {
        numbers
            .split(',')
            .map(|number| self.ticket(number.trim().parse().expect("a ticket number")))
            .collect()
    }
}

impl Installation {
    pub(super) fn daemon_uuid(&self) -> Uuid {
        self.daemon_id.parse().expect("a daemon ID")
    }

    pub(super) fn worktree_of(&self, ticket: &str) -> PathBuf {
        self.checkout.path().join(".worktrees").join(ticket)
    }
}

pub(super) fn distributed(world: &DaemonWorld) -> &Distributed {
    world.distributed.as_ref().expect("two installations")
}

pub(super) fn home(world: &DaemonWorld, site: Site) -> &StandaloneDaemon {
    let daemon = match site {
        Site::Desktop => &world.daemon,
        Site::Headless => &world.peer_daemon,
    };
    daemon.as_ref().expect("the installation is enrolled")
}

pub(super) fn build_log(world: &DaemonWorld) -> PathBuf {
    world.capture_dir.join("builds")
}

// Installations

async fn clone_of(origin: &ProjectFolder) -> ProjectFolder {
    let checkout = ProjectFolder::create();
    let from = origin.path().display().to_string();
    git(checkout.path(), &["clone", "-q", &from, "."]).await;
    checkout
}

/// A repository with one commit.
pub(super) async fn create_origin() -> ProjectFolder {
    let origin = ProjectFolder::create();
    git(origin.path(), &["init", "-q", "-b", "master"]).await;
    git(
        origin.path(),
        &["commit", "-q", "--allow-empty", "-m", "Start"],
    )
    .await;
    origin
}

/// Start both installations with the project enabled wherever it can be.
async fn install(world: &mut DaemonWorld, headless_has_location: bool, link: Option<SacrumLink>) {
    let origin = create_origin().await;
    let checkouts = [clone_of(&origin).await, clone_of(&origin).await];
    install_at(world, origin, checkouts, headless_has_location, link, None).await;
}

/// `remote` is that of the project's own repository, in checkouts that are
/// folders around several.
pub(super) async fn install_at(
    world: &mut DaemonWorld,
    origin: ProjectFolder,
    [desktop_checkout, headless_checkout]: [ProjectFolder; 2],
    headless_has_location: bool,
    link: Option<SacrumLink>,
    remote: Option<&str>,
) {
    let (desktop_id, desktop_token, project) = create_project_and_daemon(world).await;
    let (headless_id, headless_token) = create_daemon(world).await;
    let desktop_path = desktop_checkout.path().display().to_string();
    let headless_path = headless_checkout.path().display().to_string();
    let desktop_projects = [(project.as_str(), desktop_path.as_str())];
    let headless_projects = [(project.as_str(), headless_path.as_str())];

    // Only the desktop holds the account token; the headless home has nothing
    // but its own credentials.
    world.daemon_has_account_token = true;
    world.daemon_binds_location = true;
    world
        .enroll_standalone_daemon(&desktop_id, &desktop_token, &desktop_projects)
        .await;
    world.daemon_has_account_token = false;
    world.daemon_binds_location = headless_has_location;
    world.daemon_sacrum_url = link.as_ref().map(SacrumLink::url);
    world
        .enroll_peer_daemon(&headless_id, &headless_token, &headless_projects)
        .await;
    world.daemon_sacrum_url = None;

    require_locations(world, &project).await;
    if let Some(remote) = remote {
        world
            .run_vtb_ok(&["location", "origin", &project, remote], "location origin")
            .await;
    }
    let mut enabled_at = vec![desktop_id.clone()];
    if headless_has_location {
        enabled_at.push(headless_id.clone());
    }
    for daemon_id in &enabled_at {
        let args = ["location", "enable", &project, daemon_id];
        world.run_vtb_ok(&args, "location enable").await;
    }

    world
        .launch_enrolled_daemon(&DaemonWorld::registration_logs(&desktop_projects))
        .await;
    launch_headless(
        world,
        link.as_ref().map(SacrumLink::url),
        &DaemonWorld::registration_logs(&headless_projects),
    )
    .await;
    world.wait_for_daemon_online(&desktop_id).await;
    world.wait_for_daemon_online(&headless_id).await;
    wait_until_ready(world, &project, enabled_at.len()).await;

    let installation = |daemon_id, checkout| Installation {
        daemon_id,
        checkout,
        limit: None,
    };
    world.distributed = Some(Distributed {
        desktop: installation(desktop_id, desktop_checkout),
        headless: installation(headless_id, headless_checkout),
        origin,
        link,
        epic: String::new(),
        tickets: Vec::new(),
    });
}

async fn launch_headless(world: &mut DaemonWorld, sacrum_url: Option<String>, expected: &[String]) {
    world.daemon_sacrum_url = sacrum_url;
    world.launch_peer_daemon(expected).await;
    world.daemon_sacrum_url = None;
}

async fn require_locations(world: &mut DaemonWorld, project: &str) {
    let args = [
        "requirements",
        "set",
        project,
        "--enforce-locations",
        "on",
        "--enforce-capabilities",
        "on",
        "--save",
    ];
    world.run_vtb_ok(&args, "requirements set").await;
}

async fn wait_until_ready(world: &mut DaemonWorld, project: &str, count: usize) {
    let deadline = Instant::now() + READY_LIMIT;
    loop {
        let list = world.run_vtb_json(&["location", "list"]).await;
        world.assert_vtb_ok("location list");
        let list = list.expect("location list JSON");
        let states: Vec<_> = list["projects"]
            .as_array()
            .expect("projects")
            .iter()
            .filter(|row| row["id"] == project)
            .flat_map(|row| row["locations"].as_array().expect("locations"))
            .map(|location| location["state"].clone())
            .collect();
        if states.len() == count && states.iter().all(|state| state == "ready") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the project is not ready at {count} locations: {states:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

#[given("a desktop and a headless installation of one project")]
async fn two_installations(world: &mut DaemonWorld) {
    install(world, true, None).await;
}

#[given("a desktop and a headless installation of one project, whose connection can be cut")]
async fn two_installations_with_link(world: &mut DaemonWorld) {
    let link = SacrumLink::open(&world.sacrum_url).await;
    install(world, true, Some(link)).await;
}

#[given("a desktop installation and a headless one enrolled without a location")]
async fn headless_without_location(world: &mut DaemonWorld) {
    install(world, false, None).await;
}

#[given(expr = "the desktop runs at most {int} steps at once and the headless installation {int}")]
async fn limit_steps(world: &mut DaemonWorld, desktop: usize, headless: usize) {
    let client = world.graphql();
    let distributed = world.distributed.as_mut().expect("two installations");
    for (installation, limit) in [
        (&mut distributed.desktop, desktop),
        (&mut distributed.headless, headless),
    ] {
        client
            .set_max_concurrency(
                &installation.daemon_id,
                limit.try_into().expect("a small limit"),
            )
            .await
            .expect("limit the daemon");
        installation.limit = Some(limit);
    }
}

#[when("the headless installation goes offline")]
async fn headless_goes_offline(world: &mut DaemonWorld) {
    let peer = world.peer_daemon.as_mut().expect("headless installation");
    peer.stop().await;
    let daemon_id = distributed(world).headless.daemon_id.clone();
    world.wait_for_daemon_offline(&daemon_id).await;
}

#[when("the headless installation comes back")]
async fn headless_comes_back(world: &mut DaemonWorld) {
    let sacrum_url = distributed(world).link.as_ref().map(SacrumLink::url);
    launch_headless(world, sacrum_url, &[]).await;
}

// Tickets

/// Adds the step that builds a ticket where its workflow works.
pub(super) async fn create_build_step(
    world: &mut DaemonWorld,
    workflow: &str,
    order: i32,
) -> String {
    let log = build_log(world);
    std::fs::create_dir_all(&log).expect("create the build log");
    let build = format!(
        "let build = vtb::cmd::run(\"sh\", [\"-c\", {}, \"build\", task.id, {}], #{{}});\n\
         if build.exit_code != 0 {{ throw build.stderr; }}\n#{{}}",
        json!(BUILD),
        json!(log)
    );
    let object = json!({ "type": "object" });
    create_execute_step(world, workflow, "build", order, &build, object).await
}

/// Adds the first step of a ticket that works in a worktree of its own.
pub(super) async fn create_ticket_worktree_step(world: &mut DaemonWorld, workflow: &str) -> String {
    let object = json!({ "type": "object" });
    create_execute_step(world, workflow, "prepare", 0, PREPARE.trim(), object).await
}

async fn ticket_workflow(world: &mut DaemonWorld) -> String {
    let review = world
        .mock_response("review")
        .with_stdout_line(r#"{"type":"system","subtype":"init","session_id":"sess-review"}"#)
        .with_stdout_line(r#"{"type":"result","subtype":"success","is_error":false,"result":"reviewed","session_id":"sess-review","usage":{"input_tokens":1,"output_tokens":1} }"#)
        .build()
        .expect("review envelope");

    let workflow = create_workflow(world).await;
    let prepare = create_ticket_worktree_step(world, &workflow).await;
    let build = create_build_step(world, &workflow, 1).await;
    let review = json!({ "version": 1, "prompt": review });
    let review = create_step(world, &workflow, "review", "llm_inference", 2, review).await;
    let finish = create_step(world, &workflow, "finish", "finish", 3, Value::Null).await;
    connect(world, &prepare, &build).await;
    connect(world, &build, &review).await;
    connect(world, &review, &finish).await;
    workflow
}

async fn epic_workflow(world: &mut DaemonWorld) -> String {
    let workflow = create_workflow(world).await;
    let wait = create_step(world, &workflow, "wait", "wait_children", 0, json!({})).await;
    let finish = create_step(world, &workflow, "finish", "finish", 1, Value::Null).await;
    connect(world, &wait, &finish).await;
    workflow
}

pub(super) async fn add_task(world: &mut DaemonWorld, args: &[&str]) -> String {
    let created = world.run_vtb_json(&[&["add"], args].concat()).await;
    world.assert_vtb_ok("task add");
    let id = created.expect("task add JSON")["task_id"]
        .as_str()
        .expect("task ID")
        .to_owned();
    world.created_task_ids.push(id.clone());
    id
}

#[given(expr = "an epic with {int} tickets that build in their own worktrees")]
#[given(expr = "an epic with {int} ticket that builds in its own worktree")]
async fn epic_with_tickets(world: &mut DaemonWorld, count: usize) {
    let workflow = ticket_workflow(world).await;
    create_epic(world, count, &workflow).await;
}

/// An epic that waits for `count` tickets with this workflow.
pub(super) async fn create_epic(world: &mut DaemonWorld, count: usize, ticket_workflow: &str) {
    let workflow = epic_workflow(world).await;
    let epic = add_task(
        world,
        &[
            "Distributed epic",
            "--level",
            "epic",
            "--workflow",
            &workflow,
        ],
    )
    .await;

    let mut tickets = Vec::new();
    for number in 1..=count {
        let title = format!("Ticket {number}");
        let args = [
            &title,
            "--level",
            "ticket",
            "--parent",
            &epic,
            "--workflow",
            ticket_workflow,
        ];
        tickets.push(add_task(world, &args).await);
    }

    let distributed = world.distributed.as_mut().expect("two installations");
    distributed.epic = epic;
    distributed.tickets = tickets;
}

async fn place(world: &mut DaemonWorld, numbers: &str, site: Site) {
    let tickets = distributed(world).numbered(numbers);
    let location = home(world, site).installation_id().to_string();
    let mut args = vec!["place"];
    args.extend(tickets.iter().map(String::as_str));
    args.extend(["--at", &location]);
    world.run_vtb_ok(&args, "place").await;
}

#[when(expr = "I place tickets {string} at the desktop")]
async fn place_at_desktop(world: &mut DaemonWorld, numbers: String) {
    place(world, &numbers, Site::Desktop).await;
}

#[when(expr = "I place tickets {string} at the headless installation")]
async fn place_at_headless(world: &mut DaemonWorld, numbers: String) {
    place(world, &numbers, Site::Headless).await;
}

#[when(expr = "I require {string} for ticket {int}")]
async fn require(world: &mut DaemonWorld, requirement: String, number: usize) {
    let ticket = distributed(world).ticket(number);
    let args = ["place", &ticket, "--require", &requirement];
    world.run_vtb_ok(&args, "place --require").await;
}

#[when("I start the epic")]
async fn start_epic(world: &mut DaemonWorld) {
    let epic = distributed(world).epic.clone();
    world
        .run_vtb_ok(&["start-taskrun", &epic], "start the epic")
        .await;
}

#[when(expr = "I try to start ticket {int}")]
async fn try_to_start(world: &mut DaemonWorld, number: usize) {
    let ticket = distributed(world).ticket(number);
    world.run_vtb(&["start-taskrun", &ticket]).await;
}

#[given("the builds may finish")]
#[when("the builds may finish")]
async fn open_builds(world: &mut DaemonWorld) {
    std::fs::write(build_log(world).join("open"), "").expect("let the builds finish");
}

// Placement

async fn placement(world: &mut DaemonWorld, number: usize) -> TaskPlacement {
    let ticket = distributed(world).ticket(number);
    let report = world.run_vtb_json(&["place", &ticket]).await;
    world.assert_vtb_ok("place");
    let mut report = report.expect("place JSON");
    serde_json::from_value(report["placements"][0].take()).expect("a placement")
}

#[then(expr = "ticket {int} is blocked at the headless installation because it is offline")]
async fn blocked_offline(world: &mut DaemonWorld, number: usize) {
    let headless = home(world, Site::Headless).installation_id();
    let placement = placement(world, number).await;

    assert_eq!(placement.eligible().count(), 0, "{placement:?}");
    for candidate in &placement.candidates {
        let is_headless = candidate.location_id == Some(headless);
        assert_eq!(candidate.considered, is_headless, "{candidate:?}");
        if is_headless {
            assert_eq!(candidate.obstacles, [Obstacle::Offline]);
        }
    }
}

#[then(expr = "ticket {int} is blocked at both installations because {string} is missing")]
async fn blocked_requirement(world: &mut DaemonWorld, number: usize, requirement: String) {
    let locations = [Site::Desktop, Site::Headless].map(|site| home(world, site).installation_id());
    let placement = placement(world, number).await;

    for location in locations {
        let candidate = placement
            .candidates
            .iter()
            .find(|candidate| candidate.location_id == Some(location))
            .unwrap_or_else(|| panic!("{location} is no candidate: {placement:?}"));
        let missing = Obstacle::MissingCapability {
            requirement: requirement.clone(),
        };
        assert!(candidate.considered);
        assert_eq!(candidate.obstacles, [missing]);
    }
}

#[then("no ticket can be placed at the headless installation")]
async fn not_placeable(world: &mut DaemonWorld) {
    let daemon_id = distributed(world).headless.daemon_id.clone();
    let ticket = distributed(world).ticket(1);
    world.run_vtb(&["place", &ticket, "--at", &daemon_id]).await;
    assert_ne!(world.last_exit_code, 0, "{}", world.last_stdout);

    let placement = placement(world, 1).await;
    let desktop = home(world, Site::Desktop).installation_id();
    let eligible: Vec<_> = placement.eligible().map(|each| each.location_id).collect();
    assert_eq!(eligible, [Some(desktop)]);
}

#[then("the start is refused because of the requirements and nothing has run")]
async fn start_refused(world: &mut DaemonWorld) {
    assert_ne!(world.last_exit_code, 0, "{}", world.last_stdout);
    assert!(
        world.last_stderr.contains("against the task requirements"),
        "refused for another reason: {}",
        world.last_stderr
    );

    let ticket = distributed(world).ticket(1);
    let executions = world
        .graphql()
        .list_executions_for_task(crate::id(&ticket))
        .await
        .expect("list the ticket's executions");
    assert!(executions.is_empty(), "{executions:?}");
    for site in [Site::Desktop, Site::Headless] {
        assert!(!distributed(world).at(site).worktree_of(&ticket).exists());
    }
}

// Execution

/// Tickets whose build has written `kind` to the build log.
pub(super) fn logged(world: &DaemonWorld, kind: &str) -> BTreeSet<String> {
    let log = std::fs::read_dir(build_log(world)).expect("read the build log");
    log.filter_map(|entry| {
        let name = entry.expect("build log entry").file_name();
        let name = name.to_str().expect("build log names are UTF-8");
        name.strip_suffix(kind).map(str::to_owned)
    })
    .collect()
}

fn builds(world: &DaemonWorld) -> BTreeMap<String, Build> {
    let log = build_log(world);
    let read = |ticket: &str, kind: &str| {
        let path = log.join(format!("{ticket}.{kind}"));
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        text.trim().to_owned()
    };
    let time = |ticket: &str, kind: &str| read(ticket, kind).parse().expect("nanoseconds");

    logged(world, ".finished")
        .into_iter()
        .map(|ticket| {
            let build = Build {
                started: time(&ticket, "started"),
                finished: time(&ticket, "finished"),
                worktree: read(&ticket, "worktree").into(),
            };
            (ticket, build)
        })
        .collect()
}

/// Every directory below a checkout's worktrees that an agent was started in.
fn agent_worktrees(world: &DaemonWorld, site: Site) -> BTreeSet<PathBuf> {
    let captures = match site {
        Site::Desktop => world.capture_dir.clone(),
        Site::Headless => home(world, site).home().join("mock-captures"),
    };
    let launches = std::fs::read_to_string(captures.join("launches.jsonl")).unwrap_or_default();
    launches
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("a captured launch"))
        .map(|launch| PathBuf::from(launch["cwd"].as_str().expect("launch directory")))
        .filter(|directory| {
            directory
                .components()
                .any(|part| part.as_os_str() == ".worktrees")
        })
        .collect()
}

#[then(expr = "{int} desktop builds and {int} headless build run while the other tickets wait")]
async fn builds_at_limit(world: &mut DaemonWorld, desktop: usize, headless: usize) {
    let running = |world: &DaemonWorld| {
        let started = logged(world, ".started");
        [Site::Desktop, Site::Headless].map(|site| {
            let installation = distributed(world).at(site);
            let here = |ticket: &&String| installation.worktree_of(ticket).exists();
            started.iter().filter(here).count()
        })
    };

    let deadline = Instant::now() + RUN_LIMIT;
    while running(world) != [desktop, headless] {
        assert!(
            Instant::now() < deadline,
            "expected {desktop} and {headless} builds, found {:?}\ndesktop log:\n{}",
            running(world),
            world.daemon_log()
        );
        tokio::time::sleep(POLL).await;
    }

    tokio::time::sleep(WAITING_TICKETS_RETRIED).await;
    assert_eq!(running(world), [desktop, headless]);
}

#[then("the epic and its tickets are completed")]
async fn all_completed(world: &mut DaemonWorld) {
    let distributed = distributed(world);
    let mut tasks = distributed.tickets.clone();
    tasks.push(distributed.epic.clone());
    wait_for_tasks_completed(world, &tasks, RUN_LIMIT).await;
}

#[then(expr = "ticket {int} is completed while ticket {int} has not started")]
async fn completed_alone(world: &mut DaemonWorld, completed: usize, waiting: usize) {
    let completed = distributed(world).ticket(completed);
    let waiting = distributed(world).ticket(waiting);
    wait_for_tasks_completed(world, &[completed], RUN_LIMIT).await;

    let executions = world
        .graphql()
        .list_executions_for_task(crate::id(&waiting))
        .await
        .expect("list the waiting ticket's executions");
    assert!(executions.is_empty(), "{executions:?}");
}

/// Sacrum recorded one run, which `site` executed, and it was built once.
pub(super) async fn assert_built_once_at(world: &DaemonWorld, ticket: &str, site: Site) {
    let runs = world
        .graphql()
        .task_runs(crate::id(ticket))
        .await
        .expect("read the ticket's runs");
    let [run] = runs.as_slice() else {
        panic!("ticket {ticket} has {} runs", runs.len());
    };
    // Lists of runs leave out the owner; a run's log page has it.
    let run = world
        .graphql()
        .run_log_page(run.id, None)
        .await
        .expect("read the run")
        .task_run;
    let daemon_id = distributed(world).at(site).daemon_uuid();
    assert_eq!(run.actual_daemon_id, Some(daemon_id));
    let location = home(world, site).installation_id();
    assert_eq!(run.actual_location_id, Some(location));

    let attempts = build_log(world).join(format!("{ticket}.attempts"));
    let attempts = std::fs::read_to_string(attempts).expect("read the build's attempts");
    assert_eq!(attempts.lines().count(), 1, "ticket {ticket} was repeated");
}

/// The run Sacrum recorded, the build and the agent all belong to `site`, and
/// the other checkout has no trace of the ticket.
async fn assert_ran_only_at(world: &DaemonWorld, ticket: &str, site: Site) {
    assert_built_once_at(world, ticket, site).await;
    let here = distributed(world).at(site);
    let other = match site {
        Site::Desktop => Site::Headless,
        Site::Headless => Site::Desktop,
    };

    let worktree = here.worktree_of(ticket);
    assert_eq!(builds(world)[ticket].worktree, worktree);
    assert!(agent_worktrees(world, site).contains(&worktree));

    let elsewhere = distributed(world).at(other).worktree_of(ticket);
    assert!(!elsewhere.exists(), "{} exists", elsewhere.display());
    assert!(
        !agent_worktrees(world, other)
            .iter()
            .any(|directory| { directory.ends_with(Path::new(ticket)) })
    );
    let branch = format!("ticket-{ticket}");
    let elsewhere = distributed(world).at(other).checkout.path();
    assert_eq!(git(elsewhere, &["branch", "--list", &branch]).await, "");
}

#[then(expr = "tickets {string} ran only at the desktop")]
async fn ran_at_desktop(world: &mut DaemonWorld, numbers: String) {
    for ticket in distributed(world).numbered(&numbers) {
        assert_ran_only_at(world, &ticket, Site::Desktop).await;
    }
}

#[then(expr = "tickets {string} ran only at the headless installation")]
async fn ran_at_headless(world: &mut DaemonWorld, numbers: String) {
    for ticket in distributed(world).numbered(&numbers) {
        assert_ran_only_at(world, &ticket, Site::Headless).await;
    }
}

#[then(expr = "ticket {int} is completed by one of the installations")]
async fn completed_somewhere(world: &mut DaemonWorld, number: usize) {
    world.assert_vtb_ok("start the ticket");
    let ticket = distributed(world).ticket(number);
    wait_for_tasks_completed(world, std::slice::from_ref(&ticket), RUN_LIMIT).await;

    let site = if distributed(world).desktop.worktree_of(&ticket).exists() {
        Site::Desktop
    } else {
        Site::Headless
    };
    assert_ran_only_at(world, &ticket, site).await;
}

/// The most builds that ran at the same time. A build that ends when another
/// starts does not overlap it.
fn most_at_once(builds: &[&Build]) -> usize {
    builds
        .iter()
        .map(|build| {
            let at = build.started;
            let running = |other: &&&Build| other.started <= at && at < other.finished;
            builds.iter().filter(running).count()
        })
        .max()
        .unwrap_or(0)
}

#[then("the builds reached but never exceeded each limit")]
async fn within_limits(world: &mut DaemonWorld) {
    let builds = builds(world);
    for site in [Site::Desktop, Site::Headless] {
        let installation = distributed(world).at(site);
        let here: Vec<_> = builds
            .values()
            .filter(|build| build.worktree.starts_with(installation.checkout.path()))
            .collect();
        assert_eq!(Some(most_at_once(&here)), installation.limit, "{site:?}");
    }
}

#[then(expr = "the desktop reads from the headless installation what ticket {int} built")]
async fn read_remote_changes(world: &mut DaemonWorld, number: usize) {
    let ticket = distributed(world).ticket(number);
    let target = WorkspaceReadTarget {
        project_id: crate::id(&local_api::project_id(world)),
        task_id: crate::id(&ticket),
        location_id: home(world, Site::Headless).installation_id(),
    };
    local_api::connect(world).await;
    let request = LocalServerRequest::ReadRemoteWorkspace {
        connection_id: connection_id(world).await,
        target,
        operation: WorkspaceReadOperation::Changes,
    };
    let LocalServerResult::RemoteWorkspace(snapshot) =
        ok(world.local_api.client().rpc(request).await)
    else {
        panic!("ReadRemoteWorkspace did not return a workspace");
    };

    assert_eq!(snapshot.answer.target, target);
    let WorkspaceReadOutcome::Changes(changes) = snapshot.answer.outcome else {
        panic!("no changes: {:?}", snapshot.answer.outcome);
    };
    let [change] = changes.files.as_slice() else {
        panic!("expected one changed file: {:?}", changes.files);
    };
    assert_eq!(change.path, "result.txt");
    assert!(change.patch.contains(&format!("+built by {ticket}")));
}
