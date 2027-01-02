//! `vtb place` and `vtb location explain` against a model of Sacrum's admission.

use std::collections::BTreeSet;

use clap::Parser;
use hegel::{TestCase, generators as gs};
use serde_json::{Value, json};
use uuid::Uuid;
use vertebrae_cli::CliArgs;
use vertebrae_cli::commands::CommandResult;
use vertebrae_core::ServiceError;
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

const TASK: &str = "cccccccc-0000-4000-8000-000000000001";
const PROJECT: &str = "dddddddd-0000-4000-8000-000000000001";
const SECRET: &str = "sac_SECRET";

/// What is true of one machine. The model decides from these facts alone.
#[derive(Debug, Clone)]
struct Machine {
    connected: bool,
    /// None when the owner decided nothing.
    enabled: Option<bool>,
    /// None when no checkout was reported.
    ready: Option<bool>,
    fresh: bool,
    /// None before the first complete inventory.
    listed: Option<bool>,
    has_xcode: bool,
    /// What a report says against launching the workflow's steps with
    /// `antigravity_wf`. None when it can.
    launch_problem: Option<&'static str>,
    limit: usize,
    steps: usize,
    /// None when the last resource report expired.
    free_memory: Option<u64>,
}

impl Machine {
    fn idle() -> Self {
        Self {
            connected: true,
            enabled: Some(true),
            ready: Some(true),
            fresh: true,
            listed: Some(true),
            has_xcode: true,
            launch_problem: None,
            limit: 2,
            steps: 0,
            free_memory: Some(8),
        }
    }

    fn draw(tc: &TestCase) -> Self {
        let likely = || tc.draw(gs::integers::<u8>().max_value(4)) > 0;
        let optional = || likely().then(likely);
        let enabled = optional();
        Self {
            connected: likely(),
            enabled,
            // Sacrum forgets the report when the policy changes.
            ready: optional().filter(|_| enabled == Some(true)),
            fresh: likely(),
            listed: optional(),
            has_xcode: likely(),
            launch_problem: (!likely()).then(|| {
                tc.draw(gs::sampled_from(vec![
                    "missing",
                    "unavailable",
                    "unknown",
                    "stale",
                ]))
            }),
            limit: tc.draw(gs::integers::<usize>().min_value(1).max_value(2)),
            steps: tc.draw(gs::integers::<usize>().max_value(2)),
            free_memory: likely().then(|| tc.draw(gs::integers::<u64>().max_value(8))),
        }
    }

    fn has_checkout(&self) -> bool {
        self.enabled == Some(true)
            && self.ready == Some(true)
            && self.fresh
            && self.listed != Some(false)
    }

    fn rejection(&self, world: &World) -> Option<(&'static str, Vec<&'static str>)> {
        if !world.checks_capabilities {
            return None;
        }
        if !self.has_checkout() {
            return Some(("checkout_not_ready", vec![]));
        }
        if !self.connected {
            return Some(("daemon_unavailable", vec![]));
        }
        if world.needs_xcode && !self.has_xcode {
            return Some(("missing_capability", vec!["tool:xcode"]));
        }
        if self.launch_problem.is_some() {
            return Some((
                "missing_execution_profile",
                vec!["harness:acp/provider:antigravity_wf"],
            ));
        }
        if self.steps >= self.limit {
            return Some(("location_saturated", vec![]));
        }
        let wanted = world.memory?;
        match self.free_memory {
            None => Some(("resources_unknown", vec!["memory_mib"])),
            Some(free) if free < wanted => Some(("insufficient_resources", vec!["memory_mib"])),
            Some(_) => None,
        }
    }

    /// Two steps of the workflow name the same provider.
    fn blocking_steps(&self) -> Value {
        let step = |index: u128, name: &str| {
            json!({
                "task_id": TASK, "workflow_id": Uuid::from_u128(0x40), "workflow_name": "Ticket",
                "step_id": Uuid::from_u128(0x50 + index), "step_name": name,
                "operation": "llm_inference", "harness": "acp", "provider": "antigravity_wf",
                "model": null, "problem": self.launch_problem,
            })
        };
        json!([step(0, "Implement"), step(1, "Review")])
    }

