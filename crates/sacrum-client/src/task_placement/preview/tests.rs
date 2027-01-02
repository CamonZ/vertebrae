//! The findings follow `policy_admission_test.exs` of Sacrum, which checks the
//! same texts in its decisions.

use std::sync::{Arc, Mutex};

use hegel::{TestCase, generators as gs};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;
use crate::SacrumConfig;
use crate::daemon_service::DaemonRefusal;
use crate::placement_policy::{PlacementRequirement, ResourceQuantity};

const NOW: &str = "2027-01-02T10:00:00Z";
const LATER: &str = "2027-01-02T10:05:00Z";

const ENFORCED: Enforcement = Enforcement {
    locations: false,
    capabilities: true,
};

fn id(value: u128) -> Uuid {
    Uuid::from_u128(value)
}

fn project() -> ProjectId {
    id(1).into()
}

fn ticket() -> TaskId {
    id(2).into()
}

fn market() -> Uuid {
    id(0x31)
}

fn gateway() -> Uuid {
    id(0x32)
}

fn needs(requirements: &[&str]) -> PlacementPolicy {
    PlacementPolicy {
        requirements: requirements
            .iter()
            .map(|text| text.parse::<PlacementRequirement>().unwrap())
            .collect(),
        ..PlacementPolicy::default()
    }
}

fn for_project(enforcement: Enforcement, policy: PlacementPolicy) -> RequirementsDraft {
    RequirementsDraft::Project {
        project_id: project(),
        enforcement,
        policy,
    }
}

fn stored(policy: &PlacementPolicy) -> Value {
    if policy.is_empty() {
        return Value::Null;
    }
    let mut stored = serde_json::to_value(policy).unwrap();
    stored["version"] = json!(1);
    for requirement in stored["requirements"].as_array_mut().unwrap() {
        for alternative in requirement["any_of"].as_array_mut().unwrap() {
            let kind = alternative["kind"].as_str().unwrap().to_uppercase();
            alternative["kind"] = json!(kind);
        }
    }
    stored
}

/// One enrolled machine with a usable checkout that reported `rust` and
/// `docker`, and has market_processor but not trade_gateway.
#[derive(Clone)]
struct Host {
    at: u128,
    name: &'static str,
    os: &'static str,
    online: bool,
    policy: &'static str,
    evidence: Option<Vec<Value>>,
    gateway: (&'static str, &'static str),
}

fn tool(name: &str, status: &str, version: Option<&str>) -> Value {
    json!({
        "kind": "TOOL", "name": name, "status": status, "version": version, "project_id": null,
    })
}

fn service(name: &str, status: &str) -> Value {
    let mut entry = tool(name, status, None);
    entry["kind"] = json!("SERVICE");
    entry
}

impl Host {
    fn linux() -> Self {
        Self {
            at: 0x20,
            name: "Attic",
            os: "linux",
            online: true,
            policy: "ALLOWED",
            evidence: Some(vec![
                tool("rust", "READY", Some("1.90.0")),
                service("docker", "READY"),
            ]),
            gateway: ("ABSENT", "UNKNOWN"),
        }
    }

    fn mac() -> Self {
        Self {
            at: 0x10,
            name: "Studio",
            os: "macos",
            gateway: ("PRESENT", "READY"),
            ..Self::linux()
        }
    }

    fn row(&self) -> Value {
        json!({
            "id": id(self.at), "display_name": self.name, "status": "active",
            "location_id": id(self.at + 1),
            "connection_status": if self.online { "online" } else { "offline" },
            "last_seen_at": NOW, "os": self.os, "health": "healthy",
            "capabilities": { "providers": { "openai": true }, "harnesses": { "codex": true } },
            "capability_evidence": self.evidence.as_ref().map(|entries| json!({
                "reported_at": NOW, "expires_at": LATER, "entries": entries,
            })),
        })
    }

    fn observation(&self, (discovery, readiness): (&str, &str)) -> Value {
        json!({
            "location_id": id(self.at + 1), "discovery": discovery, "readiness": readiness,
            "revision": null, "reported_at": null, "expires_at": null,
        })
    }
}

#[derive(Clone)]
struct Sacrum {
    hosts: Vec<Host>,
    enforcement: Enforcement,
    policy: PlacementPolicy,
    additions: PlacementPolicy,
    pin: Option<Uuid>,
    /// Mutations that it refuses, and how.
    refused: Vec<(&'static str, &'static str)>,
    mutations: Vec<(String, Value)>,
}

