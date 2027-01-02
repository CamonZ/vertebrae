use std::path::Path;

use hegel::generators as gs;
use serde_json::{Value, json};
use vertebrae_test_executables::fake_executable;

use super::*;
use crate::host_platform::HostPlatform;

/// A copy of the fixtures that Sacrum checks its own parser with.
const SACRUM_FIXTURE: &str =
    include_str!("../../../sacrum-client/fixtures/capability_evidence.json");

const RUSTC: &str = "version=1.85.0\n\
    [ -f toolchain ] && read -r version < toolchain\n\
    [ \"$version\" = absent ] && echo 'not installed in /secret' >&2 && exit 1\n\
    echo \"rustc $version (4d91de4e4 2025-02-17)\"";

struct Machine {
    dir: tempfile::TempDir,
    host: Host,
    monitor: CapabilityMonitor,
}

impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let host = Host::for_tests(
            HostPlatform::Other { os: "linux".into() },
            bin.to_str().unwrap(),
            dir.path(),
        );
        Self {
            dir,
            host,
            monitor: CapabilityMonitor::default(),
        }
    }

    fn install(&self, name: &str, script: &str) {
        let _ = std::fs::remove_file(self.dir.path().join("bin").join(name));
        fake_executable(&self.dir.path().join("bin"), name, script).unwrap();
    }

    fn checkout(&self, project_id: ProjectId, toolchain: Option<&str>) -> (ProjectId, PathBuf) {
        let root = self.dir.path().join(project_id.to_string());
        std::fs::create_dir_all(&root).unwrap();
        if let Some(toolchain) = toolchain {
            std::fs::write(root.join("toolchain"), format!("{toolchain}\n")).unwrap();
        }
        (project_id, root)
    }

    /// Checks what is due and answers with the entries, without those about a
    /// NATS server that the machine running this test may have.
    async fn entries(&self, plan: &Plan) -> Vec<Value> {
        self.monitor.refresh(plan, &self.host).await;
        entries(&self.monitor.report(plan))
            .into_iter()
            .filter(|entry| entry["name"] != "nats")
            .collect()
    }
}

fn entries(report: &EvidenceReport) -> Vec<Value> {
    let payload = report.payload();
    payload["evidence"]["entries"].as_array().unwrap().clone()
}

fn owners(toml: &str) -> CapabilityChecks {
    let config: vertebrae_sacrum_client::VertebraeConfigFile = toml::from_str(toml).unwrap();
    config.capability_checks
}

fn plan(checkouts: impl IntoIterator<Item = (ProjectId, PathBuf)>) -> Plan {
    Plan::new(
        &CapabilityChecks::default(),
        &checkouts.into_iter().collect(),
    )
}

#[tokio::test]
async fn a_denied_docker_socket_beside_podman_is_reported_as_sacrum_expects() {
    let machine = Machine::new();
    machine.install(
        "docker",
        "[ \"$1\" = --version ] && echo 'Docker version 27.3.1, build x' && exit\nexit 1",
    );
    machine.install("podman", "[ \"$1\" = info ] && echo 5.2 || exit 1");

    let fixture: Value = serde_json::from_str(SACRUM_FIXTURE).unwrap();
    let case = fixture
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "denied Docker socket beside a working Podman")
        .unwrap();
    let mut expected = case["report"]["evidence"]["entries"].clone();
    for entry in expected.as_array_mut().unwrap() {
        entry
            .as_object_mut()
            .unwrap()
            .retain(|_, value| !value.is_null());
    }

    let entries = machine.entries(&plan([])).await;
    for entry in expected.as_array().unwrap() {
        assert!(entries.contains(entry), "{entry} in {entries:?}");
    }
}

#[tokio::test]
async fn each_checkout_reports_its_own_toolchain_if_it_differs() {
    let machine = Machine::new();
    machine.install("rustc", RUSTC);
    let [older, same, broken] = [(); 3].map(|()| ProjectId::new_v4());
    let plan = plan([
        machine.checkout(older, Some("1.79.0")),
        machine.checkout(same, None),
        machine.checkout(broken, Some("absent")),
    ]);

    let entries = machine.entries(&plan).await;

    assert_eq!(entries.len(), 3, "{entries:?}");
    for expected in [
        json!({"kind": "tool", "name": "rust", "status": "ready", "version": "1.85.0"}),
        json!({"kind": "tool", "name": "rust", "status": "ready", "version": "1.79.0", "project_id": older}),
        json!({"kind": "tool", "name": "rust", "status": "unavailable", "project_id": broken}),
    ] {
        assert!(entries.contains(&expected), "{expected} in {entries:?}");
    }
}

/// Results are kept for their cache time, and a service that recovers is
/// noticed right after it.
#[tokio::test]
async fn recovery_is_noticed_when_the_cached_result_is_due() {
    let machine = Machine::new();
    let docker = |entries: Vec<Value>| {
        let service = entries
            .into_iter()
            .find(|entry| entry["kind"] == "service" && entry["name"] == "docker");
        service.unwrap()["status"].clone()
    };
    let plan = plan([]);

    machine.install("docker", "exit 1");
    assert_eq!(docker(machine.entries(&plan).await), "unavailable");

    machine.install("docker", "echo 27.3.1");
    assert_eq!(docker(machine.entries(&plan).await), "unavailable");

    machine.monitor.age(SERVICE_CACHE);
    assert_eq!(docker(machine.entries(&plan).await), "ready");

    machine.install("docker", "exit 1");
    machine.monitor.age(SERVICE_CACHE);
    assert_eq!(docker(machine.entries(&plan).await), "unavailable");
}