    fn availability(&self, index: usize) -> Option<Value> {
        let listed = self.listed == Some(true);
        if self.enabled.is_none() && !listed {
            return None;
        }
        Some(json!({
            "location_id": location(index),
            "discovery": match self.listed {
                None => "UNKNOWN",
                Some(true) => "PRESENT",
                Some(false) => "ABSENT",
            },
            "policy": match self.enabled {
                None => "UNDECIDED",
                Some(true) => "ALLOWED",
                Some(false) => "DENIED",
            },
            "readiness": match self.ready {
                None => "UNKNOWN",
                Some(_) if !self.fresh => "STALE",
                Some(false) => "NOT_READY",
                Some(true) => "READY",
            },
            "available": self.has_checkout(),
            "discovered_at": listed.then_some("2026-12-31T10:00:00Z"),
        }))
    }
}

#[derive(Debug, Clone)]
struct World {
    machines: Vec<Machine>,
    checks_locations: bool,
    checks_capabilities: bool,
    needs_xcode: bool,
    memory: Option<u64>,
    pin: Option<usize>,
    owner: Option<usize>,
}

fn location(index: usize) -> Uuid {
    Uuid::from_u128(0x20 + index as u128)
}

fn daemon(index: usize) -> Uuid {
    Uuid::from_u128(0x30 + index as u128)
}

fn name(index: usize) -> String {
    format!("machine-{index}")
}

impl World {
    fn of(machines: Vec<Machine>) -> Self {
        Self {
            machines,
            checks_locations: true,
            checks_capabilities: true,
            needs_xcode: false,
            memory: None,
            pin: None,
            owner: None,
        }
    }

    fn draw(tc: &TestCase) -> Self {
        let machines: Vec<Machine> = (0..tc.draw(gs::integers::<usize>().max_value(4)))
            .map(|_| Machine::draw(tc))
            .collect();
        let somewhere = || {
            let drawn = tc.draw(gs::integers::<usize>().max_value(11));
            (drawn < machines.len()).then_some(drawn)
        };
        let owner = somewhere();
        Self {
            // Sacrum never stores a pin that contradicts the owner.
            pin: somewhere().filter(|pin| owner.is_none_or(|at| at == *pin)),
            owner,
            checks_locations: tc.draw(gs::booleans()),
            checks_capabilities: tc.draw(gs::integers::<u8>().max_value(3)) > 0,
            needs_xcode: tc.draw(gs::booleans()),
            memory: tc
                .draw(gs::booleans())
                .then(|| tc.draw(gs::integers::<u64>().min_value(1).max_value(8))),
            machines,
        }
    }

    fn allowed(&self) -> BTreeSet<usize> {
        (0..self.machines.len())
            .filter(|at| self.pin.is_none_or(|pin| pin == *at))
            .filter(|at| self.owner.is_none_or(|owner| owner == *at))
            .collect()
    }

    /// Where a run that starts now goes. It is found by looking for the least
    /// loaded machine that can take it, without ranking or explaining.
    fn admit(&self) -> Option<usize> {
        let able = self.allowed().into_iter().filter(|at| {
            let machine = &self.machines[*at];
            let checkout =
                machine.has_checkout() || !(self.checks_locations || self.checks_capabilities);
            let reachable =
                machine.connected || (self.owner == Some(*at) && !self.checks_capabilities);
            let capable = !self.checks_capabilities
                || ((machine.has_xcode || !self.needs_xcode)
                    && machine.launch_problem.is_none()
                    && machine.steps < machine.limit
                    && self.memory.is_none_or(|wanted| {
                        machine.free_memory.is_some_and(|free| free >= wanted)
                    }));
            checkout && reachable && capable
        });
        able.min_by_key(|at| {
            let load = self.machines[*at].steps;
            (if self.checks_capabilities { load } else { 0 }, *at)
        })
    }

