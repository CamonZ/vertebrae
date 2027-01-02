use std::collections::BTreeSet;

use hegel::{TestCase, generators as gs};
use serde_json::{Value, json};
use uuid::Uuid;
use vertebrae_core::{AdmissionCategory, TaskRunStatus};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;
use crate::{GraphqlClient, SacrumConfig, TaskPlacement};

const MAC: usize = 0;
const OMARCHY: usize = 1;
/// A daemon that left the account.
const GONE: usize = 2;
const NAMES: [&str; 2] = ["Mac", "Omarchy"];

fn task(index: usize) -> Uuid {
    Uuid::from_u128(0x10 + index as u128)
}

fn location(index: usize) -> Uuid {
    Uuid::from_u128(0x20 + index as u128)
}

fn daemon(index: usize) -> Uuid {
    Uuid::from_u128(0x30 + index as u128)
}

/// One task's run as Sacrum has it.
#[derive(Clone, Debug)]
struct Run {
    status: &'static str,
    has_step: bool,
    runs_at: Option<usize>,
    /// The expected daemon and the blocking tasks.
    diagnosis: Option<(Option<usize>, Vec<usize>)>,
}

impl Run {
    fn row(&self) -> Value {
        json!({
            "id": Uuid::from_u128(0x50), "task_id": task(0), "project_id": Uuid::from_u128(0x60),
            "status": self.status,
            "latest_step_execution_id": self.has_step.then(|| Uuid::from_u128(0x70)),
            "actual_daemon_id": self.runs_at.map(daemon),
            "actual_location_id": self.runs_at.map(location),
            "admission_diagnosis": self.diagnosis.as_ref().map(|(expected, blockers)| json!({
                "code": "child_daemon_conflict", "category": "OWNER_CONFLICT",
                "assigned_daemon_id": daemon(OMARCHY), "assigned_location_id": location(OMARCHY),
                "expected_daemon_id": expected.map(daemon),
                "expected_location_id": expected.map(location),
                "pinned_location_id": null,
                "blocker_task_ids": blockers.iter().copied().map(task).collect::<Vec<_>>(),
                "next_action": "Move its workspace", "automatic_retry": false,
                "recorded_at": "2027-01-02T10:00:00Z",
            })),
        })
    }
}

/// Reads the placement of a task with this run. Like Absinthe, Sacrum refuses
/// a query that names `lacking` fields, and never sends one it was not asked
/// for. The task still depends on `dependencies`.
async fn read(run: &Run, dependencies: &[usize], lacking: &[&'static str]) -> TaskPlacement {
    let hosts: Vec<Value> = [MAC, OMARCHY]
        .map(|at| {
            json!({
                "id": daemon(at), "display_name": NAMES[at], "status": "active",
                "location_id": location(at), "connection_status": "online",
                "last_seen_at": null, "os": "linux", "health": "healthy", "capabilities": {},
            })
        })
        .to_vec();
    let blockers: Vec<Value> = dependencies
        .iter()
        .map(|at| json!({ "id": task(*at), "key": format!("VTB-{at}"), "title": format!("Task {at}") }))
        .collect();
    let mut row = run.row();
    for field in lacking {
        row.as_object_mut().unwrap().remove(*field);
    }
    let data = json!({
        "daemons": hosts,
        "task0": {
            "id": task(0), "key": null, "title": "Gateway", "pinned_location_id": null,
            "placement_requirements": [], "workspace": null, "blockers": blockers,
            "run_controls": { "active_run": row }, "current_step": null,
            "project": {
                "require_locations": false, "require_capabilities": false, "availability": [],
            },
        },
        "decisions0": [],
    });

    let lacking = lacking.to_vec();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(move |request: &Request| {
            let body: Value = request.body_json().unwrap();
            let query = body["query"].as_str().unwrap();
            let refused: Vec<Value> = lacking
                .iter()
                .filter(|field| query.contains(**field))
                .map(|field| json!({ "message": format!("Cannot query field \"{field}\" on type \"X\".") }))
                .collect();
            ResponseTemplate::new(200).set_body_json(if refused.is_empty() {
                json!({ "data": data })
            } else {
                json!({ "errors": refused })
            })
        })
        .mount(&server)
        .await;

    let config = SacrumConfig::new(server.uri(), "token".into(), "irrelevant".into());
    let mut placements = GraphqlClient::new(config)
        .task_placements(&[task(0).into()])
        .await
        .unwrap();
    placements.remove(0)
}

/// Every run is explained as far as its Sacrum can, whatever that Sacrum
/// lacks, and a location or a blocker is never dropped for want of a name.
#[hegel::test(test_cases = 200)]
fn a_run_is_explained_as_far_as_sacrum_can(tc: TestCase) {
    let somewhere = || tc.draw(gs::optional(gs::integers::<usize>().max_value(GONE)));
    let some_tasks = || {
        let drawn: Vec<usize> =
            tc.draw(gs::vecs(gs::integers::<usize>().min_value(1).max_value(4)).max_size(4));
        drawn.into_iter().collect::<BTreeSet<_>>()
    };
    let run = Run {
        status: tc.draw(gs::sampled_from(vec![
            "queued",
            "executing",
            "waiting",
            "stopping",
        ])),
        has_step: tc.draw(gs::booleans()),
        runs_at: somewhere(),
        diagnosis: tc
            .draw(gs::booleans())
            .then(|| (somewhere(), some_tasks().into_iter().collect())),
    };
    let dependencies: Vec<usize> = some_tasks().into_iter().collect();
    let lacking: Vec<&'static str> = [
        "blocking_steps",
        "admission_diagnosis",
        "actual_daemon_id",
        "actual_location_id",
    ]
    .into_iter()
    .filter(|_| tc.draw(gs::booleans()))
    .collect();

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let placement = runtime.block_on(read(&run, &dependencies, &lacking));

    assert!(placement.has_active_run);
    let active = placement.active_run.unwrap();
    let place = |at: usize| (daemon(at), NAMES.get(at).map(ToString::to_string));
    let seen = |place: ResolvedPlacement| (place.daemon_id, place.name);

    // A machine that is gone can only be named by its daemon ID.
    let recorded = run.runs_at.filter(|at| {
        let only_location = lacking.contains(&"actual_daemon_id");
        let neither = only_location && lacking.contains(&"actual_location_id");
        !neither && !(only_location && *at == GONE)
    });
    assert_eq!(active.runs_at.map(seen), recorded.map(place));

    let knows_why = !lacking.contains(&"admission_diagnosis");
    match active.wait {
        RunWait::Blocked { blocker } => {
            let (expected, blockers) = run.diagnosis.unwrap();
            assert!(knows_why && run.status != "stopping");
            assert_eq!(blocker.category, AdmissionCategory::OwnerConflict);
            assert_eq!(blocker.expected.map(seen), expected.map(place));
            let named: Vec<_> = blocker.tasks.into_iter().map(|t| (t.id, t.title)).collect();
            let all: Vec<_> = blockers
                .into_iter()
                .map(|at| {
                    let known = dependencies.contains(&at);
                    (task(at).into(), known.then(|| format!("Task {at}")))
                })
                .collect();
            assert_eq!(named, all);
        }
        wait => {
            let stopping = active.status == TaskRunStatus::Stopping;
            assert!(stopping || !knows_why || run.diagnosis.is_none());
            let expected = match (stopping || run.has_step, knows_why) {
                (true, _) => RunWait::None,
                (false, true) => RunWait::Queued,
                (false, false) => RunWait::Unexplained,
            };
            assert_eq!(wait, expected);
        }
    }
}
