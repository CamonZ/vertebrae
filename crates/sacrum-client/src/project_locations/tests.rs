use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use hegel::{TestCase, generators as gs};
use serde_json::{Value, json};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::*;
use crate::SacrumConfig;
use crate::daemon_service::DaemonRefusal;

const REVISION: &str = "0123456789abcdef0123456789abcdef01234567";
const REFUSED: &str = "Project or location unavailable";

/// A location and a project, by index.
type Pair = (usize, usize);

fn location(index: usize) -> Uuid {
    Uuid::from_u128(0x10 + index as u128)
}

fn project(index: usize) -> ProjectId {
    Uuid::from_u128(0x20 + index as u128).into()
}

fn client(server: &MockServer) -> GraphqlClient {
    GraphqlClient::new(SacrumConfig::new(
        server.uri(),
        "token".into(),
        "irrelevant".into(),
    ))
}

/// Sacrum's side: rows per pair, and what it last heard from each location.
struct Sacrum {
    projects: usize,
    daemons: Vec<Value>,
    rows: BTreeMap<Pair, Value>,
    /// What each location's complete inventory listed.
    found: BTreeSet<Pair>,
    requires_locations: bool,
}

impl Sacrum {
    fn new(locations: usize, projects: usize) -> Self {
        let daemons = (0..locations)
            .map(|index| {
                json!({
                    "id": Uuid::from_u128(0x30 + index as u128),
                    "display_name": format!("location {index}"),
                    "status": "active",
                    "location_id": location(index),
                    "connection_status": "online",
                    "last_seen_at": "2026-12-31T10:00:00.123456Z",
                })
            })
            .collect();
        Self {
            projects,
            daemons,
            rows: BTreeMap::new(),
            found: BTreeSet::new(),
            requires_locations: true,
        }
    }

    fn list(&self) -> Value {
        let projects: Vec<Value> = (0..self.projects)
            .map(|index| {
                let rows: Vec<&Value> = self
                    .rows
                    .iter()
                    .filter(|((_, project), _)| *project == index)
                    .map(|(_, row)| row)
                    .collect();
                json!({
                    "id": project(index),
                    "name": format!("Project {index}"),
                    "slug": format!("project-{index}"),
                    "require_locations": self.requires_locations,
                    "require_capabilities": false,
                    "locations": rows,
                    "availability": self.availability(index),
                })
            })
            .collect();
        json!({ "data": { "daemons": self.daemons, "projects": projects } })
    }

    /// As `Sacrum.Repo.ProjectLocations.availability/2` describes it.
    fn availability(&self, project: usize) -> Vec<Value> {
        (0..self.daemons.len())
            .filter_map(|at| {
                let row = self.rows.get(&(at, project));
                let found = self.found.contains(&(at, project));
                if row.is_none() && !found {
                    return None;
                }

                let policy = match row.map(|row| row["enabled"] == json!(true)) {
                    None => "UNDECIDED",
                    Some(true) => "ALLOWED",
                    Some(false) => "DENIED",
                };
                let readiness = match row.and_then(|row| row["ready"].as_bool()) {
                    None => "UNKNOWN",
                    Some(true) => "READY",
                    Some(false) => "NOT_READY",
                };
                Some(json!({
                    "location_id": location(at),
                    "discovery": if found { "PRESENT" } else { "ABSENT" },
                    "policy": policy,
                    "readiness": readiness,
                    "available": found && readiness == "READY",
                    "discovered_at": found.then_some("2026-12-31T09:59:00Z"),
                }))
            })
            .collect()
    }

    fn set(&mut self, variables: &Value) -> Value {
        let at = (0..self.daemons.len()).find(|index| {
            self.daemons[*index]["status"] == "active"
                && variables["locationId"] == json!(location(*index))
        });
        let of = (0..self.projects).find(|index| variables["projectId"] == json!(project(*index)));
        let (Some(at), Some(of)) = (at, of) else {
            return json!({ "errors": [{ "message": REFUSED }] });
        };

        let enabled = &variables["enabled"];
        let unchanged = self
            .rows
            .get(&(at, of))
            .is_some_and(|row| row["enabled"] == *enabled);
        if !unchanged {
            self.rows.insert(
                (at, of),
                json!({
                    "location_id": location(at), "enabled": enabled,
                    "ready": null, "revision": null, "reported_at": null,
                }),
            );
        }
        json!({ "data": { "setProjectLocation": { "enabled": enabled } } })
    }

