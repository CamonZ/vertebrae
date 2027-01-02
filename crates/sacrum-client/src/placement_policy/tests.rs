//! The fixtures `placement_policies`, `capability_evidence` and
//! `repository_inventories` are Sacrum's own, copied from
//! `test/support/fixtures` of its commit 5108f1f, where they run against the
//! server. `sacrum_without_placement_policies` holds what the schema of the
//! release before that (ffe48e4^1) answered to each of the queries sent here.

use hegel::{TestCase, generators as gs};
use wiremock::matchers::{body_string_contains, method};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;
use crate::SacrumConfig;
use crate::daemon_service::DaemonRefusal;

const POLICIES: &str = include_str!("../../fixtures/placement_policies.json");
const EVIDENCE: &str = include_str!("../../fixtures/capability_evidence.json");
const INVENTORIES: &str = include_str!("../../fixtures/repository_inventories.json");
const OLD_SACRUM: &str = include_str!("../../fixtures/sacrum_without_placement_policies.json");

const AT: &str = "2027-01-02T10:00:00Z";
const LATER: &str = "2027-01-02T10:05:00Z";

fn id(value: u128) -> Uuid {
    Uuid::from_u128(value)
}

fn project() -> ProjectId {
    id(1).into()
}

fn task() -> TaskId {
    id(2).into()
}

fn repository() -> ProjectRepositoryId {
    id(3).into()
}

fn client(server: &MockServer) -> GraphqlClient {
    GraphqlClient::new(SacrumConfig::new(
        server.uri(),
        "token".into(),
        "irrelevant".into(),
    ))
}

async fn answering(answer: Value) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(answer))
        .mount(&server)
        .await;
    server
}

fn errors(messages: &[&str]) -> Value {
    let errors: Vec<Value> = messages
        .iter()
        .map(|message| json!({ "message": message }))
        .collect();
    json!({ "errors": errors })
}

async fn sent_variables(server: &MockServer) -> Value {
    let requests = server.received_requests().await.unwrap();
    let [request] = requests.as_slice() else {
        panic!("expected one request, got {}", requests.len());
    };
    request.body_json::<Value>().unwrap()["variables"].clone()
}

fn fixtures(text: &str) -> Vec<Value> {
    serde_json::from_str(text).unwrap()
}

/// The fixtures spell GraphQL names in camel case, and this client asks for
/// them in snake case.
fn snake_keys(value: &Value) -> Value {
    match value {
        Value::Array(items) => items.iter().map(snake_keys).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| {
                let mut snake = String::new();
                for letter in key.chars() {
                    if letter.is_ascii_uppercase() {
                        snake.push('_');
                    }
                    snake.push(letter.to_ascii_lowercase());
                }
                (snake, snake_keys(value))
            })
            .collect(),
        other => other.clone(),
    }
}

/// How clients of the local server read what Sacrum spells in upper case.
fn lower_case(value: &Value, enums: &[&str]) -> Value {
    match value {
        Value::Array(items) => items.iter().map(|item| lower_case(item, enums)).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| {
                let value = match value {
                    Value::String(text) if enums.contains(&key.as_str()) => {
                        json!(text.to_lowercase())
                    }
                    other => lower_case(other, enums),
                };
                (key.clone(), value)
            })
            .collect(),
        other => other.clone(),
    }
}

/// Fills in what Sacrum's input defaults to.
fn complete_policy(input: &Value) -> Value {
    let mut policy = json!({ "repository_ids": [], "requirements": [], "resources": [] });
    for (field, value) in snake_keys(input).as_object().unwrap() {
        policy[field] = value.clone();
    }
    policy
}

