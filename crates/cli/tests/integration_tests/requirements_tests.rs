//! `vtb requirements` against a Sacrum that keeps what is saved.

use std::sync::{Arc, Mutex};

use clap::Parser;
use serde_json::{Value, json};
use vertebrae_cli::CliArgs;
use vertebrae_cli::commands::CommandResult;
use vertebrae_core::ServiceError;
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const PROJECT: &str = "cccccccc-0000-4000-8000-000000000001";
const REPOSITORY: &str = "dddddddd-0000-4000-8000-000000000001";
const STUDIO: &str = "aaaaaaaa-0000-4000-8000-000000000001";

#[derive(Default)]
struct Sacrum {
    locations: bool,
    capabilities: bool,
    policy: Value,
    offline: bool,
    refused: Option<&'static str>,
    mutations: Vec<String>,
}

impl Sacrum {
    fn project(&self) -> Value {
        json!({
            "id": PROJECT, "name": "Alpha", "slug": "alpha",
            "require_locations": self.locations, "require_capabilities": self.capabilities,
            "availability": [{
                "location_id": STUDIO, "discovery": "PRESENT", "policy": "ALLOWED",
                "readiness": "READY", "available": true, "discovered_at": null,
            }],
            "repositories": [{
                "id": REPOSITORY, "project_id": PROJECT, "name": "trade_gateway",
                "origin": "example.com/team/trade_gateway",
                "locations": [{
                    "location_id": STUDIO, "discovery": "ABSENT", "readiness": "UNKNOWN",
                    "revision": null, "reported_at": null, "expires_at": null,
                }],
            }],
            "placement_policy": self.policy,
        })
    }

    fn answer(&mut self, body: &Value) -> Value {
        let query = body["query"].as_str().unwrap();
        let variables = &body["variables"];
        if let Some((_, text)) = query.split_once("mutation ") {
            let operation = text.split('(').next().unwrap().to_owned();
            self.mutations.push(operation.clone());
            if self.refused == Some(operation.as_str()) {
                return json!({ "errors": [{ "message": "forbidden" }] });
            }
            return json!({ "data": self.change(&operation, variables) });
        }

        let mut listed = self.project();
        listed["locations"] = json!([]);
        let connection = if self.offline { "offline" } else { "online" };
        json!({ "data": {
            "daemons": [{
                "id": "bbbbbbbb-0000-4000-8000-000000000001", "display_name": "Studio",
                "status": "active", "location_id": STUDIO, "connection_status": connection,
                "last_seen_at": null, "os": "macos", "health": "healthy",
                "capabilities": { "providers": {}, "harnesses": {} },
                "capability_evidence": null,
            }],
            "projects": [listed],
            "project": self.project(),
            "availability": self.project(),
            "requirements": self.project(),
        } })
    }

    fn change(&mut self, operation: &str, variables: &Value) -> Value {
        match operation {
            "SetProjectPlacementPolicy" => {
                self.policy = variables["policy"].clone();
                json!({ "set_project_placement_policy": { "placement_policy": self.policy } })
            }
            "SetProjectEnforcement" => {
                self.locations = variables["locations"] == true;
                self.capabilities = variables["capabilities"] == true;
                json!({ "update_project": {
                    "require_locations": self.locations,
                    "require_capabilities": self.capabilities,
                } })
            }
            "CreateProjectRepository" => json!({ "create_project_repository": {
                "id": REPOSITORY, "project_id": PROJECT, "name": variables["name"],
                "origin": variables["origin"], "locations": [],
            } }),
            other => panic!("no mutation {other}"),
        }
    }
}

struct World {
    client: GraphqlClient,
    sacrum: Arc<Mutex<Sacrum>>,
    _server: MockServer,
}

impl World {
    async fn new(sacrum: Sacrum) -> Self {
        let sacrum = Arc::new(Mutex::new(sacrum));
        let server = MockServer::start().await;
        let answering = Arc::clone(&sacrum);
        Mock::given(method("POST"))
            .respond_with(move |request: &Request| {
                let body: Value = request.body_json().unwrap();
                let answer = answering.lock().unwrap().answer(&body);
                ResponseTemplate::new(200).set_body_json(answer)
            })
            .mount(&server)
            .await;
        let config = SacrumConfig::new(server.uri(), "token".into(), PROJECT.into());
        Self {
            client: GraphqlClient::new(config),
            sacrum,
            _server: server,
        }
    }

    async fn run(&self, args: &[&str]) -> Result<CommandResult, ServiceError> {
        let args = CliArgs::try_parse_from([&["vtb", "requirements"], args].concat()).unwrap();
        let mut command = args.command.unwrap();
        command.resolve_ids(&self.client).await.unwrap();
        if args.json {
            command.execute_json(&self.client).await
        } else {
            command.execute(&self.client).await
        }
    }

    async fn refusal(&self, args: &[&str]) -> String {
        match self.run(args).await {
            Ok(done) => panic!("expected a refusal, got {done}"),
            Err(error) => error.to_string(),
        }
    }

    async fn says(&self, args: &[&str]) -> String {
        self.run(args).await.unwrap().to_string()
    }

    fn mutations(&self) -> Vec<String> {
        std::mem::take(&mut self.sacrum.lock().unwrap().mutations)
    }
}

const CHANGE: [&str; 10] = [
    "set",
    "alpha",
    "--enforce-capabilities",
    "on",
    "--repository",
    "trade_gateway",
    "--require",
    "tool:rust >=1.85 <2 or service:docker",
    "--resource",
    "memory_mib:8192",
];

