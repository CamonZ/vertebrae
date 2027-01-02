use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use hegel::{TestCase, generators as gs};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::*;
use crate::SacrumConfig;

const NOW: &str = "2026-12-31T10:00:00Z";

const MUST_RELEASE: &str = "worktree_decision_required";

/// A mixed fleet: location 0 is a Mac with Xcode, location 1 runs Linux.
const MAC: usize = 0;
const LINUX: usize = 1;

fn task_id(index: usize) -> TaskId {
    Uuid::from_u128(0x10 + index as u128).into()
}

fn location(index: usize) -> Uuid {
    Uuid::from_u128(0x20 + index as u128)
}

fn daemon(index: usize) -> Uuid {
    Uuid::from_u128(0x30 + index as u128)
}

fn pinned(index: usize) -> RequestedPlacement {
    RequestedPlacement::Pinned {
        location_id: location(index),
    }
}

fn host(index: usize) -> Value {
    let (os, tools) = if index == MAC {
        ("macos", json!({ "git": true, "xcode": true }))
    } else {
        ("linux", json!({ "git": true }))
    };
    json!({
        "id": daemon(index), "display_name": format!("location {index}"), "status": "active",
        "location_id": location(index), "connection_status": "online", "last_seen_at": NOW,
        "os": os, "health": "healthy",
        "capabilities": { "tools": tools, "providers": { "openai": index == LINUX } },
    })
}

fn run(task: &Value) -> Value {
    json!({
        "id": Uuid::from_u128(0x50), "task_id": task, "project_id": Uuid::from_u128(0x60),
        "status": "queued", "latest_step_execution_id": null,
        "actual_daemon_id": null, "actual_location_id": null, "admission_diagnosis": null,
    })
}

/// Sacrum's side of placement, with the rules of its `Tasks.Placement`.
#[derive(Clone, Debug, Default, PartialEq)]
struct TaskState {
    pin: Option<usize>,
    owner: Option<usize>,
    path: Option<String>,
    requirements: Vec<String>,
    running: bool,
    step_config: Value,
}

impl TaskState {
    /// The checks of `Placement.validate_request/2`, in its order.
    fn update(&mut self, variables: &Value) -> Result<(), &'static str> {
        let pin = match variables.get("pinned_location_id") {
            None => self.pin,
            Some(Value::Null) => None,
            Some(id) => Some((0..2).find(|at| *id == json!(location(*at))).unwrap()),
        };
        let requirements = variables
            .get("placement_requirements")
            .map_or(self.requirements.clone(), |value| {
                serde_json::from_value(value.clone()).unwrap()
            });
        let clear = variables.get("clear_workspace") == Some(&json!(true));
        let (owner, path) = if clear {
            (None, None)
        } else {
            (self.owner, self.path.clone())
        };

        let changed = pin != self.pin || requirements != self.requirements;
        if self.running && (changed || owner != self.owner) {
            return Err("workspace_locked");
        }
        let has_workspace = owner.is_some() || path.is_some();
        let conflicts = match pin {
            None => self.pin.is_some() && self.owner.is_none() && self.path.is_some() && !clear,
            Some(pin) => {
                has_workspace && owner != Some(pin) && !(owner.is_none() && self.pin == Some(pin))
            }
        };
        if conflicts {
            return Err(MUST_RELEASE);
        }

        *self = Self {
            pin,
            owner,
            path,
            requirements,
            ..self.clone()
        };
        Ok(())
    }
}

struct Sacrum {
    hosts: Vec<Value>,
    tasks: Vec<TaskState>,
    require_locations: bool,
    require_capabilities: bool,
    checkouts: Vec<Value>,
    /// Replaces the decision about a location: its reason and what is unmet.
    decided: BTreeMap<usize, (Option<&'static str>, Vec<&'static str>)>,
    /// The steps behind a missing execution profile. None for a server that
    /// has no such field.
    blocking_steps: Option<Vec<BlockingStep>>,
}