#[tokio::test]
async fn policies_are_sent_and_stored_as_sacrum_specifies() {
    let mut replayed = 0;
    for fixture in fixtures(POLICIES) {
        let input = complete_policy(&fixture["input"]);
        // Another format cannot even be expressed here.
        if input["version"] != json!(1) {
            continue;
        }
        replayed += 1;

        let policy: PlacementPolicy = serde_json::from_value(input.clone()).unwrap();
        let stored = snake_keys(&fixture["stored"]);
        let refusal = format!("{}: refused", fixture["error"].as_str().unwrap_or("policy"));
        let answer = if stored.is_null() {
            errors(&[&refusal])
        } else {
            json!({ "data": { "set_project_placement_policy": { "placement_policy": stored } } })
        };
        let server = answering(answer).await;

        let saved = client(&server)
            .set_project_placement_policy(project(), Some(&policy))
            .await;

        let variables = sent_variables(&server).await;
        assert_eq!(variables, json!({ "id": project(), "policy": input }));
        match saved {
            Ok(saved) => {
                let mut expected = lower_case(&stored, &["kind"]);
                expected.as_object_mut().unwrap().remove("version");
                assert_eq!(serde_json::to_value(saved).unwrap(), expected);
            }
            Err(DaemonServiceError::Refused(DaemonRefusal::Other(message))) => {
                assert!(stored.is_null(), "{}", fixture["name"]);
                assert_eq!(message, refusal);
            }
            Err(error) => panic!("{}: {error:?}", fixture["name"]),
        }
    }
    assert!(replayed > 20);
}

#[tokio::test]
async fn evidence_keeps_unknown_unavailable_and_stale_apart() {
    for fixture in fixtures(EVIDENCE) {
        if !fixture["reason"].is_null() {
            continue;
        }

        let entries = snake_keys(&fixture["entries"]);
        let evidence = (!entries.is_null())
            .then(|| json!({ "reported_at": AT, "expires_at": LATER, "entries": entries }));
        let server = answering(json!({ "data": { "daemons": [
            { "id": id(4), "location_id": id(5), "capability_evidence": evidence },
        ] } }))
        .await;

        let read = client(&server).capability_evidence().await.unwrap();

        let expected = evidence.map(|evidence| lower_case(&evidence, &["kind", "status"]));
        assert_eq!(
            serde_json::to_value(read).unwrap(),
            json!([{ "daemon_id": id(4), "location_id": id(5), "evidence": expected }]),
            "{}",
            fixture["name"]
        );
    }
}

#[tokio::test]
async fn repositories_keep_their_ids_and_every_observed_state() {
    for fixture in fixtures(INVENTORIES) {
        let observed = fixture["repositories"].as_object().unwrap();
        let rows: Vec<Value> = observed
            .iter()
            .map(|(repository, state)| {
                let mut location = state.clone();
                location["location_id"] = json!(id(5));
                location["reported_at"] = Value::Null;
                location["expires_at"] = Value::Null;
                json!({
                    "id": repository, "project_id": project(), "name": "gateway",
                    "origin": "example.com/team/gateway", "locations": [location],
                })
            })
            .collect();
        let row = json!({
            "id": project(), "repositories": rows, "placement_policy": null,
            "require_locations": true, "require_capabilities": false,
        });
        let server = answering(json!({ "data": { "project": row } })).await;

        let read = client(&server).project_placement(project()).await.unwrap();

        assert_eq!(
            serde_json::to_value(read).unwrap(),
            json!({
                "project_id": project(),
                "enforcement": { "locations": true, "capabilities": false },
                "repositories": lower_case(&json!(rows), &["discovery", "readiness"]),
                "policy": null,
            }),
            "{}",
            fixture["name"]
        );
    }
}

/// Sends one kind of request and keeps only its error.
async fn refusal(client: &GraphqlClient, operation: &str) -> DaemonServiceError {
    let policy = PlacementPolicy::default();
    let change = |change: RepositoryChange| async move {
        client.change_project_repository(&change).await.unwrap_err()
    };

    match operation {
        "project" => client.project_placement(project()).await.unwrap_err(),
        "set_project" => client
            .set_project_placement_policy(project(), Some(&policy))
            .await
            .unwrap_err(),
        "task" => client.task_placement_policy(task()).await.unwrap_err(),
        "set_task" => client
            .set_task_placement_additions(task(), Some(&policy))
            .await
            .unwrap_err(),
        "create" => {
            change(RepositoryChange::Declare {
                project_id: project(),
                name: "gateway".into(),
                origin: "example.com/team/gateway".into(),
            })
            .await
        }
        "update" => {
            change(RepositoryChange::Update {
                id: repository(),
                name: Some("gateway".into()),
                origin: None,
            })
            .await
        }
        "delete" => change(RepositoryChange::Remove { id: repository() }).await,
        "evidence" => client.capability_evidence().await.unwrap_err(),
        other => panic!("no request for {other}"),
    }
}

