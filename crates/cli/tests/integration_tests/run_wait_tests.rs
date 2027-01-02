//! `vtb place` and `vtb show` on the Tradebananas incident: an epic runs on the
//! Mac, its first ticket has a workspace at Omarchy, and two more wait for it.

use clap::Parser;
use serde_json::{Map, Value, json};
use vertebrae_cli::CliArgs;
use vertebrae_cli::commands::CommandResult;
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const PROJECT: &str = "dddddddd-0000-4000-8000-000000000001";
const EPIC: &str = "cccccccc-0000-4000-8000-000000000000";
const TICKETS: [&str; 3] = [
    "cccccccc-0000-4000-8000-000000000001",
    "cccccccc-0000-4000-8000-000000000002",
    "cccccccc-0000-4000-8000-000000000003",
];
const TITLES: [&str; 3] = ["Market processor", "Trade gateway", "Dashboard"];
const MAC: &str = "bbbbbbbb-0000-4000-8000-000000000001";
const OMARCHY: &str = "bbbbbbbb-0000-4000-8000-000000000002";

#[derive(Clone, Copy, PartialEq)]
enum Sacrum {
    /// The first ticket conflicts with the epic's machine.
    Conflicted,
    /// The operator started the first ticket where its workspace is.
    Recovered,
    /// A release that records no reasons.
    Old,
    /// A release that knows no locations.
    Ancient,
}

fn index(id: &Value) -> Option<usize> {
    TICKETS.iter().position(|ticket| *id == json!(ticket))
}

impl Sacrum {
    fn diagnosis(self, ticket: usize) -> Value {
        if ticket == 0 {
            if self == Self::Recovered {
                return Value::Null;
            }
            return json!({
                "code": "child_daemon_conflict", "category": "OWNER_CONFLICT",
                "assigned_daemon_id": OMARCHY, "assigned_location_id": null,
                "expected_daemon_id": MAC, "expected_location_id": null,
                "pinned_location_id": null, "blocker_task_ids": [],
                "next_action": "Stop this run or move its workspace", "automatic_retry": false,
                "recorded_at": "2027-01-02T10:00:00Z",
            });
        }
        json!({
            "code": "blocked", "category": "DEPENDENCY",
            "assigned_daemon_id": null, "assigned_location_id": null,
            "expected_daemon_id": null, "expected_location_id": null, "pinned_location_id": null,
            "blocker_task_ids": [TICKETS[ticket - 1]],
            "next_action": "Complete the blocking tasks", "automatic_retry": true,
            "recorded_at": "2027-01-02T10:00:00Z",
        })
    }

    fn run(self, id: &Value) -> Value {
        let ticket = index(id);
        let starts_at = match ticket {
            None => Some(MAC),
            Some(0) if self == Self::Recovered => Some(OMARCHY),
            Some(_) => None,
        };
        let mut run = json!({
            "id": "aaaaaaaa-0000-4000-8000-000000000009", "task_id": id, "project_id": PROJECT,
            "status": match (ticket, starts_at) {
                (None, _) => "waiting",
                (_, Some(_)) => "executing",
                _ => "queued",
            },
            "latest_step_execution_id":
                starts_at.map(|_| "aaaaaaaa-0000-4000-8000-000000000008"),
            "actual_daemon_id": starts_at, "actual_location_id": null,
        });
        if self != Self::Old {
            run["admission_diagnosis"] = ticket.map_or(Value::Null, |at| self.diagnosis(at));
        }
        run
    }

    fn placed_task(self, id: &Value) -> Value {
        let ticket = index(id);
        let (key, title) = ticket.map_or(("TB-1".into(), "Trading"), |at| {
            (format!("TB-{}", at + 2), TITLES[at])
        });
        let owner = match ticket {
            None => Some(MAC),
            Some(0) => Some(OMARCHY),
            Some(_) => None,
        };
        let blockers: Vec<Value> = ticket
            .filter(|at| *at > 0)
            .map(|at| {
                json!({
                    "id": TICKETS[at - 1], "key": format!("TB-{}", at + 1), "title": TITLES[at - 1],
                })
            })
            .into_iter()
            .collect();
        json!({
            "id": id, "key": key, "title": title, "pinned_location_id": null,
            "placement_requirements": [], "blockers": blockers,
            "workspace": owner.map(|at| json!({ "daemon_id": at, "worktree_path": null })),
            "run_controls": { "active_run": self.run(id) }, "current_step": null,
            "project": {
                "require_locations": false, "require_capabilities": false, "availability": [],
            },
        })
    }

    /// The fields that `vtb show` reads of a task.
    fn shown_task(self, id: &str) -> Value {
        let placed = self.placed_task(&json!(id));
        json!({
            "id": id, "project_id": PROJECT, "title": placed["title"], "key": placed["key"],
            "level": if id == EPIC { "epic" } else { "ticket" }, "tags": [], "sections": [],
            "code_refs": [], "archived": false,
            "run_controls": {
                "runnable": false, "stoppable": true,
                "active_run": self.run(&json!(id)),
            },
        })
    }