impl Sacrum {
    fn new(tasks: Vec<TaskState>) -> Self {
        let checkout = |index: usize| {
            json!({
                "location_id": location(index), "discovery": "PRESENT", "policy": "ALLOWED",
                "readiness": "READY", "available": true, "discovered_at": NOW,
            })
        };
        Self {
            hosts: vec![host(MAC), host(LINUX)],
            tasks,
            require_locations: false,
            require_capabilities: true,
            checkouts: vec![checkout(MAC), checkout(LINUX)],
            decided: BTreeMap::new(),
            blocking_steps: Some(Vec::new()),
        }
    }

    fn task(&self, id: &Value) -> Value {
        let index = self.index(id);
        let task = &self.tasks[index];
        let workspace = (task.owner.is_some() || task.path.is_some())
            .then(|| json!({ "daemon_id": task.owner.map(daemon), "worktree_path": task.path }));
        json!({
            "id": id, "key": format!("VTB-{}", index + 1), "title": format!("Task {}", index + 1),
            "pinned_location_id": task.pin.map(location),
            "placement_requirements": task.requirements,
            "workspace": workspace,
            "run_controls": { "active_run": task.running.then(|| run(id)) },
            "current_step": { "config": task.step_config },
            "project": {
                "require_locations": self.require_locations,
                "require_capabilities": self.require_capabilities,
                "availability": self.checkouts,
            },
        })
    }

    /// What `Sacrum.Tasks.Placement.explain/1` answers about the locations that
    /// a test decided about. It leaves out the others.
    fn decisions(&self, id: &Value) -> Value {
        let task = &self.tasks[self.index(id)];
        let rows: Vec<Value> = self
            .decided
            .iter()
            .filter(|(at, _)| task.owner.is_none_or(|owner| owner == **at))
            .filter(|(at, _)| task.pin.is_none_or(|pin| pin == **at))
            .map(|(at, (reason, unmet))| {
                json!({
                    "daemon_id": daemon(*at), "reason": reason, "unmet": unmet,
                    "blocking_steps": self.blocking_steps.as_deref().unwrap_or_default(),
                })
            })
            .collect();
        json!(rows)
    }

    fn index(&self, id: &Value) -> usize {
        (0..self.tasks.len())
            .find(|index| *id == json!(task_id(*index)))
            .unwrap()
    }

    fn answer(&mut self, body: &Value) -> Value {
        let variables = &body["variables"];
        if body["query"].as_str().unwrap().contains("mutation") {
            let index = self.index(&variables["id"]);
            return match self.tasks[index].update(variables) {
                Ok(()) => json!({ "data": { "update_task": { "id": variables["id"] } } }),
                Err(message) => json!({ "errors": [{ "message": message }] }),
            };
        }

        let asks_for_steps = body["query"].as_str().unwrap().contains("blocking_steps");
        if asks_for_steps && self.blocking_steps.is_none() {
            let message = "Cannot query field \"blocking_steps\" on type \"PlacementDecision\".";
            return json!({ "errors": [{ "message": message }] });
        }

        let mut data = Map::from_iter([("daemons".to_string(), json!(self.hosts))]);
        for (name, id) in variables.as_object().unwrap() {
            data.insert(name.replace("id", "task"), self.task(id));
            data.insert(name.replace("id", "decisions"), self.decisions(id));
        }
        json!({ "data": data })
    }
}

#[derive(Clone)]
struct Serve(Arc<Mutex<Sacrum>>);

impl Respond for Serve {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = request.body_json().unwrap();
        let answer = self.0.lock().unwrap().answer(&body);
        ResponseTemplate::new(200).set_body_json(answer)
    }
}

fn client(server: &MockServer) -> GraphqlClient {
    GraphqlClient::new(SacrumConfig::new(
        server.uri(),
        "token".into(),
        "irrelevant".into(),
    ))
}

async fn answering(response: impl Respond + 'static) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(response)
        .mount(&server)
        .await;
    server
}

async fn serve(sacrum: Sacrum) -> (MockServer, Arc<Mutex<Sacrum>>) {
    let state = Arc::new(Mutex::new(sacrum));
    (answering(Serve(Arc::clone(&state))).await, state)
}