impl Sacrum {
    fn new(hosts: Vec<Host>) -> Self {
        Self {
            hosts,
            enforcement: ENFORCED,
            policy: PlacementPolicy::default(),
            additions: PlacementPolicy::default(),
            pin: None,
            refused: Vec::new(),
            mutations: Vec::new(),
        }
    }

    fn flags(&self) -> Value {
        json!({
            "require_locations": self.enforcement.locations,
            "require_capabilities": self.enforcement.capabilities,
        })
    }

    fn availability(&self) -> Value {
        let rows: Vec<Value> = self
            .hosts
            .iter()
            .map(|host| {
                json!({
                    "location_id": id(host.at + 1), "discovery": "PRESENT", "policy": host.policy,
                    "readiness": "READY", "available": host.policy == "ALLOWED",
                    "discovered_at": NOW,
                })
            })
            .collect();
        let mut project = self.flags();
        project["availability"] = json!(rows);
        project
    }

    fn requirements(&self) -> Value {
        let repository = |id: Uuid, name: &str, states: Vec<(&str, &str)>| {
            let locations: Vec<Value> = self
                .hosts
                .iter()
                .zip(states)
                .map(|(host, state)| host.observation(state))
                .collect();
            json!({
                "id": id, "project_id": project(), "name": name,
                "origin": format!("example.com/team/{name}"), "locations": locations,
            })
        };
        let ready = vec![("PRESENT", "READY"); self.hosts.len()];
        let gateways = self.hosts.iter().map(|host| host.gateway).collect();

        let mut row = self.flags();
        row["id"] = json!(project());
        row["placement_policy"] = stored(&self.policy);
        row["repositories"] = json!([
            repository(market(), "market_processor", ready),
            repository(gateway(), "trade_gateway", gateways),
        ]);
        row
    }

    fn answer(&mut self, body: &Value) -> Value {
        let query = body["query"].as_str().unwrap();
        let variables = &body["variables"];
        if let Some((_, text)) = query.split_once("mutation ") {
            let operation = text.split('(').next().unwrap().to_owned();
            self.mutations.push((operation.clone(), variables.clone()));
            let refusal = self.refused.iter().find(|(name, _)| *name == operation);
            if let Some((_, message)) = refusal {
                return json!({ "errors": [{ "message": message }] });
            }
            return self.change(&operation, variables);
        }

        let hosts: Vec<Value> = self.hosts.iter().map(Host::row).collect();
        if query.contains("query ProjectPlacement") {
            return json!({ "data": { "project": self.requirements() } });
        }
        if query.contains("task(id: $id)") {
            return json!({ "data": { "daemons": hosts, "task": {
                "id": ticket(), "key": "VTB-1", "title": "Build", "pinned_location_id": self.pin,
                "placement_requirements": [], "workspace": null, "run_controls": null,
                "current_step": null, "project": self.availability(),
                "placement_additions": stored(&self.additions),
                "requirements": self.requirements(),
            } } });
        }
        json!({ "data": {
            "daemons": hosts,
            "availability": self.availability(),
            "requirements": self.requirements(),
        } })
    }

    fn change(&mut self, operation: &str, variables: &Value) -> Value {
        let policy = |value: &Value| -> PlacementPolicy {
            if value.is_null() {
                PlacementPolicy::default()
            } else {
                serde_json::from_value(value.clone()).unwrap()
            }
        };
        match operation {
            "SetProjectPlacementPolicy" => {
                self.policy = policy(&variables["policy"]);
                json!({ "data": { "set_project_placement_policy": {
                    "placement_policy": stored(&self.policy),
                } } })
            }
            "SetProjectEnforcement" => {
                self.enforcement = Enforcement {
                    locations: variables["locations"] == true,
                    capabilities: variables["capabilities"] == true,
                };
                json!({ "data": { "update_project": self.flags() } })
            }
            "SetTaskPlacementAdditions" => {
                self.additions = policy(&variables["additions"]);
                json!({ "data": { "set_task_placement_additions": {
                    "placement_additions": stored(&self.additions),
                    "effective_placement_policy": null,
                } } })
            }
            other => panic!("no mutation {other}"),
        }
    }
}