    fn answer(self, body: &Value) -> Value {
        let query = body["query"].as_str().unwrap();
        assert!(!query.contains("mutation"), "{query}");
        let lacking = match self {
            Self::Old => "admission_diagnosis",
            Self::Ancient => "placement_decisions",
            _ => "no such field",
        };
        if query.contains(lacking) {
            let message = format!("Cannot query field \"{lacking}\" on type \"X\".");
            return json!({ "errors": [{ "message": message }] });
        }

        if query.contains("query GetTask(") {
            let mut epic = self.shown_task(EPIC);
            epic["children"] = TICKETS.map(|id| self.shown_task(id)).to_vec().into();
            return json!({ "data": { "task": epic } });
        }
        if query.contains("query ShowTaskRelated") {
            return json!({ "data": { "task_runs": [], "workflows": [] } });
        }

        let machine = |id: &str, name: &str| {
            json!({
                "id": id, "display_name": name, "status": "active", "location_id": null,
                "connection_status": "online", "last_seen_at": null, "os": "linux",
                "health": "healthy", "capabilities": {},
            })
        };
        let hosts = json!([machine(MAC, "Mac"), machine(OMARCHY, "Omarchy")]);
        let mut data = Map::from_iter([("daemons".to_string(), hosts)]);
        for (name, id) in body["variables"].as_object().unwrap() {
            data.insert(name.replace("id", "task"), self.placed_task(id));
            data.insert(name.replace("id", "decisions"), json!([]));
        }
        json!({ "data": data })
    }

    async fn ask(self, args: &[&str]) -> CommandResult {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(move |request: &Request| {
                let answer = self.answer(&request.body_json().unwrap());
                ResponseTemplate::new(200).set_body_json(answer)
            })
            .mount(&server)
            .await;

        let client = GraphqlClient::new(SacrumConfig::new(
            server.uri(),
            "token".into(),
            PROJECT.into(),
        ));
        let args = CliArgs::try_parse_from([&["vtb"], args].concat()).unwrap();
        let mut command = args.command.unwrap();
        command.resolve_ids(&client).await.unwrap();
        if args.json {
            command.execute_json(&client).await.unwrap()
        } else {
            command.execute(&client).await.unwrap()
        }
    }
}

const CONFLICT: &str = "\
TB-2  Market processor
  requested  automatic
  resolved   Omarchy
  run        queued
  runs at    nowhere yet
  waiting    its workspace is at Omarchy, but the run has to start at Mac
  expected   Mac
  next       Stop this run or move its workspace
  since      2027-01-02 10:00 UTC; Sacrum checks again only after an assignment changed or the task was run again
";

fn dependency(ticket: usize) -> String {
    format!(
        "\
TB-{}  {}
  requested  automatic
  resolved   not yet
  run        queued
  runs at    nowhere yet
  waiting    other tasks have to complete first
  waits for  TB-{}  {}  ({})
  next       Complete the blocking tasks
  since      2027-01-02 10:00 UTC; Sacrum checks again by itself
",
        ticket + 2,
        TITLES[ticket],
        ticket + 1,
        TITLES[ticket - 1],
        TICKETS[ticket - 1],
    )
}

#[tokio::test]
async fn one_conflict_and_two_dependency_waits_are_told_apart() {
    for args in [
        &["show", EPIC][..],
        &[&["place"], TICKETS.as_slice()].concat(),
    ] {
        let text = Sacrum::Conflicted.ask(args).await.to_string();

        for part in [CONFLICT.into(), dependency(1), dependency(2)] {
            assert_eq!(text.matches(&part).count(), 1, "{part}\nin\n{text}");
        }
        assert_eq!(text.matches("  waiting ").count(), 3, "{text}");
    }
}

#[tokio::test]
async fn scripts_can_branch_on_the_category() {
    let CommandResult::Json(json) = Sacrum::Conflicted.ask(&["show", EPIC, "--json"]).await else {
        panic!("expected JSON");
    };

    let categories: Vec<&Value> = json["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .map(|placement| &placement["active_run"]["wait"]["blocker"]["category"])
        .collect();
    assert_eq!(categories, ["owner_conflict", "dependency", "dependency"]);
}

#[tokio::test]
async fn a_recovered_ticket_shows_where_it_runs_and_no_longer_waits() {
    let text = Sacrum::Recovered
        .ask(&["place", TICKETS[0]])
        .await
        .to_string();
    assert!(
        text.contains("  run        executing\n  runs at    Omarchy\n"),
        "{text}"
    );
    assert!(!text.contains("waiting"), "{text}");

    let text = Sacrum::Recovered.ask(&["show", EPIC]).await.to_string();
    assert!(!text.contains("its workspace is at"), "{text}");
    assert!(text.contains(&dependency(1)), "{text}");
}

#[tokio::test]
async fn an_older_sacrum_is_not_taken_for_one_without_obstacles() {
    let text = Sacrum::Old.ask(&["show", EPIC]).await.to_string();
    let unknown = "not started; this Sacrum does not record why";
    assert_eq!(text.matches(unknown).count(), 3, "{text}");

    let text = Sacrum::Ancient.ask(&["show", EPIC]).await.to_string();
    assert!(text.contains("Market processor"), "{text}");
    assert!(!text.contains("Waiting to start"), "{text}");
}