#[tokio::test]
async fn declared_repositories_of_all_projects_are_listed() {
    let row = |name: &str| {
        json!({
            "id": repository(), "project_id": project(), "name": name,
            "origin": format!("example.com/team/{name}"),
        })
    };
    let server = answering(json!({ "data": { "projects": [
        { "repositories": [row("market_processor"), row("trade_gateway")] },
        { "repositories": [] },
        { "repositories": [row("app")] },
    ] } }))
    .await;

    let listed = client(&server).list_declared_repositories().await.unwrap();

    let names: Vec<&str> = listed.iter().map(|found| found.name.as_str()).collect();
    assert_eq!(names, ["market_processor", "trade_gateway", "app"]);
    assert_eq!(listed[1].origin, "example.com/team/trade_gateway");
    assert_eq!(
        (listed[1].id, listed[1].project_id),
        (repository(), project())
    );
}

#[tokio::test]
async fn an_older_sacrum_supports_no_policy_but_still_lists_checkouts() {
    let old: serde_json::Map<String, Value> = serde_json::from_str(OLD_SACRUM).unwrap();
    assert_eq!(old.len(), 8);

    for (operation, messages) in old {
        let messages: Vec<String> = serde_json::from_value(messages).unwrap();
        let messages: Vec<&str> = messages.iter().map(String::as_str).collect();
        let server = MockServer::start().await;
        Mock::given(body_string_contains("query ListProjectLocations"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": {
                "daemons": [{
                    "id": id(4), "display_name": "studio", "status": "active",
                    "location_id": id(5), "connection_status": "online", "last_seen_at": AT,
                }],
                "projects": [{
                    "id": project(), "name": "Alpha", "slug": "alpha",
                    "require_locations": true, "require_capabilities": false,
                    "locations": [],
                    "availability": [{
                        "location_id": id(5), "discovery": "PRESENT", "policy": "ALLOWED",
                        "readiness": "READY", "available": true, "discovered_at": AT,
                    }],
                }],
            } })))
            .mount(&server)
            .await;
        // Nothing is sent again in a form that the old server would accept.
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(errors(&messages)))
            .expect(1)
            .mount(&server)
            .await;
        let client = client(&server);

        let refused = refusal(&client, &operation).await;
        let known = client.list_project_locations().await.unwrap();

        assert!(
            matches!(refused, DaemonServiceError::PlacementPolicyUnsupported),
            "{operation}: {refused:?}"
        );
        assert_eq!(
            known.projects[0].checkouts[0].standing,
            crate::Standing::Available
        );
    }
}

#[tokio::test]
async fn a_policy_in_a_newer_format_is_never_taken_for_an_empty_one() {
    let newer = json!({ "version": 2, "repository_ids": [], "requirements": [], "resources": [] });
    let server = answering(json!({ "data": {
        "project": {
            "id": project(), "repositories": [], "placement_policy": newer,
            "require_locations": false, "require_capabilities": false,
        },
        "task": { "placement_additions": null, "effective_placement_policy": newer },
    } }))
    .await;
    let client = client(&server);

    for operation in ["project", "task"] {
        let refused = refusal(&client, operation).await;
        assert!(
            matches!(&refused, DaemonServiceError::PolicyVersionUnsupported(found) if found == "2"),
            "{refused:?}"
        );
    }
}

#[tokio::test]
async fn sacrums_refusals_stay_distinct() {
    let cases = [
        ("set_task", "workspace_locked", "active_run"),
        ("create", "name: has already been taken", "name"),
        ("delete", "repository is required by a ticket", "other"),
        ("set_project", "not_found", "other"),
    ];
    for (operation, message, expected) in cases {
        let mut answer = errors(&[message]);
        if expected == "name" {
            answer["errors"][0]["field"] = json!("name");
        }
        let server = answering(answer).await;

        let refused = refusal(&client(&server), operation).await;

        let actual = match &refused {
            DaemonServiceError::Refused(DaemonRefusal::ActiveRun) => "active_run",
            DaemonServiceError::Refused(DaemonRefusal::Other(_)) => "other",
            DaemonServiceError::InvalidInput {
                field: "repository name",
                ..
            } => "name",
            _ => "unexpected",
        };
        assert_eq!(actual, expected, "{refused:?}");
    }
}