async fn serve(sacrum: Sacrum) -> (GraphqlClient, Arc<Mutex<Sacrum>>, MockServer) {
    let state = Arc::new(Mutex::new(sacrum));
    let server = MockServer::start().await;
    let answering = Arc::clone(&state);
    Mock::given(method("POST"))
        .respond_with(move |request: &Request| {
            let body: Value = request.body_json().unwrap();
            let answer = answering.lock().unwrap().answer(&body);
            ResponseTemplate::new(200).set_body_json(answer)
        })
        .mount(&server)
        .await;
    let client = GraphqlClient::new(SacrumConfig::new(
        server.uri(),
        "token".into(),
        "irrelevant".into(),
    ));
    (client, state, server)
}

async fn preview(sacrum: Sacrum, draft: RequirementsDraft) -> RequirementsPreview {
    let (client, state, _server) = serve(sacrum).await;
    let preview = client.preview_requirements(&draft).await.unwrap();
    assert!(
        state.lock().unwrap().mutations.is_empty(),
        "a preview changes nothing"
    );
    preview
}

fn eligible(preview: &RequirementsPreview) -> Vec<&str> {
    let eligible = preview.machines.iter().filter(|machine| machine.eligible);
    eligible.map(|machine| machine.name.as_str()).collect()
}

#[tokio::test]
async fn a_missing_sibling_excludes_only_the_machine_without_it() {
    let fleet = Sacrum::new(vec![Host::linux(), Host::mac()]);
    let requiring = |ids: &[Uuid]| PlacementPolicy {
        repository_ids: ids.iter().map(|id| (*id).into()).collect(),
        ..PlacementPolicy::default()
    };

    let shared = preview(fleet.clone(), for_project(ENFORCED, requiring(&[market()]))).await;
    assert_eq!(eligible(&shared), ["Attic", "Studio"]);
    assert_eq!(shared.added, ["repository:market_processor"]);
    assert!(shared.warnings.is_empty());

    let sibling = preview(
        fleet.clone(),
        for_project(ENFORCED, requiring(&[market(), gateway()])),
    )
    .await;
    assert_eq!(eligible(&sibling), ["Studio"]);
    assert_eq!(
        sibling.machines[0].unmet,
        ["repository:trade_gateway (absent)"]
    );

    let (client, _, _server) = serve(fleet).await;
    let undeclared = for_project(ENFORCED, requiring(&[id(0x99)]));
    assert!(matches!(
        client.preview_requirements(&undeclared).await,
        Err(DaemonServiceError::InvalidInput { .. })
    ));
}

/// What a machine lacks for certain, and what it only failed to report.
type Findings = (&'static [&'static str], &'static [&'static str]);