async fn placement(sacrum: Sacrum) -> TaskPlacement {
    let (server, _) = serve(sacrum).await;
    let mut placements = client(&server)
        .task_placements(&[task_id(0)])
        .await
        .unwrap();
    placements.remove(0)
}

fn eligible(placement: &TaskPlacement) -> Vec<Uuid> {
    placement
        .eligible()
        .filter_map(|candidate| candidate.location_id)
        .collect()
}

fn missing(requirement: &str) -> Obstacle {
    Obstacle::MissingCapability {
        requirement: requirement.into(),
    }
}

/// The six-ticket split of the acceptance criterion.
#[tokio::test]
async fn six_tickets_are_split_over_two_locations_and_stay_there() {
    let (server, _) = serve(Sacrum::new(vec![TaskState::default(); 6])).await;
    let client = client(&server);
    let split = [(MAC, [0, 1, 4]), (LINUX, [2, 3, 5])];

    for (at, tasks) in split {
        let ids = tasks.map(task_id);
        let change = PlacementChange {
            requested: Some(pinned(at)),
            ..Default::default()
        };
        let results = client.place_tasks(&ids, &change).await.unwrap();

        let expected = ids.map(|task_id| PlacementResult {
            task_id,
            outcome: PlacementOutcome::Saved,
        });
        assert_eq!(results, expected);
    }

    let placements = client
        .task_placements(&[0, 1, 2, 3, 4, 5].map(task_id))
        .await
        .unwrap();
    let requested: Vec<_> = placements.iter().map(|task| task.requested).collect();
    assert_eq!(requested, [0, 0, 1, 1, 0, 1].map(pinned));
    for placement in &placements {
        assert_eq!(placement.resolved, None);
        assert_eq!(eligible(placement).len(), 1);
    }
}

/// Any bulk change gives each task the outcome Sacrum's rules give it alone,
/// and leaves refused tasks and tasks outside the change untouched.
#[hegel::test(test_cases = 150)]
fn a_bulk_change_is_the_sum_of_its_single_changes(tc: TestCase) {
    let optional_place = || gs::integers::<usize>().max_value(2);
    let place = |drawn: usize| (drawn < 2).then_some(drawn);

    let tasks: Vec<TaskState> = (0..4)
        .map(|_| {
            let owner = place(tc.draw(optional_place()));
            TaskState {
                // Sacrum never stores a pin that contradicts the owner.
                pin: place(tc.draw(optional_place()))
                    .filter(|pin| owner.is_none_or(|at| at == *pin)),
                owner,
                path: tc.draw(gs::booleans()).then(|| "/work/tree".into()),
                requirements: Vec::new(),
                running: tc.draw(gs::booleans()),
                step_config: Value::Null,
            }
        })
        .collect();
    let selected: Vec<usize> = (0..tc.draw(gs::integers::<usize>().max_value(6)))
        .map(|_| tc.draw(gs::integers::<usize>().max_value(3)))
        .collect();
    let change = PlacementChange {
        requested: match tc.draw(gs::integers::<usize>().max_value(3)) {
            0 => None,
            1 => Some(RequestedPlacement::Automatic),
            at => Some(pinned(at - 2)),
        },
        requirements: tc
            .draw(gs::booleans())
            .then(|| vec![" Tool:Xcode".into(), "tool:xcode".into()]),
        release_workspace: tc.draw(gs::booleans()),
    };

    let mut expected = tasks.clone();
    let mut outcomes = BTreeMap::new();
    for index in selected.iter().copied().collect::<BTreeSet<_>>() {
        let mut variables = json!({});
        match change.requested {
            None => {}
            Some(RequestedPlacement::Automatic) => variables["pinned_location_id"] = Value::Null,
            Some(RequestedPlacement::Pinned { location_id }) => {
                variables["pinned_location_id"] = json!(location_id);
            }
        }
        if change.requirements.is_some() {
            variables["placement_requirements"] = json!(["tool:xcode"]);
        }
        // A workspace is released to move the task, never when a pin leaves
        // it where it is.
        let is_pin = matches!(change.requested, Some(RequestedPlacement::Pinned { .. }));
        if change.release_workspace {
            let moves = expected[index].clone().update(&variables) == Err(MUST_RELEASE);
            variables["clear_workspace"] = json!(!is_pin || moves);
        }

        let outcome = match expected[index].update(&variables) {
            Ok(()) => PlacementOutcome::Saved,
            Err(MUST_RELEASE) => PlacementOutcome::Refused {
                reason: PlacementRefusal::WorkspaceElsewhere,
            },
            Err(_) => PlacementOutcome::Refused {
                reason: PlacementRefusal::ActiveRun,
            },
        };
        outcomes.insert(index, outcome);
    }

    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (server, sacrum) = serve(Sacrum::new(tasks)).await;
        let ids: Vec<TaskId> = selected.iter().copied().map(task_id).collect();
        let results = client(&server).place_tasks(&ids, &change).await.unwrap();

        assert_eq!(results.len(), outcomes.len());
        for (index, outcome) in outcomes {
            let of_task: Vec<_> = results
                .iter()
                .filter(|result| result.task_id == task_id(index))
                .map(|result| &result.outcome)
                .collect();
            assert_eq!(of_task, [&outcome]);
        }
        assert_eq!(sacrum.lock().unwrap().tasks, expected);
    });
}