#[tokio::test]
async fn a_change_is_shown_first_and_saved_only_on_request() {
    let world = World::new(Sacrum::default()).await;

    let shown = world.says(&CHANGE).await;
    for line in [
        "- enforced   nothing: any connected machine will do, even where the project is disabled",
        "+ enforced   capabilities: an enabled location with a usable checkout that meets the \
         requirements",
        "+ requires   repository:trade_gateway",
        "+ requires   tool:rust >=1.85 <2 or service:docker",
        "+ requires   memory_mib:8192",
        "Studio: not eligible: does not meet repository:trade_gateway (absent); has no current \
         report of tool:rust >=1.85 <2 (not reported) or service:docker (not reported)",
        "warning: no machine is eligible, so new work waits until one is",
        "warning: Studio reported only part of this; what is not reported counts as missing",
        "warning: only Sacrum can compare memory_mib, when it places a ticket",
        "Nothing is saved yet. Add --save to save this.",
    ] {
        assert!(shown.contains(line), "{line}\n---\n{shown}");
    }
    assert!(world.mutations().is_empty());

    let saved = world.says(&[&CHANGE[..], &["--save"]].concat()).await;
    assert!(saved.contains("Saved. Running work stays where it is"));
    assert_eq!(
        world.mutations(),
        ["SetProjectPlacementPolicy", "SetProjectEnforcement"]
    );

    let shown = world.says(&["show", "alpha"]).await;
    assert!(shown.contains("requires     tool:rust >=1.85 <2 or service:docker"));
    assert!(shown.contains("reserves     memory_mib:8192"));

    let again = world.says(&[&CHANGE[..], &["--save"]].concat()).await;
    assert!(again.contains("Nothing to save."));
    assert!(world.mutations().is_empty());
}

#[tokio::test]
async fn options_replace_their_own_kind_and_keep_the_rest() {
    let world = World::new(Sacrum::default()).await;
    world.says(&[&CHANGE[..], &["--save"]].concat()).await;

    let cleared = world
        .run(&["set", "alpha", "--no-repositories", "--save", "--json"])
        .await
        .unwrap();

    let CommandResult::Json(json) = cleared else {
        panic!("expected JSON");
    };
    assert_eq!(json["saved"], true);
    assert_eq!(
        json["preview"]["removed"],
        json!(["repository:trade_gateway"])
    );
    let sacrum = world.sacrum.lock().unwrap();
    assert_eq!(sacrum.policy["repository_ids"], json!([]));
    assert_eq!(
        sacrum.policy["requirements"][0]["any_of"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(sacrum.capabilities);
}

#[tokio::test]
async fn a_half_saved_change_says_so_and_fails() {
    let world = World::new(Sacrum {
        refused: Some("SetProjectEnforcement"),
        ..Sacrum::default()
    })
    .await;

    let result = world
        .run(&[&CHANGE[..], &["--save"]].concat())
        .await
        .unwrap();

    let CommandResult::Incomplete(result) = result else {
        panic!("expected an incomplete result");
    };
    let text = result.to_string();
    assert!(text.contains("Saved the requirements, but not what is enforced: forbidden"));
}

#[tokio::test]
async fn a_refused_change_leaves_everything_as_it_was() {
    let world = World::new(Sacrum {
        refused: Some("SetProjectPlacementPolicy"),
        ..Sacrum::default()
    })
    .await;

    let refused = world.refusal(&[&CHANGE[..], &["--save"]].concat()).await;

    assert!(refused.contains("forbidden"));
    assert_eq!(world.mutations(), ["SetProjectPlacementPolicy"]);
    assert!(!world.sacrum.lock().unwrap().capabilities);
}

#[tokio::test]
async fn an_offline_daemon_leaves_no_eligible_machine() {
    let world = World::new(Sacrum {
        offline: true,
        ..Sacrum::default()
    })
    .await;

    let shown = world.says(&["show", "alpha"]).await;

    assert!(shown.contains("Studio: not eligible: offline"), "{shown}");
    assert!(shown.contains("warning: no machine is eligible"));
}

#[tokio::test]
async fn unusable_options_send_nothing() {
    for args in [
        &["set"][..],
        &["set", "alpha", "--require", "rust"],
        &["set", "alpha", "--resource", "cpu_cores:0"],
        &["set", "alpha", "--require", "os:linux", "--no-requirements"],
        &["set", "--ticket", "VTB-1", "--enforce-locations", "on"],
        &["show", "alpha", "--ticket", "VTB-1"],
    ] {
        let given = [&["vtb", "requirements"], args].concat();
        assert!(CliArgs::try_parse_from(given).is_err(), "{args:?}");
    }

    let world = World::new(Sacrum::default()).await;
    for (args, expected) in [
        (&["set", "alpha", "--save"][..], "nothing to set"),
        (
            &["set", "alpha", "--repository", "market", "--save"],
            "choose one of: trade_gateway",
        ),
        (
            &["repository", "declare", "alpha", "local", "/srv/code"],
            "the remote must be",
        ),
    ] {
        let refused = world.refusal(args).await;
        assert!(refused.contains(expected), "{refused}");
    }
    assert!(world.mutations().is_empty());
}

#[tokio::test]
async fn a_repository_is_declared_without_its_credentials() {
    let world = World::new(Sacrum::default()).await;

    let declared = world
        .run(&[
            "repository",
            "declare",
            "alpha",
            "market",
            "https://user:secret@example.com/Team/market.git",
            "--json",
        ])
        .await
        .unwrap();

    let CommandResult::Json(json) = declared else {
        panic!("expected JSON");
    };
    let origin = json["repository"]["origin"].as_str().unwrap();
    assert!(origin.starts_with("example.com/") && !origin.contains("secret"));
}