#[tokio::test]
async fn findings_read_like_sacrums_decisions_and_keep_unreported_apart() {
    let inside = |mut entry: Value, project: Uuid| {
        entry["project_id"] = json!(project);
        entry
    };
    let rust = "tool:rust >=1.85 <2";
    let cases: Vec<(&str, Option<Vec<Value>>, Findings)> = vec![
        (
            rust,
            Some(vec![tool("rust", "READY", Some("1.85"))]),
            (&[], &[]),
        ),
        (
            rust,
            Some(vec![tool("rust", "READY", Some("1.79"))]),
            (&["tool:rust >=1.85 <2 (found 1.79)"], &[]),
        ),
        (
            rust,
            Some(vec![tool("rust", "READY", Some("2.0"))]),
            (&["tool:rust >=1.85 <2 (found 2.0)"], &[]),
        ),
        (
            rust,
            Some(vec![tool("rust", "READY", None)]),
            (&[], &["tool:rust >=1.85 <2 (version unknown)"]),
        ),
        (
            rust,
            Some(vec![tool("rust", "STALE", Some("1.90"))]),
            (&[], &["tool:rust >=1.85 <2 (stale)"]),
        ),
        (
            rust,
            Some(vec![
                tool("rust", "READY", Some("1.90")),
                inside(tool("rust", "READY", Some("1.79")), id(1)),
            ]),
            (&["tool:rust >=1.85 <2 (found 1.79)"], &[]),
        ),
        (
            rust,
            Some(vec![
                tool("rust", "READY", Some("1.90")),
                inside(tool("rust", "READY", Some("1.79")), id(0x77)),
            ]),
            (&[], &[]),
        ),
        (
            "service:docker",
            Some(vec![
                tool("docker", "READY", None),
                service("docker", "UNAVAILABLE"),
            ]),
            (&["service:docker (unavailable)"], &[]),
        ),
        (
            "service:docker or service:podman",
            Some(vec![
                service("docker", "UNAVAILABLE"),
                service("podman", "READY"),
            ]),
            (&[], &[]),
        ),
        (
            "service:docker or service:podman",
            Some(vec![
                service("docker", "UNAVAILABLE"),
                service("podman", "UNKNOWN"),
            ]),
            (
                &[],
                &["service:docker (unavailable) or service:podman (unknown)"],
            ),
        ),
        (
            "service:docker",
            None,
            (&[], &["service:docker (not reported)"]),
        ),
        ("os:macos", None, (&["os:macos (found linux)"], &[])),
        ("provider:openai or harness:absent", None, (&[], &[])),
        ("harness:absent", None, (&["harness:absent (missing)"], &[])),
    ];

    for (requirement, evidence, (unmet, unreported)) in cases {
        let host = Host {
            evidence,
            ..Host::linux()
        };
        let preview = preview(
            Sacrum::new(vec![host]),
            for_project(ENFORCED, needs(&[requirement])),
        )
        .await;

        let [machine] = preview.machines.as_slice() else {
            panic!("expected one machine");
        };
        assert_eq!(machine.unmet, unmet, "{requirement}");
        assert_eq!(machine.unreported, unreported, "{requirement}");
        assert_eq!(machine.eligible, unmet.is_empty() && unreported.is_empty());

        let partial = PreviewWarning::PartialReports {
            machines: vec!["Attic".into()],
        };
        assert_eq!(preview.warnings.contains(&partial), !unreported.is_empty());
    }
}

#[tokio::test]
async fn an_offline_daemon_is_not_eligible_and_leaves_nobody_to_take_the_work() {
    let offline = Host {
        online: false,
        evidence: None,
        ..Host::linux()
    };
    let preview = preview(
        Sacrum::new(vec![offline]),
        for_project(ENFORCED, needs(&["service:docker"])),
    )
    .await;

    assert_eq!(preview.machines[0].obstacles, [Obstacle::Offline]);
    assert_eq!(preview.warnings, [PreviewWarning::NoEligibleMachine]);
}

#[tokio::test]
async fn a_ticket_adds_to_its_project_and_keeps_its_pin() {
    let mut sacrum = Sacrum::new(vec![Host::linux(), Host::mac()]);
    sacrum.policy = needs(&["service:docker"]);
    sacrum.policy.resources = vec![ResourceQuantity {
        name: "cpu_cores".into(),
        amount: 2,
    }];
    sacrum.additions = needs(&["os:linux"]);
    sacrum.pin = Some(id(Host::linux().at + 1));
    let draft = RequirementsDraft::Task {
        task_id: ticket(),
        additions: needs(&["os:macos"]),
    };

    let preview = preview(sacrum, draft).await;

    assert_eq!(preview.added, ["os:macos"]);
    assert_eq!(preview.removed, ["os:linux"]);
    assert_eq!(preview.inherited, ["service:docker", "cpu_cores:2"]);
    assert_eq!(preview.machines[0].unmet, ["os:macos (found linux)"]);
    let mac = &preview.machines[1];
    assert!(!mac.considered && !mac.eligible && mac.unmet.is_empty());
    assert_eq!(
        preview.warnings,
        [
            PreviewWarning::NoEligibleMachine,
            PreviewWarning::ResourcesNotCompared {
                resources: vec!["cpu_cores".into()]
            },
        ]
    );
}