    fn report(&mut self, pair: Pair, ready: bool, reported_at: &str) {
        let row = self.rows.get_mut(&pair).unwrap();
        row["ready"] = json!(ready);
        row["revision"] = json!(ready.then_some(REVISION));
        row["reported_at"] = json!(reported_at);
    }
}

#[derive(Clone)]
struct Serve(Arc<Mutex<Sacrum>>);

impl Respond for Serve {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = request.body_json().unwrap();
        let mut sacrum = self.0.lock().unwrap();
        let mutates = body["query"].as_str().unwrap().contains("mutation");
        let answer = if mutates {
            sacrum.set(&body["variables"])
        } else {
            sacrum.list()
        };
        ResponseTemplate::new(200).set_body_json(answer)
    }
}

async fn serve(sacrum: Sacrum) -> (MockServer, Arc<Mutex<Sacrum>>) {
    let state = Arc::new(Mutex::new(sacrum));
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(Serve(Arc::clone(&state)))
        .mount(&server)
        .await;
    (server, state)
}

async fn states(client: &GraphqlClient) -> BTreeMap<Pair, Availability> {
    let listed = client.list_project_locations().await.unwrap();
    let mut states = BTreeMap::new();
    for (of, listed_project) in listed.projects.iter().enumerate() {
        assert_eq!(listed_project.id, project(of));
        for entry in &listed_project.locations {
            let at = listed
                .locations
                .iter()
                .position(|candidate| candidate.id == entry.location_id)
                .unwrap();
            states.insert((at, of), entry.state);
        }
    }
    states
}

async fn answering(body: Value) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;
    server
}

/// Three projects at two locations: whatever happens to one pair, the other
/// five stay as they were.
#[hegel::test(test_cases = 100)]
fn a_change_affects_only_its_own_pair(tc: TestCase) {
    let history: Vec<(Pair, usize)> = (0..tc
        .draw(gs::integers::<usize>().min_value(1).max_value(15)))
        .map(|_| {
            let at = tc.draw(gs::integers::<usize>().max_value(1));
            let of = tc.draw(gs::integers::<usize>().max_value(2));
            ((at, of), tc.draw(gs::integers::<usize>().max_value(3)))
        })
        .collect();

    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let (server, sacrum) = serve(Sacrum::new(2, 3)).await;
        let client = client(&server);
        let mut expected = BTreeMap::new();

        for (pair, action) in history {
            let (at, of) = pair;
            match action {
                0 => {
                    client
                        .set_project_location(project(of), location(at), true)
                        .await
                        .unwrap();
                    expected.entry(pair).or_insert(Availability::Provisioning);
                }
                1 => {
                    client
                        .set_project_location(project(of), location(at), false)
                        .await
                        .unwrap();
                    expected.remove(&pair);
                }
                _ if expected.contains_key(&pair) => {
                    let ready = action == 2;
                    let now = "2026-12-31T10:00:00Z";
                    sacrum.lock().unwrap().report(pair, ready, now);
                    let state = if ready {
                        Availability::Ready
                    } else {
                        Availability::Failed
                    };
                    expected.insert(pair, state);
                }
                _ => {}
            }
            assert_eq!(states(&client).await, expected);
        }
    });
}