#[tokio::test]
async fn xcode_work_is_only_eligible_on_a_ready_mac() {
    let wants_xcode = || {
        Sacrum::new(vec![TaskState {
            requirements: vec!["tool:xcode".into()],
            ..Default::default()
        }])
    };

    let routed = placement(wants_xcode()).await;
    assert_eq!(eligible(&routed), [location(MAC)]);
    assert_eq!(routed.candidates[LINUX].obstacles, [missing("tool:xcode")]);

    let mut mac_offline = wants_xcode();
    mac_offline.hosts[MAC]["connection_status"] = json!("offline");
    let nowhere = placement(mac_offline).await;
    assert!(eligible(&nowhere).is_empty());
    assert_eq!(nowhere.candidates[MAC].obstacles, [Obstacle::Offline]);

    let mut unenforced = wants_xcode();
    unenforced.require_capabilities = false;
    let anywhere = placement(unenforced).await;
    assert!(!anywhere.requirements_enforced);
    assert_eq!(eligible(&anywhere), [location(MAC), location(LINUX)]);
}

#[tokio::test]
async fn a_blocked_pin_never_falls_back_to_another_location() {
    let placement = placement(Sacrum::new(vec![TaskState {
        pin: Some(LINUX),
        requirements: vec!["tool:xcode".into()],
        ..Default::default()
    }]))
    .await;

    assert!(placement.candidates[MAC].obstacles.is_empty());
    assert!(!placement.candidates[MAC].considered);
    assert!(eligible(&placement).is_empty());
}

#[tokio::test]
async fn a_daemon_without_a_location_only_takes_automatic_tasks_of_projects_without_locations() {
    for (pin, require_locations, may_go) in [
        (None, false, true),
        (None, true, false),
        (Some(MAC), false, false),
    ] {
        let mut sacrum = Sacrum::new(vec![TaskState {
            pin,
            ..TaskState::default()
        }]);
        sacrum.require_capabilities = false;
        sacrum.require_locations = require_locations;
        sacrum.hosts[LINUX]["location_id"] = Value::Null;

        let placement = placement(sacrum).await;

        let unbound = placement.candidates.last().unwrap();
        assert_eq!(unbound.location_id, None);
        assert_eq!(unbound.considered, may_go);
        assert_eq!(
            placement
                .eligible()
                .any(|candidate| candidate.location_id.is_none()),
            may_go
        );
    }
}