    /// Follows `Sacrum.Tasks.Placement.explain/1`.
    fn decisions(&self) -> Value {
        let listed = self.allowed().into_iter().filter(|at| {
            self.checks_capabilities || !self.checks_locations || self.machines[*at].has_checkout()
        });
        let (mut reachable, offline): (Vec<usize>, Vec<usize>) =
            listed.partition(|at| self.machines[*at].connected || self.owner == Some(*at));
        if self.checks_capabilities {
            reachable.sort_by_key(|at| {
                let machine = &self.machines[*at];
                (!machine.has_checkout(), machine.steps, *at)
            });
        }

        let row = |at: usize, rejection: Option<(&str, Vec<&str>)>| {
            let (reason, unmet) = rejection.unzip();
            let blocking_steps = if reason == Some("missing_execution_profile") {
                self.machines[at].blocking_steps()
            } else {
                json!([])
            };
            json!({
                "daemon_id": daemon(at), "location_id": location(at),
                "reason": reason, "unmet": unmet.unwrap_or_default(),
                "blocking_steps": blocking_steps,
            })
        };
        let ranked = reachable
            .into_iter()
            .map(|at| row(at, self.machines[at].rejection(self)));
        let unranked = offline
            .into_iter()
            .map(|at| row(at, Some(("daemon_unavailable", vec![]))));
        ranked.chain(unranked).collect()
    }

    fn answer(&self) -> Value {
        let machines = || self.machines.iter().enumerate();
        let daemons: Vec<Value> = machines()
            .map(|(at, machine)| {
                json!({
                    "id": daemon(at), "display_name": name(at), "status": "active",
                    "location_id": location(at), "last_seen_at": "2026-12-31T10:00:00Z",
                    "connection_status": if machine.connected { "online" } else { "offline" },
                    "os": "linux", "health": "healthy", "capabilities": {},
                    "access_token": SECRET,
                })
            })
            .collect();
        let availability: Vec<Value> = machines()
            .filter_map(|(at, machine)| machine.availability(at))
            .collect();
        let settings = json!({
            "id": PROJECT, "name": "Alpha", "slug": "alpha", "origin": "git.test/team/alpha",
            "require_locations": self.checks_locations,
            "require_capabilities": self.checks_capabilities,
            "locations": [], "availability": availability,
        });
        let task = json!({
            "id": TASK, "key": "VTB-1", "title": "Build the app",
            "pinned_location_id": self.pin.map(location),
            "placement_requirements": [],
            "workspace": self.owner.map(|at| json!({
                "daemon_id": daemon(at), "worktree_path": null,
            })),
            "run_controls": null, "current_step": null,
            "project": settings,
        });
        json!({ "data": {
            "daemons": daemons, "projects": [settings],
            "task0": task, "decisions0": self.decisions(),
        } })
    }

    /// What the command prints without and with `--json`. Any request that
    /// could change something fails the test.
    async fn ask(&self, args: &[&str]) -> (String, Value) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(self.answer()))
            .mount(&server)
            .await;

        let text = run(&server, args).await.unwrap().to_string();
        let json = run(&server, &[args, &["--json"]].concat()).await.unwrap();
        let CommandResult::Json(json) = json else {
            panic!("expected JSON");
        };

        for request in server.received_requests().await.unwrap() {
            let body: Value = request.body_json().unwrap();
            let query = body["query"].as_str().unwrap();
            assert!(!query.contains("mutation"), "{query}");
        }
        assert!(!format!("{text}{json}").contains(SECRET));
        (text, json)
    }
}

async fn run(server: &MockServer, args: &[&str]) -> Result<CommandResult, ServiceError> {
    let client = GraphqlClient::new(SacrumConfig::new(
        server.uri(),
        SECRET.into(),
        PROJECT.into(),
    ));
    let args = CliArgs::try_parse_from([&["vtb"], args].concat()).unwrap();
    let mut command = args.command.unwrap();
    command.resolve_ids(&client).await?;
    if args.json {
        command.execute_json(&client).await
    } else {
        command.execute(&client).await
    }
}