/// The table under "Enforcement flags" in Sacrum's placement contract.
#[hegel::test(test_cases = 100)]
fn each_combination_of_flags_admits_what_the_contract_says(tc: TestCase) {
    let enforcement = Enforcement {
        locations: tc.draw(gs::booleans()),
        capabilities: tc.draw(gs::booleans()),
    };
    let required = tc.draw(gs::booleans());
    let hosts: Vec<(Host, bool, bool)> = [Host::linux(), Host::mac()]
        .into_iter()
        .map(|mut host| {
            let allowed = tc.draw(gs::booleans());
            let has_docker = tc.draw(gs::booleans());
            host.online = tc.draw(gs::booleans());
            host.policy = if allowed {
                "ALLOWED"
            } else {
                tc.draw(gs::sampled_from(vec!["UNDECIDED", "DENIED"]))
            };
            host.evidence = has_docker.then(|| vec![service("docker", "READY")]);
            (host, allowed, has_docker)
        })
        .collect();
    let expected: Vec<&str> = hosts
        .iter()
        .filter(|(host, allowed, has_docker)| {
            let permitted = match (enforcement.locations, enforcement.capabilities) {
                (false, false) => true,
                (true, false) => *allowed,
                (_, true) => *allowed && (*has_docker || !required),
            };
            host.online && permitted
        })
        .map(|(host, ..)| host.name)
        .collect();

    let sacrum = Sacrum::new(hosts.iter().map(|(host, ..)| host.clone()).collect());
    let policy = if required {
        needs(&["service:docker"])
    } else {
        PlacementPolicy::default()
    };
    let preview = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(preview(sacrum, for_project(enforcement, policy)));

    assert_eq!(eligible(&preview), expected);
    assert_eq!(
        preview
            .warnings
            .contains(&PreviewWarning::NoEligibleMachine),
        expected.is_empty()
    );
    assert_eq!(
        preview.warnings.contains(&PreviewWarning::NotEnforced),
        required && !enforcement.capabilities
    );
}

#[tokio::test]
async fn saving_sends_only_what_differs_and_reads_back_the_same() {
    let off = Enforcement::default();
    let policy = needs(&["tool:rust >=1.85 <2 or service:docker"]);
    let (client, state, _server) = serve(Sacrum::new(vec![Host::linux()])).await;
    let sent = || -> Vec<String> {
        let mut state = state.lock().unwrap();
        let sent = std::mem::take(&mut state.mutations);
        sent.into_iter().map(|(operation, _)| operation).collect()
    };

    for (enforcement, policy, expected) in [
        (ENFORCED, PlacementPolicy::default(), vec![]),
        (ENFORCED, policy.clone(), vec!["SetProjectPlacementPolicy"]),
        (ENFORCED, policy.clone(), vec![]),
        (off, policy.clone(), vec!["SetProjectEnforcement"]),
        (
            ENFORCED,
            PlacementPolicy::default(),
            vec!["SetProjectPlacementPolicy", "SetProjectEnforcement"],
        ),
    ] {
        let draft = for_project(enforcement, policy.clone());
        let preview = client.preview_requirements(&draft).await.unwrap();

        let saved = client.save_requirements(&draft).await.unwrap();

        assert_eq!(saved.enforcement_error, None);
        assert_eq!(preview.has_changes(), !expected.is_empty());
        assert_eq!(sent(), expected);
        let read = client.project_placement(project()).await.unwrap();
        assert_eq!(read.enforcement, enforcement);
        assert_eq!(read.policy.unwrap_or_default(), policy);
    }
}

#[tokio::test]
async fn a_refusal_says_what_was_saved() {
    let draft = for_project(Enforcement::default(), needs(&["os:linux"]));
    let mut sacrum = Sacrum::new(vec![Host::linux()]);

    sacrum.refused = vec![("SetProjectEnforcement", "forbidden")];
    let (client, state, _server) = serve(sacrum.clone()).await;
    let saved = client.save_requirements(&draft).await.unwrap();
    assert_eq!(saved.enforcement_error.as_deref(), Some("forbidden"));
    assert_eq!(state.lock().unwrap().policy, needs(&["os:linux"]));

    sacrum.refused = vec![("SetProjectPlacementPolicy", "forbidden")];
    let (client, state, _server) = serve(sacrum.clone()).await;
    let refused = client.save_requirements(&draft).await.unwrap_err();
    assert_eq!(refused.to_string(), "forbidden");
    assert_eq!(state.lock().unwrap().enforcement, ENFORCED);

    sacrum.refused = vec![("SetTaskPlacementAdditions", "workspace_locked")];
    let (client, _, _server) = serve(sacrum).await;
    let running = RequirementsDraft::Task {
        task_id: ticket(),
        additions: needs(&["os:linux"]),
    };
    assert!(matches!(
        client.save_requirements(&running).await,
        Err(DaemonServiceError::Refused(DaemonRefusal::ActiveRun))
    ));
}