#[tokio::test]
async fn an_assigned_workspace_keeps_an_automatic_task_where_it_is() {
    let assigned = placement(Sacrum::new(vec![TaskState {
        owner: Some(LINUX),
        path: Some("/work/tree".into()),
        ..Default::default()
    }]))
    .await;
    assert_eq!(assigned.requested, RequestedPlacement::Automatic);
    assert_eq!(assigned.worktree_path.as_deref(), Some("/work/tree"));
    assert_eq!(eligible(&assigned), [location(LINUX)]);

    let mut owner_gone = Sacrum::new(vec![TaskState {
        owner: Some(LINUX),
        ..Default::default()
    }]);
    owner_gone.hosts.remove(LINUX);
    let stranded = placement(owner_gone).await;
    assert_eq!(
        stranded.resolved,
        Some(ResolvedPlacement {
            daemon_id: daemon(LINUX),
            location_id: None,
            name: None,
        })
    );
    assert!(eligible(&stranded).is_empty());
}

#[tokio::test]
async fn each_obstacle_is_named() {
    type Prepare = fn(&mut Sacrum);
    let cases: [(Prepare, Vec<Obstacle>); 14] = [
        (|_| {}, vec![]),
        (
            |sacrum| sacrum.checkouts[MAC]["policy"] = json!("DENIED"),
            vec![Obstacle::ProjectDisabled],
        ),
        (
            |sacrum| sacrum.checkouts[MAC]["policy"] = json!("UNDECIDED"),
            vec![Obstacle::ProjectUndecided],
        ),
        (
            |sacrum| sacrum.checkouts[MAC]["discovery"] = json!("ABSENT"),
            vec![Obstacle::CheckoutMissing],
        ),
        (
            |sacrum| sacrum.checkouts.clear(),
            vec![Obstacle::CheckoutMissing],
        ),
        (
            |sacrum| {
                sacrum.tasks[0].requirements = ["memory_mib:8192", "cpu_cores:0", "tool:xcode"]
                    .map(Into::into)
                    .into();
            },
            vec![missing("cpu_cores:0")],
        ),
        (
            |sacrum| sacrum.checkouts[MAC]["readiness"] = json!("NOT_READY"),
            vec![Obstacle::CheckoutNotReady],
        ),
        (
            |sacrum| sacrum.checkouts[MAC]["readiness"] = json!("STALE"),
            vec![Obstacle::CheckoutNotReady],
        ),
        (
            |sacrum| sacrum.hosts[MAC]["capabilities"]["draining"] = json!(true),
            vec![Obstacle::Draining],
        ),
        (
            |sacrum| sacrum.hosts[MAC]["health"] = json!("degraded"),
            vec![Obstacle::Degraded],
        ),
        (
            |sacrum| sacrum.hosts[MAC]["capabilities"] = Value::Null,
            vec![Obstacle::Degraded],
        ),
        (
            |sacrum| {
                sacrum.tasks[0].step_config = json!({ "agent_config": { "provider": "OpenAI" } });
            },
            vec![missing("provider:openai")],
        ),
        (
            |sacrum| sacrum.tasks[0].step_config = json!({ "provider": "openai" }),
            vec![missing("provider:openai")],
        ),
        (
            |sacrum| {
                sacrum.require_capabilities = false;
                sacrum.checkouts.clear();
                sacrum.hosts[MAC]["health"] = json!("degraded");
            },
            vec![],
        ),
    ];

    for (number, (prepare, expected)) in cases.into_iter().enumerate() {
        let mut sacrum = Sacrum::new(vec![TaskState::default()]);
        prepare(&mut sacrum);
        let placement = placement(sacrum).await;
        assert_eq!(
            placement.candidates[MAC].obstacles, expected,
            "case {number}"
        );
    }
}

#[tokio::test]
async fn an_unanswered_change_is_told_apart_from_one_never_sent() {
    let outcome = async |client: GraphqlClient| {
        let results = client
            .place_tasks(&[task_id(0)], &PlacementChange::default())
            .await
            .unwrap();
        results[0].outcome.clone()
    };

    let broken = answering(ResponseTemplate::new(502)).await;
    assert_eq!(
        outcome(client(&broken)).await,
        PlacementOutcome::Unconfirmed
    );

    let unreachable = GraphqlClient::new(SacrumConfig::new(
        "http://127.0.0.1:1".into(),
        "token".into(),
        "".into(),
    ));
    assert_eq!(outcome(unreachable).await, PlacementOutcome::NotSent);

    let refusing = answering(ResponseTemplate::new(200).set_body_json(json!({
        "errors": [{ "message": "something new" }]
    })))
    .await;
    assert_eq!(
        outcome(client(&refusing)).await,
        PlacementOutcome::Refused {
            reason: PlacementRefusal::Other {
                message: "something new".into()
            }
        }
    );
}

