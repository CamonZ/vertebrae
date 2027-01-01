use clap::Parser;
use serde_json::{Map, Value, json};
use vertebrae_cli::CliArgs;
use vertebrae_cli::commands::CommandResult;
use vertebrae_core::ServiceError;
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};
use wiremock::matchers::body_string_contains;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const STUDIO: &str = "aaaaaaaa-0000-4000-8000-000000000001";
const STUDIO_DAEMON: &str = "bbbbbbbb-0000-4000-8000-000000000001";
const ATTIC: &str = "aaaaaaaa-0000-4000-8000-000000000002";
const ATTIC_DAEMON: &str = "bbbbbbbb-0000-4000-8000-000000000002";

/// Has no workspace yet.
const NEW: &str = "cccccccc-0000-4000-8000-000000000001";
/// Has a worktree at the attic.
const PLACED: &str = "dddddddd-0000-4000-8000-000000000002";
/// Sacrum answers no change to this one.
const SILENT: &str = "eeeeeeee-0000-4000-8000-000000000003";

fn daemon(id: &str, location: &str, name: &str, os: &str, xcode: bool) -> Value {
    json!({
        "id": id, "display_name": name, "status": "active", "location_id": location,
        "connection_status": "online", "last_seen_at": "2026-12-31T10:00:00Z", "os": os,
        "health": "healthy", "capabilities": { "tools": { "git": true, "xcode": xcode } },
    })
}

fn hosts() -> Value {
    let mut attic = daemon(ATTIC_DAEMON, ATTIC, "Attic", "linux", false);
    attic["capabilities"]["tools"] = json!({ "git": true });
    json!([
        daemon(STUDIO_DAEMON, STUDIO, "Studio", "macos", true),
        attic
    ])
}

fn task(id: &Value) -> Value {
    let checkout = |location: &str| {
        json!({
            "location_id": location, "discovery": "PRESENT", "policy": "ALLOWED",
            "readiness": "READY", "available": true, "discovered_at": "2026-12-31T10:00:00Z",
        })
    };
    let placed = *id == json!(PLACED);
    json!({
        "id": id, "key": if placed { "VTB-2" } else { "VTB-1" }, "title": "Build the app",
        "pinned_location_id": null, "placement_requirements": ["tool:xcode"],
        "workspace": placed.then(|| json!({
            "daemon_id": ATTIC_DAEMON, "worktree_path": "/work/two",
        })),
        "run_controls": null, "current_step": null,
        "project": {
            "require_locations": true, "require_capabilities": true,
            "availability": [checkout(STUDIO), checkout(ATTIC)],
        },
    })
}

/// Only the studio has Xcode, and a task with a worktree stays where it is.
fn decisions(id: &Value) -> Value {
    let attic = json!({
        "daemon_id": ATTIC_DAEMON, "location_id": ATTIC,
        "reason": "missing_capability", "unmet": ["tool:xcode"],
    });
    if *id == json!(PLACED) {
        return json!([attic]);
    }
    json!([
        { "daemon_id": STUDIO_DAEMON, "location_id": STUDIO, "reason": null, "unmet": [] },
        attic,
    ])
}

async fn sacrum() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(body_string_contains("query ListProjectLocations"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "data": { "daemons": hosts(), "projects": [] } })),
        )
        .mount(&server)
        .await;
    Mock::given(body_string_contains("query TaskPlacements"))
        .respond_with(|request: &Request| {
            let body: Value = request.body_json().unwrap();
            let mut data = Map::from_iter([("daemons".to_string(), hosts())]);
            for (name, id) in body["variables"].as_object().unwrap() {
                data.insert(name.replace("id", "task"), task(id));
                data.insert(name.replace("id", "decisions"), decisions(id));
            }
            ResponseTemplate::new(200).set_body_json(json!({ "data": data }))
        })
        .mount(&server)
        .await;
    Mock::given(body_string_contains("mutation PlaceTask"))
        .respond_with(|request: &Request| {
            let variables = request.body_json::<Value>().unwrap()["variables"].clone();
            if variables["id"] == SILENT {
                return ResponseTemplate::new(502);
            }
            let stays_put = variables["id"] == PLACED && variables["clear_workspace"] != true;
            ResponseTemplate::new(200).set_body_json(if stays_put {
                json!({ "errors": [{ "message": "worktree_decision_required" }] })
            } else {
                json!({ "data": { "update_task": { "id": variables["id"] } } })
            })
        })
        .mount(&server)
        .await;
    server
}

async fn run(server: &MockServer, args: &[&str]) -> Result<CommandResult, ServiceError> {
    let client = GraphqlClient::new(SacrumConfig::new(server.uri(), "token".into(), NEW.into()));
    let args = CliArgs::try_parse_from([&["vtb", "place"], args].concat()).unwrap();
    let mut command = args.command.unwrap();
    command.resolve_ids(&client).await?;
    if args.json {
        command.execute_json(&client).await
    } else {
        command.execute(&client).await
    }
}