#[tokio::test]
async fn states_tell_what_was_asked_from_what_the_location_answered() {
    let fresh = Some("2026-12-31T09:55:01Z");
    let expired = Some("2026-12-31T09:54:59Z");
    let cases = [
        ("online", None, None, Availability::Provisioning),
        ("online", Some(true), fresh, Availability::Ready),
        ("online", Some(false), fresh, Availability::Failed),
        ("online", Some(true), expired, Availability::Provisioning),
        ("online", Some(false), expired, Availability::Provisioning),
        ("stale", None, None, Availability::Requested),
        ("stale", Some(true), fresh, Availability::Offline),
        ("offline", None, None, Availability::Requested),
        ("offline", Some(true), fresh, Availability::Offline),
        ("offline", Some(false), expired, Availability::Offline),
    ];

    for (connection, ready, reported_at, expected) in cases {
        let mut sacrum = Sacrum::new(1, 1);
        sacrum.daemons[0]["connection_status"] = json!(connection);
        sacrum.set(&json!({
            "projectId": project(0), "locationId": location(0), "enabled": true,
        }));
        if let Some((ready, reported_at)) = ready.zip(reported_at) {
            sacrum.report((0, 0), ready, reported_at);
        }

        let (server, _) = serve(sacrum).await;
        let client = client(&server);
        assert_eq!(
            states(&client).await,
            BTreeMap::from([((0, 0), expected)]),
            "{connection} {ready:?} {reported_at:?}"
        );

        // The commit stays known when the location is no longer ready.
        let listed = client.list_project_locations().await.unwrap();
        let reported = reported_at
            .filter(|_| ready == Some(true))
            .map(|at| ReportedRevision {
                revision: REVISION.into(),
                at: at.parse().unwrap(),
            });
        assert_eq!(listed.projects[0].locations[0].reported, reported);
    }
}

#[tokio::test]
async fn only_active_daemons_with_a_location_are_offered() {
    let mut sacrum = Sacrum::new(3, 1);
    sacrum.daemons[0]["status"] = json!("revoked");
    sacrum.daemons[1]["location_id"] = Value::Null;
    let (server, _) = serve(sacrum).await;
    let client = client(&server);

    let listed = client.list_project_locations().await.unwrap();
    assert_eq!(listed.locations.len(), 1);
    assert_eq!(listed.locations[0].id, location(2));
    assert_eq!(listed.locations[0].name, "location 2");

    let refused = client
        .set_project_location(project(0), location(0), true)
        .await;
    assert!(matches!(
        refused,
        Err(DaemonServiceError::Refused(DaemonRefusal::Other(message))) if message == REFUSED
    ));
}

#[tokio::test]
async fn a_sacrum_without_project_locations_is_named_as_such() {
    for field in [
        "location_id",
        "locations",
        "availability",
        "setProjectLocation",
    ] {
        let message = format!("Cannot query field \"{field}\" on type \"T\".");
        let server = answering(json!({ "errors": [{ "message": message }] })).await;
        let client = client(&server);

        let result = if field == "setProjectLocation" {
            client
                .set_project_location(project(0), location(0), true)
                .await
        } else {
            client.list_project_locations().await.map(|_| ())
        };
        assert!(matches!(
            result,
            Err(DaemonServiceError::LocationsUnsupported)
        ));
    }
}

#[tokio::test]
async fn a_lost_answer_to_a_change_is_not_reported_as_a_refusal() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(502))
        .mount(&server)
        .await;

    let result = client(&server)
        .set_project_location(project(0), location(0), false)
        .await;
    assert!(matches!(
        result,
        Err(DaemonServiceError::AmbiguousTransport(_))
    ));
}

type Rule = fn(&CheckoutFacts, bool, bool) -> Standing;

