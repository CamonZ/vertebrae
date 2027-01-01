use clap::Parser;
use serde_json::{Value, json};
use vertebrae_cli::CliArgs;
use vertebrae_cli::commands::CommandResult;
use vertebrae_core::ServiceError;
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};
use wiremock::matchers::body_string_contains;
use wiremock::{Mock, MockServer, ResponseTemplate};

const STUDIO: &str = "aaaaaaaa-0000-4000-8000-000000000001";
const STUDIO_DAEMON: &str = "bbbbbbbb-0000-4000-8000-000000000001";
const ATTIC: &str = "aaaaaaaa-0000-4000-8000-000000000002";
const ALPHA: &str = "cccccccc-0000-4000-8000-000000000001";
const BETA: &str = "dddddddd-0000-4000-8000-000000000002";
const GAMMA: &str = "eeeeeeee-0000-4000-8000-000000000003";

fn daemon(id: &str, location: &str, name: &str, connection: &str) -> Value {
    json!({
        "id": id, "display_name": name, "status": "active", "location_id": location,
        "connection_status": connection, "last_seen_at": "2026-12-31T10:00:00Z",
    })
}

fn at(location: &str, ready: Option<bool>) -> Value {
    json!({
        "location_id": location, "enabled": true, "ready": ready, "revision": null,
        "reported_at": ready.map(|_| "2026-12-31T10:00:00Z"),
    })
}

async fn sacrum(change: Value) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(body_string_contains("ListProjectLocations"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": {
            "daemons": [
                daemon(STUDIO_DAEMON, STUDIO, "Studio", "online"),
                daemon("bbbbbbbb-0000-4000-8000-000000000002", ATTIC, "Attic", "offline"),
            ],
            "projects": [
                { "id": ALPHA, "name": "Alpha", "slug": "alpha",
                  "locations": [at(STUDIO, Some(true)), at(ATTIC, Some(true))] },
                { "id": BETA, "name": "Shared", "slug": "beta",
                  "locations": [at(STUDIO, Some(false)), at(ATTIC, None)] },
                { "id": GAMMA, "name": "Shared", "slug": "gamma",
                  "locations": [at(STUDIO, None)] },
            ],
        }})))
        .mount(&server)
        .await;
    Mock::given(body_string_contains("SetProjectLocation"))
        .respond_with(ResponseTemplate::new(200).set_body_json(change))
        .mount(&server)
        .await;
    server
}

async fn accepting() -> MockServer {
    sacrum(json!({ "data": { "setProjectLocation": { "enabled": true } } })).await
}

async fn run(server: &MockServer, args: &[&str]) -> Result<CommandResult, ServiceError> {
    let client = GraphqlClient::new(SacrumConfig::new(
        server.uri(),
        "token".into(),
        ALPHA.into(),
    ));
    let args = CliArgs::try_parse_from([&["vtb", "location"], args].concat()).unwrap();
    let mut command = args.command.unwrap();
    command.resolve_ids(&client).await.unwrap();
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
async fn list_shows_every_state_under_its_location() {
    let server = accepting().await;

    let listed = run(&server, &["list"]).await.unwrap().to_string();
    let words: Vec<Vec<&str>> = listed
        .lines()
        .map(|line| line.split_whitespace().take(2).collect())
        .collect();
    assert_eq!(
        words,
        [
            vec!["Studio", STUDIO],
            vec!["alpha", "ready"],
            vec!["beta", "failed"],
            vec!["gamma", "provisioning"],
            vec![],
            vec!["Attic", ATTIC],
            vec!["alpha", "offline"],
            vec!["beta", "requested"],
        ]
    );

    let CommandResult::Json(json) = run(&server, &["list", "--json"]).await.unwrap() else {
        panic!("expected JSON");
    };
    assert_eq!(
        json["projects"][1]["locations"],
        json!([
            { "location_id": STUDIO, "state": "failed" },
            { "location_id": ATTIC, "state": "requested" },
        ])
    );
}

#[tokio::test]
async fn a_change_names_its_pair_by_slug_name_or_id() {
    for (project, location) in [
        ("alpha", "studio"),
        ("Alpha", STUDIO),
        (ALPHA, STUDIO_DAEMON),
        ("CCCCCCCC", "bbbbbbbb-0000-4000-8000-000000000001"),
    ] {
        let server = accepting().await;
        let done = run(&server, &["disable", project, location]).await.unwrap();

        assert_eq!(
            done.to_string(),
            "Disabled Alpha at Studio. Its files there are unchanged."
        );
        assert_eq!(
            changes(&server).await,
            [json!({ "projectId": ALPHA, "locationId": STUDIO, "enabled": false })]
        );
    }

    let server = accepting().await;
    let CommandResult::Json(json) = run(&server, &["enable", "gamma", "attic", "--json"])
        .await
        .unwrap()
    else {
        panic!("expected JSON");
    };
    assert_eq!(
        json,
        json!({ "project_id": GAMMA, "location_id": ATTIC, "enabled": true })
    );
}

#[tokio::test]
async fn an_unclear_or_unknown_name_changes_nothing() {
    for (project, location, reason) in [
        ("shared", "studio", "names more than one project"),
        ("alpha", "aaaaaaaa", "names more than one location"),
        ("delta", "studio", "no project 'delta'"),
        ("alpha", "cellar", "no location 'cellar'"),
    ] {
        let server = accepting().await;
        let Err(error) = run(&server, &["enable", project, location]).await else {
            panic!("{project} at {location} should be refused");
        };

        assert!(error.to_string().contains(reason), "{error}");
        assert!(changes(&server).await.is_empty());
    }
}

#[tokio::test]
async fn a_refused_change_fails_the_command() {
    let refusal = "Project or location unavailable";
    let server = sacrum(json!({ "errors": [{ "message": refusal }] })).await;

    let Err(error) = run(&server, &["enable", "alpha", "studio"]).await else {
        panic!("the refusal should be reported");
    };
    assert!(error.to_string().contains(refusal), "{error}");
}

#[tokio::test]
async fn an_origin_is_authorized_without_its_credentials() {
    for (args, sent, said) in [
        (
            vec!["origin", "alpha", "https://me:SECRET@Git.Test/team/app.git"],
            json!("git.test/team/app"),
            "Checkouts of git.test/team/app are now recognized as Alpha.",
        ),
        (
            vec!["origin", "alpha", "--clear"],
            Value::Null,
            "Checkouts of Alpha are no longer recognized.",
        ),
    ] {
        let server = accepting().await;
        Mock::given(body_string_contains("SetProjectOrigin"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": {
                "updateProject": { "id": ALPHA, "slug": "alpha", "origin": sent }
            }})))
            .mount(&server)
            .await;

        let done = run(&server, &args).await.unwrap();
        assert_eq!(done.to_string(), said);
        assert_eq!(
            changes(&server).await,
            [json!({ "id": ALPHA, "origin": sent })]
        );
    }
}

#[tokio::test]
async fn an_unusable_origin_is_neither_sent_nor_repeated() {
    let server = accepting().await;
    for remote in [
        "/srv/app",
        "https://git.test/app?token=SECRET",
        "file:///SECRET",
    ] {
        let refused = run(&server, &["origin", "alpha", remote]).await;
        let error = refused.err().expect("no origin");
        assert!(!error.to_string().contains("SECRET"), "{error}");
    }
    assert!(changes(&server).await.is_empty());
}