#[tokio::test]
async fn the_owners_checks_replace_built_in_ones_and_reveal_nothing() {
    let machine = Machine::new();
    machine.install("rustc", RUSTC);
    machine.install("check", "echo 'token=s3cret at /private/path'; exit \"$1\"");
    machine.install("slow", "exec /bin/sleep 60");
    let (project_id, root) = machine.checkout(ProjectId::new_v4(), Some("1.79.0"));
    let elsewhere = ProjectId::new_v4();
    let owners = owners(&format!(
        r#"
        [[capability_checks]]
        kind = "tool"
        name = "rust"
        command = ["check", "0", "--password=hunter2"]

        [[capability_checks]]
        kind = "service"
        name = "redis"
        command = ["check", "1"]
        project_id = "{project_id}"

        [[capability_checks]]
        kind = "service"
        name = "slow"
        command = ["slow"]
        timeout_seconds = 1

        [[capability_checks]]
        kind = "service"
        name = "elsewhere"
        command = ["check", "0"]
        project_id = "{elsewhere}"
        "#
    ));
    let plan = Plan::new(&owners, &BTreeMap::from([(project_id, root)]));

    let entries = machine.entries(&plan).await;

    assert_eq!(
        entries,
        [
            json!({"kind": "tool", "name": "rust", "status": "ready"}),
            json!({"kind": "service", "name": "slow", "status": "unknown"}),
            json!({"kind": "service", "name": "redis", "status": "unavailable", "project_id": project_id}),
        ]
    );
    let logged = format!("{plan:?}");
    for private in ["hunter2", "s3cret", "/private"] {
        assert!(!logged.contains(private), "{private}");
    }
}

#[test]
fn too_many_observations_give_up_whole_capabilities() {
    let entry = |name: &str, project_id| Entry {
        kind: CheckedKind::Tool,
        name: name.into(),
        status: Status::Ready,
        version: None,
        project_id,
    };
    let in_projects = |name: &str, count| -> Vec<Entry> {
        (0..count)
            .map(|_| entry(name, Some(ProjectId::new_v4())))
            .collect()
    };
    let mut entries = vec![entry("rust", None), entry("otp", None)];
    entries.extend(in_projects("rust", 100));
    entries.extend(in_projects("otp", 50));

    limit(&mut entries);

    assert_eq!(entries.len(), 51);
    assert!(entries.iter().all(|entry| entry.name == "otp"));
}

/// Any findings of any age, read as Sacrum reads them: a project's own entry
/// wins, and nothing without an entry is ready. Ready must then mean that the
/// check for this very place said so, and not too long ago.
#[hegel::test(test_cases = 500)]
fn only_a_recent_confirmation_makes_a_capability_ready(tc: hegel::TestCase) {
    let index = |max: usize| gs::integers::<usize>().max_value(max);
    let projects = [(); 2].map(|()| ProjectId::new_v4());
    let plan = plan(projects.map(|id| (id, Path::new("/checkout").join(id.to_string()))));
    let now = Instant::now() + Duration::from_secs(3600);

    let mut observations = HashMap::new();
    for check in &plan.0 {
        let findings = [
            None,
            Some(Finding::Ready(None)),
            Some(Finding::Ready(Some("1.2".into()))),
            Some(Finding::Ready(Some("1.3".into()))),
            Some(Finding::Unavailable),
            Some(Finding::Unknown),
            Some(Finding::Missing),
        ];
        let Some(finding) = findings[tc.draw(index(6))].clone() else {
            continue;
        };
        let age = Duration::from_secs(tc.draw(gs::integers::<u64>().max_value(500)));
        let at = now - age;
        observations.insert(check.clone(), Observation { finding, at });
    }
    let report = EvidenceReport::new(&plan, &observations, now);

    let ttl = Duration::from_secs(report.ttl_seconds);
    assert!((MIN_TTL..=MAX_TTL).contains(&ttl), "{ttl:?}");
    assert!(report.entries.len() <= MAX_ENTRIES);

    for check in &plan.0 {
        let entry_of = |project_id: Option<ProjectId>| {
            let mut matching = report.entries.iter().filter(|entry| {
                (entry.kind, &entry.name, entry.project_id)
                    == (check.capability.kind, &check.capability.name, project_id)
            });
            let entry = matching.next();
            assert!(matching.next().is_none(), "{check:?} is listed twice");
            entry
        };
        let seen = entry_of(check.project_id()).or_else(|| entry_of(None));
        let ready = seen
            .filter(|entry| entry.status == Status::Ready)
            .map(|entry| entry.version.clone());

        let observation = observations.get(check);
        let confirmed = observation.and_then(|it| match &it.finding {
            Finding::Ready(version) => Some(version.clone()),
            Finding::Unavailable | Finding::Unknown | Finding::Missing => None,
        });
        if ready.is_some() {
            assert_eq!(ready, confirmed, "{check:?}");
            let expires = now.duration_since(observation.unwrap().at) + ttl;
            assert!(expires <= check.cache() + GRACE, "{check:?}");
        }
        // A result that is not even due yet is always used.
        if let Some(it) = observation
            && now.duration_since(it.at) <= check.cache()
        {
            assert_eq!(ready, confirmed, "{check:?}");
        }
    }
}