/// Every combination of facts for which `rule` contradicts Sacrum's admission
/// rules (`docs/daemon-lifecycle.md`, "Checkout inventories") or hides what the
/// owner decided.
fn contradictions(rule: Rule) -> Vec<String> {
    let mut contradictions = Vec::new();
    for discovery in [
        CheckoutDiscovery::Unknown,
        CheckoutDiscovery::Present,
        CheckoutDiscovery::Absent,
    ] {
        for policy in [
            CheckoutPolicy::Undecided,
            CheckoutPolicy::Allowed,
            CheckoutPolicy::Denied,
        ] {
            for readiness in [
                CheckoutReadiness::Unknown,
                CheckoutReadiness::Stale,
                CheckoutReadiness::NotReady,
                CheckoutReadiness::Ready,
            ] {
                for (online, requires_approval) in
                    [(false, false), (false, true), (true, false), (true, true)]
                {
                    let sacrum_available = policy == CheckoutPolicy::Allowed
                        && readiness == CheckoutReadiness::Ready
                        && discovery != CheckoutDiscovery::Absent;
                    let facts = CheckoutFacts {
                        discovery,
                        policy,
                        readiness,
                        available: sacrum_available,
                        discovered_at: None,
                    };
                    let standing = rule(&facts, online, requires_approval);

                    let available = standing == Standing::Available;
                    let holds = [
                        !requires_approval || available == (sacrum_available && online),
                        !available || online,
                        (standing == Standing::Blocked) == (policy == CheckoutPolicy::Denied),
                        standing != Standing::NeedsApproval
                            || (requires_approval && policy == CheckoutPolicy::Undecided),
                        standing != Standing::NoCheckout || discovery == CheckoutDiscovery::Absent,
                    ];
                    if holds.contains(&false) {
                        contradictions.push(format!(
                            "{discovery:?} {policy:?} {readiness:?} online={online} \
                             requires_approval={requires_approval}: {standing:?} {holds:?}"
                        ));
                    }
                }
            }
        }
    }
    contradictions
}

/// The facts have 144 combinations, so checking each of them is a proof.
#[test]
fn a_standing_never_promises_more_than_sacrum_admits() {
    let none: [String; 0] = [];
    assert_eq!(contradictions(CheckoutFacts::standing), none);

    let finding_is_allowing: Rule = |facts, online, requires_approval| match facts.policy {
        CheckoutPolicy::Undecided if online => Standing::Available,
        _ => facts.standing(online, requires_approval),
    };
    assert!(!contradictions(finding_is_allowing).is_empty());
}

/// One project at two locations and two projects at one, through discovery,
/// decisions, lost checkouts and reconnects. Nothing but the owner's own change
/// ever allows a project.
#[hegel::test(test_cases = 100)]
fn only_the_owner_allows_a_project(tc: TestCase) {
    let mut sacrum = Sacrum::new(2, 2);
    sacrum.requires_locations = tc.draw(gs::booleans());
    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(12));
    let history: Vec<(Pair, usize)> = (0..steps)
        .map(|_| {
            let at = tc.draw(gs::integers::<usize>().max_value(1));
            let of = tc.draw(gs::integers::<usize>().max_value(1));
            ((at, of), tc.draw(gs::integers::<usize>().max_value(5)))
        })
        .collect();

    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (server, sacrum) = serve(sacrum).await;
        let client = client(&server);
        let mut decisions = BTreeMap::new();

        for (pair, action) in history {
            let (at, of) = pair;
            match action {
                0 | 1 => {
                    let allow = action == 0;
                    client
                        .set_project_location(project(of), location(at), allow)
                        .await
                        .unwrap();
                    decisions.insert(pair, allow);
                }
                2 => _ = sacrum.lock().unwrap().found.insert(pair),
                3 => _ = sacrum.lock().unwrap().found.remove(&pair),
                4 | 5 => {
                    let status = if action == 4 { "offline" } else { "online" };
                    sacrum.lock().unwrap().daemons[at]["connection_status"] = json!(status);
                }
                _ => unreachable!(),
            }

            let listed = client.list_project_locations().await.unwrap();
            for (of, project) in listed.projects.iter().enumerate() {
                for checkout in &project.checkouts {
                    let at = (0..2)
                        .find(|at| location(*at) == checkout.location_id)
                        .unwrap();
                    let expected = match decisions.get(&(at, of)) {
                        None => CheckoutPolicy::Undecided,
                        Some(true) => CheckoutPolicy::Allowed,
                        Some(false) => CheckoutPolicy::Denied,
                    };
                    assert_eq!(checkout.policy, expected);

                    let found = sacrum.lock().unwrap().found.contains(&(at, of));
                    assert_eq!(checkout.discovered_at.is_some(), found);
                    if project.requires_approval && expected != CheckoutPolicy::Allowed {
                        assert_ne!(checkout.standing, Standing::Available);
                    }
                }
            }
        }
    });
}