#[tokio::test]
async fn a_blank_requirement_changes_nothing() {
    let (server, sacrum) = serve(Sacrum::new(vec![TaskState::default()])).await;
    let change = PlacementChange {
        requested: Some(pinned(MAC)),
        requirements: Some(vec!["tool:git".into(), " ".into()]),
        ..Default::default()
    };

    let refused = client(&server).place_tasks(&[task_id(0)], &change).await;

    assert!(matches!(
        refused,
        Err(DaemonServiceError::InvalidInput { .. })
    ));
    assert_eq!(sacrum.lock().unwrap().tasks, [TaskState::default()]);
}

#[tokio::test]
async fn a_sacrum_without_placement_is_named_as_such() {
    let message = "Cannot query field \"pinned_location_id\" on type \"Task\".";
    let server = answering(
        ResponseTemplate::new(200).set_body_json(json!({ "errors": [{ "message": message }] })),
    )
    .await;

    assert!(matches!(
        client(&server).task_placements(&[task_id(0)]).await,
        Err(DaemonServiceError::LocationsUnsupported)
    ));
}

/// Sacrum's answer about a location stands, whatever the last reports suggest.
#[hegel::test(test_cases = 200)]
fn a_location_is_eligible_exactly_when_sacrum_has_no_reason_against_it(tc: TestCase) {
    let reasons = [
        None,
        Some("daemon_unavailable"),
        Some("checkout_not_ready"),
        Some("location_offline"),
        Some("location_draining"),
        Some("missing_capability"),
        Some("missing_execution_profile"),
        Some("location_degraded"),
        Some("location_saturated"),
        Some("resources_unknown"),
        Some("insufficient_resources"),
        Some("a_reason_of_tomorrow"),
    ];
    let mut sacrum = Sacrum::new(vec![TaskState {
        requirements: vec!["tool:xcode".into(), "memory_mib:8192".into()],
        ..Default::default()
    }]);
    let mut expected = Vec::new();
    for at in [MAC, LINUX] {
        let reason = tc.draw(gs::sampled_from(reasons.to_vec()));
        let online = tc.draw(gs::booleans());
        let policy = tc.draw(gs::sampled_from(vec!["UNDECIDED", "ALLOWED", "DENIED"]));

        sacrum.decided.insert(at, (reason, vec![]));
        sacrum.checkouts[at]["policy"] = json!(policy);
        if !online {
            sacrum.hosts[at]["connection_status"] = json!("offline");
        }
        if reason.is_none() && online {
            expected.push(location(at));
        }
    }

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let placement = runtime.block_on(placement(sacrum));

    assert_eq!(eligible(&placement), expected);
}

#[tokio::test]
async fn each_reason_of_sacrum_is_told_with_what_it_is_about() {
    let resources = || vec!["memory_mib".to_string()];
    let cases = [
        ("daemon_unavailable", vec![], vec![Obstacle::Offline]),
        ("location_offline", vec![], vec![Obstacle::Offline]),
        (
            "checkout_not_ready",
            vec![],
            vec![Obstacle::CheckoutNotReady],
        ),
        ("location_draining", vec![], vec![Obstacle::Draining]),
        (
            "missing_capability",
            vec!["tool:xcode", "os:macos"],
            vec![missing("tool:xcode"), missing("os:macos")],
        ),
        ("missing_capability", vec![], vec![Obstacle::Degraded]),
        ("location_degraded", vec![], vec![Obstacle::Degraded]),
        ("location_saturated", vec![], vec![Obstacle::Saturated]),
        (
            "resources_unknown",
            vec!["memory_mib"],
            vec![Obstacle::ResourcesUnknown {
                resources: resources(),
            }],
        ),
        (
            "insufficient_resources",
            vec!["memory_mib"],
            vec![Obstacle::InsufficientResources {
                resources: resources(),
            }],
        ),
        (
            "placement_policy_unmet",
            vec!["service:docker (unavailable)"],
            vec![Obstacle::RequirementsUnmet {
                unmet: vec!["service:docker (unavailable)".into()],
            }],
        ),
        (
            "a_reason_of_tomorrow",
            vec![],
            vec![Obstacle::Other {
                reason: "a_reason_of_tomorrow".into(),
            }],
        ),
    ];

    for (reason, unmet, expected) in cases {
        let mut sacrum = Sacrum::new(vec![TaskState::default()]);
        sacrum.decided.insert(MAC, (Some(reason), unmet));

        let placement = placement(sacrum).await;

        assert_eq!(placement.candidates[MAC].obstacles, expected, "{reason}");
        assert!(placement.candidates[LINUX].obstacles.is_empty());
    }
}