async fn changes(server: &MockServer) -> Vec<Value> {
    let requests = server.received_requests().await.unwrap();
    requests
        .iter()
        .map(|request| request.body_json::<Value>().unwrap())
        .filter(|body| body["query"].as_str().unwrap().contains("mutation"))
        .map(|body| body["variables"].clone())
        .collect()
}

#[tokio::test]
async fn without_options_it_shows_requested_resolved_and_eligible_locations() {
    let server = sacrum().await;

    let shown = run(&server, &[NEW, PLACED, NEW]).await.unwrap();

    assert_eq!(
        shown.to_string(),
        "\
VTB-1  Build the app
  requested  automatic
  resolved   not yet
  requires   tool:xcode
  eligible   Studio
  blocked    Attic: does not have tool:xcode

VTB-2  Build the app
  requested  automatic
  resolved   Attic
  worktree   /work/two
  requires   tool:xcode
  eligible   nowhere
  blocked    Attic: does not have tool:xcode"
    );
    assert!(changes(&server).await.is_empty());
}

#[tokio::test]
async fn options_send_only_what_they_name() {
    for (options, expected) in [
        (
            vec!["--at", "studio"],
            json!({ "pinned_location_id": STUDIO }),
        ),
        (
            vec!["--at", ATTIC_DAEMON],
            json!({ "pinned_location_id": ATTIC }),
        ),
        (vec!["--auto"], json!({ "pinned_location_id": null })),
        (
            vec!["--require", "Tool:Xcode", "--require", "os:macos"],
            json!({ "placement_requirements": ["tool:xcode", "os:macos"] }),
        ),
        (
            vec!["--no-requirements"],
            json!({ "placement_requirements": [] }),
        ),
        (
            vec!["--auto", "--release-worktree"],
            json!({ "pinned_location_id": null, "clear_workspace": true }),
        ),
    ] {
        let server = sacrum().await;
        let done = run(&server, &[&[NEW], options.as_slice()].concat())
            .await
            .unwrap();
        assert!(matches!(done, CommandResult::Message(_)), "{options:?}");

        let mut expected = expected;
        expected["id"] = json!(NEW);
        assert_eq!(changes(&server).await, [expected], "{options:?}");
    }
}

#[tokio::test]
async fn a_partial_failure_reports_every_task_and_is_not_a_success() {
    let server = sacrum().await;
    let args = [NEW, PLACED, SILENT, "--at", "studio"];

    let CommandResult::Incomplete(shown) = run(&server, &args).await.unwrap() else {
        panic!("two of the three changes did not go through");
    };
    let shown = shown.to_string();
    assert!(shown.contains("change     saved\n"), "{shown}");
    assert!(shown.contains("add --release-worktree"), "{shown}");
    assert!(shown.contains("may or may not be saved"), "{shown}");
    assert!(shown.ends_with("Saved 1 of 3."), "{shown}");

    let CommandResult::Incomplete(json) = run(&server, &[&args[..], &["--json"]].concat())
        .await
        .unwrap()
    else {
        panic!("two of the three changes did not go through");
    };
    let CommandResult::Json(json) = *json else {
        panic!("expected JSON");
    };
    assert_eq!(
        json["results"],
        json!([
            { "task_id": NEW, "outcome": { "kind": "saved" } },
            { "task_id": PLACED, "outcome": {
                "kind": "refused", "reason": { "kind": "workspace_elsewhere" },
            } },
            { "task_id": SILENT, "outcome": { "kind": "unconfirmed" } },
        ])
    );
}

#[tokio::test]
async fn a_pin_releases_only_the_worktrees_that_have_to_stay_behind() {
    let server = sacrum().await;
    let args = [NEW, PLACED, "--at", "studio", "--release-worktree"];

    let done = run(&server, &args).await.unwrap();

    assert!(matches!(done, CommandResult::Message(_)), "{done}");
    let released: Vec<Value> = changes(&server)
        .await
        .into_iter()
        .filter(|variables| variables["clear_workspace"] == true)
        .map(|variables| variables["id"].clone())
        .collect();
    assert_eq!(released, [json!(PLACED)]);
}

#[tokio::test]
async fn an_unknown_location_changes_nothing() {
    let server = sacrum().await;
    let Err(error) = run(&server, &[NEW, "--at", "cellar"]).await else {
        panic!("there is no such location");
    };
    assert!(
        error.to_string().contains("no location 'cellar'"),
        "{error}"
    );
    assert!(changes(&server).await.is_empty());
}

#[test]
fn contradicting_options_are_refused() {
    for options in [
        vec!["--at", "studio", "--auto"],
        vec!["--require", "tool:git", "--no-requirements"],
    ] {
        let args = [&["vtb", "place", NEW], options.as_slice()].concat();
        assert!(CliArgs::try_parse_from(args).is_err(), "{options:?}");
    }
    assert!(CliArgs::try_parse_from(["vtb", "place"]).is_err());
}