#[tokio::test]
async fn a_lost_answer_does_not_claim_that_nothing_was_saved() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(502))
        .mount(&server)
        .await;

    let refused = refusal(&client(&server), "set_project").await;

    assert!(
        matches!(refused, DaemonServiceError::AmbiguousTransport(_)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn repository_changes_send_only_what_changes() {
    let row = json!({
        "id": repository(), "project_id": project(), "name": "gateway",
        "origin": "example.com/team/gateway", "locations": [],
    });
    let server = answering(json!({ "data": {
        "update_project_repository": row, "delete_project_repository": { "id": repository() },
    } }))
    .await;
    let client = client(&server);

    let moved = client
        .change_project_repository(&RepositoryChange::Update {
            id: repository(),
            name: None,
            origin: Some("git@example.com:team/gateway.git".into()),
        })
        .await
        .unwrap();
    let removed = client
        .change_project_repository(&RepositoryChange::Remove { id: repository() })
        .await
        .unwrap();

    assert_eq!(serde_json::to_value(moved).unwrap(), row);
    assert_eq!(removed, None);
    let sent: Vec<Value> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| request.body_json::<Value>().unwrap()["variables"].clone())
        .collect();
    assert_eq!(
        sent,
        [
            json!({ "id": repository(), "origin": "git@example.com:team/gateway.git" }),
            json!({ "id": repository() }),
        ]
    );
}

#[hegel::composite]
fn policies(tc: &TestCase) -> PlacementPolicy {
    let text = || gs::text().max_size(8);
    let kinds = vec![
        CapabilityKind::Os,
        CapabilityKind::Tool,
        CapabilityKind::Service,
        CapabilityKind::Provider,
        CapabilityKind::Harness,
    ];
    let count = || gs::integers::<usize>().min_value(0).max_value(3);

    PlacementPolicy {
        repository_ids: (0..tc.draw(count()))
            .map(|_| id(tc.draw(gs::integers::<u128>())).into())
            .collect(),
        requirements: (0..tc.draw(count()))
            .map(|_| PlacementRequirement {
                any_of: (0..tc.draw(count()))
                    .map(|_| PlacementAlternative {
                        kind: tc.draw(gs::sampled_from(kinds.clone())),
                        name: tc.draw(text()),
                        minimum_version: tc.draw(gs::optional(text())),
                        below_version: tc.draw(gs::optional(text())),
                    })
                    .collect(),
            })
            .collect(),
        resources: (0..tc.draw(count()))
            .map(|_| ResourceQuantity {
                name: tc.draw(text()),
                amount: tc.draw(gs::integers::<u64>().max_value((1 << 53) - 1)),
            })
            .collect(),
    }
}

/// A server that stores what it is sent, null included, and answers with it.
#[hegel::test(test_cases = 64)]
fn what_is_saved_is_what_was_asked_for(tc: TestCase) {
    let wanted = tc.draw(gs::optional(policies()));

    let (project_policy, task_policy) = tokio::runtime::Runtime::new().unwrap().block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(|request: &Request| {
                let body: Value = request.body_json().unwrap();
                let sent = body["variables"].as_object().unwrap();
                let data = match (sent.get("policy"), sent.get("additions")) {
                    (Some(policy), None) => json!({
                        "set_project_placement_policy": { "placement_policy": policy },
                    }),
                    (None, Some(additions)) => json!({
                        "set_task_placement_additions": {
                            "placement_additions": additions,
                            "effective_placement_policy": additions,
                        },
                    }),
                    _ => panic!("a policy must be sent, as null to clear it"),
                };
                ResponseTemplate::new(200).set_body_json(json!({ "data": data }))
            })
            .mount(&server)
            .await;
        let client = client(&server);

        (
            client
                .set_project_placement_policy(project(), wanted.as_ref())
                .await
                .unwrap(),
            client
                .set_task_placement_additions(task(), wanted.as_ref())
                .await
                .unwrap(),
        )
    });

    assert_eq!(project_policy, wanted);
    assert_eq!(task_policy.additions, wanted);
    let local = serde_json::to_value(&wanted).unwrap();
    assert_eq!(
        serde_json::from_value::<Option<PlacementPolicy>>(local).unwrap(),
        wanted
    );
}