/// The machines on the lines of `vtb place` that start with `label`.
fn on_lines(text: &str, label: &str) -> Vec<usize> {
    text.lines()
        .filter_map(|line| line.trim_start().strip_prefix(label))
        .flat_map(|rest| rest.split("machine-").skip(1))
        .map(|rest| rest[..1].parse().unwrap())
        .collect()
}

/// Generated fleets, tasks and project settings: the first location named is
/// where admission sends the run, and every location the task may use is
/// explained exactly once.
#[hegel::test(test_cases = 300)]
fn the_explanation_names_the_location_that_admission_picks(tc: TestCase) {
    let world = World::draw(&tc);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (text, json) = runtime.block_on(world.ask(&["place", TASK]));

    let eligible = on_lines(&text, "eligible");
    assert_eq!(eligible.first().copied(), world.admit(), "{text}");
    assert_eq!(eligible.is_empty(), text.contains("nowhere"), "{text}");

    let mut explained = eligible;
    explained.extend(on_lines(&text, "blocked"));
    explained.extend(on_lines(&text, "excluded"));
    explained.sort_unstable();
    assert_eq!(
        explained,
        world.allowed().into_iter().collect::<Vec<_>>(),
        "{text}"
    );

    let codes = |rows: &Value| -> Vec<Value> {
        let rows = rows.as_array().unwrap().iter();
        rows.map(|row| {
            json!([
                row["daemon_id"],
                row["reason"],
                row["unmet"],
                row["blocking_steps"]
            ])
        })
        .collect()
    };
    assert_eq!(
        codes(&json["placements"][0]["decisions"]),
        codes(&world.decisions())
    );
}

#[hegel::test(test_cases = 150)]
fn a_project_is_explained_at_every_location(tc: TestCase) {
    let world = World::draw(&tc);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (text, json) = runtime.block_on(world.ask(&["location", "explain", "alpha"]));

    let sections: Vec<&str> = text.split("\n\n").skip(1).collect();
    let locations = json["locations"].as_array().unwrap();
    assert_eq!(locations.len(), world.machines.len());

    for (at, machine) in world.machines.iter().enumerate() {
        assert!(sections[at].starts_with(&name(at)), "{text}");
        let said_available = sections[at].contains("available  yes");
        assert_eq!(said_available, machine.has_checkout(), "{text}");

        let checkout = &locations[at]["checkout"];
        let Some(facts) = machine.availability(at) else {
            assert!(checkout.is_null());
            continue;
        };
        for fact in ["discovery", "policy", "readiness"] {
            let code = facts[fact].as_str().unwrap().to_lowercase();
            assert_eq!(checkout[fact], json!(code));
        }
    }
}

#[tokio::test]
async fn place_names_a_missing_tool_a_full_host_and_a_blocked_pin() {
    let bare = Machine {
        has_xcode: false,
        ..Machine::idle()
    };
    let full = Machine {
        steps: 2,
        ..Machine::idle()
    };
    let mut world = World::of(vec![bare, full, Machine::idle()]);
    world.needs_xcode = true;

    let (text, _) = world.ask(&["place", TASK]).await;
    assert_eq!(
        text,
        "\
VTB-1  Build the app
  requested  automatic
  resolved   not yet
  eligible   machine-2
  blocked    machine-0: does not have tool:xcode
  blocked    machine-1: runs as many steps as its limit allows"
    );

    world.pin = Some(0);
    let (text, _) = world.ask(&["place", TASK]).await;
    assert_eq!(
        text,
        "\
VTB-1  Build the app
  requested  machine-0
  resolved   not yet
  eligible   nowhere
  blocked    machine-0: does not have tool:xcode"
    );
}