#[tokio::test]
async fn a_checkout_that_is_not_ready_is_explained_by_what_the_owner_can_do() {
    for (reason, before) in [
        ("checkout_not_ready", vec![]),
        ("daemon_unavailable", vec![Obstacle::Offline]),
    ] {
        for (field, value, obstacle) in [
            ("policy", "DENIED", Obstacle::ProjectDisabled),
            ("policy", "UNDECIDED", Obstacle::ProjectUndecided),
            ("discovery", "ABSENT", Obstacle::CheckoutMissing),
        ] {
            let mut sacrum = Sacrum::new(vec![TaskState::default()]);
            sacrum.decided.insert(MAC, (Some(reason), vec![]));
            sacrum.checkouts[MAC][field] = json!(value);

            let placement = placement(sacrum).await;

            let expected: Vec<_> = before.iter().cloned().chain([obstacle]).collect();
            assert_eq!(placement.candidates[MAC].obstacles, expected);
        }
    }
}

fn blocking_step(problem: LaunchProblem) -> BlockingStep {
    BlockingStep {
        task_id: task_id(0),
        workflow_id: Uuid::from_u128(0x40),
        workflow_name: Some("Ticket".into()),
        step_id: Uuid::from_u128(0x50),
        step_name: Some("Implement".into()),
        operation: "llm_inference".into(),
        harness: Some("acp".into()),
        provider: Some("antigravity_wf".into()),
        model: None,
        problem,
    }
}

#[tokio::test]
async fn a_location_that_cannot_launch_a_step_names_it() {
    for (code, problem) in [
        ("missing", LaunchProblem::Missing),
        ("unavailable", LaunchProblem::Unavailable),
        ("unknown", LaunchProblem::Unknown),
        ("stale", LaunchProblem::Stale),
        ("operation_unsupported", LaunchProblem::OperationUnsupported),
        ("model_unsupported", LaunchProblem::ModelUnsupported),
    ] {
        assert_eq!(json!(problem), json!(code));

        let steps = vec![blocking_step(problem)];
        let mut sacrum = Sacrum::new(vec![TaskState::default()]);
        sacrum
            .decided
            .insert(MAC, (Some("missing_execution_profile"), vec![]));
        sacrum.blocking_steps = Some(steps.clone());

        let placement = placement(sacrum).await;

        assert_eq!(
            placement.candidates[MAC].obstacles,
            [Obstacle::CannotLaunch { steps }]
        );
    }

    let tomorrow: LaunchProblem = serde_json::from_value(json!("on_fire")).unwrap();
    assert_eq!(tomorrow, LaunchProblem::Unrecognized);
}

#[tokio::test]
async fn a_sacrum_that_does_not_check_launches_still_explains_placement() {
    let mut sacrum = Sacrum::new(vec![TaskState::default()]);
    sacrum
        .decided
        .insert(MAC, (Some("location_saturated"), vec![]));
    sacrum.blocking_steps = None;

    let placement = placement(sacrum).await;

    assert_eq!(placement.candidates[MAC].obstacles, [Obstacle::Saturated]);
    assert_eq!(eligible(&placement), [location(LINUX)]);
}