#[tokio::test]
async fn place_names_the_steps_a_location_cannot_launch_and_why() {
    for (problem, told) in [
        ("missing", "is not set up there"),
        (
            "unavailable",
            "is not installed, configured or signed in there",
        ),
        ("unknown", "has not confirmed there that it is signed in"),
        ("stale", "was last reported too long ago"),
        ("operation_unsupported", "does not run llm inference steps"),
        ("model_unsupported", "does not offer the model"),
    ] {
        let unable = Machine {
            launch_problem: Some(problem),
            ..Machine::idle()
        };

        let (text, _) = World::of(vec![unable, Machine::idle()])
            .ask(&["place", TASK])
            .await;

        let blocked = format!(
            "blocked    machine-0: cannot launch Ticket / Implement, Ticket / Review: \
             antigravity_wf through acp {told}"
        );
        assert!(text.ends_with(&blocked), "{text}");
        assert!(text.contains("eligible   machine-1\n"), "{text}");
    }
}

#[tokio::test]
async fn place_names_resource_pressure() {
    let pressed = Machine {
        free_memory: Some(1),
        ..Machine::idle()
    };
    let silent = Machine {
        free_memory: None,
        ..Machine::idle()
    };
    let mut world = World::of(vec![pressed, silent]);
    world.memory = Some(4);

    let (text, _) = world.ask(&["place", TASK]).await;

    assert!(text.contains("machine-0: does not have enough memory_mib left"));
    assert!(text.contains("machine-1: has not reported lately how much memory_mib it has"));
}

/// Without `requireCapabilities`, Sacrum leaves these out of its decisions.
#[tokio::test]
async fn place_names_what_excludes_a_location() {
    let denied = Machine {
        enabled: Some(false),
        ready: None,
        ..Machine::idle()
    };
    let undecided = Machine {
        enabled: None,
        ready: None,
        ..Machine::idle()
    };
    let stale = Machine {
        fresh: false,
        ..Machine::idle()
    };
    let mut world = World::of(vec![denied, undecided, stale, Machine::idle()]);
    world.checks_capabilities = false;

    let (text, _) = world.ask(&["place", TASK]).await;

    for line in [
        "eligible   machine-3\n",
        "excluded   machine-0: you disabled the project there",
        "excluded   machine-1: has a checkout, but the project is not enabled there",
        "excluded   machine-2: the last report of its checkout is too old",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
}

/// Nobody enabled the project anywhere, and its settings are the defaults.
#[tokio::test]
async fn automatic_selection_needs_no_membership_by_default() {
    let fresh_install = Machine {
        enabled: None,
        ready: None,
        listed: None,
        ..Machine::idle()
    };
    let mut world = World::of(vec![fresh_install]);
    world.checks_locations = false;
    world.checks_capabilities = false;

    let (placed, _) = world.ask(&["place", TASK]).await;
    assert!(placed.contains("requested  automatic"), "{placed}");
    assert!(placed.contains("eligible   machine-0"), "{placed}");

    let (explained, json) = world.ask(&["location", "explain", "alpha"]).await;
    assert!(
        explained.contains("does not require a checkout"),
        "{explained}"
    );
    assert_eq!(json["requires_checkout"], false);
}

#[tokio::test]
async fn a_reason_this_client_does_not_know_is_passed_on() {
    let mut answer = World::of(vec![Machine::idle()]).answer();
    answer["data"]["decisions0"][0]["reason"] = json!("location_on_fire");
    answer["data"]["decisions0"][0]["unmet"] = json!(["sprinkler"]);
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(answer))
        .mount(&server)
        .await;

    let text = run(&server, &["place", TASK]).await.unwrap().to_string();
    assert!(
        text.contains("machine-0: location_on_fire (sprinkler)"),
        "{text}"
    );
}

#[tokio::test]
async fn a_sacrum_without_decisions_or_availability_is_named_as_such() {
    for (args, field) in [
        (vec!["place", TASK], "placement_decisions"),
        (vec!["location", "explain", "alpha"], "availability"),
    ] {
        let server = MockServer::start().await;
        let refusal = format!("Cannot query field \"{field}\" on type \"X\".");
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "errors": [{ "message": refusal }] })),
            )
            .mount(&server)
            .await;

        let Err(error) = run(&server, &args).await else {
            panic!("{field} is missing");
        };
        let error = error.to_string();
        assert!(error.contains("does not support"), "{error}");
        assert!(!error.contains(SECRET), "{error}");
    }
}
