//! Which tools and services work on this machine, as far as checks confirmed.
//!
//! [`crate::HostPlatform`] only looks for executables. Here they are run, in
//! each project's checkout too where a toolchain can be overridden. Sacrum gets
//! names, versions and verdicts, never paths, commands or what a check printed.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures::StreamExt;
use serde::Serialize;
use tokio::time::Instant;
use vertebrae_core::ProjectId;
use vertebrae_sacrum_client::{CapabilityCheck, CapabilityChecks, CheckedKind};

mod probe;

pub(crate) use probe::Host;
use probe::{Probe, Service, TOOLS};

const EVIDENCE_VERSION: u8 = 1;
/// The most entries Sacrum accepts.
const MAX_ENTRIES: usize = 128;
const MAX_TTL: Duration = Duration::from_secs(90);
/// Evidence has to outlive the time until the next message with some.
const MIN_TTL: Duration = Duration::from_secs(45);

const TOOL_CACHE: Duration = Duration::from_secs(300);
/// Shorter than a heartbeat, so that each one brings a new result.
const SERVICE_CACHE: Duration = Duration::from_secs(20);
/// How long a result outlives its cache time while the next one is awaited.
const GRACE: Duration = Duration::from_secs(90);

const CONCURRENT_CHECKS: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Capability {
    kind: CheckedKind,
    name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Finding {
    /// It works, at this version if that is a plain number.
    Ready(Option<String>),
    Unavailable,
    /// The check could not decide.
    Unknown,
    /// There is nothing here to check.
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Checkout {
    project_id: ProjectId,
    root: PathBuf,
}

/// One check, and everything its result depends on.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Check {
    capability: Capability,
    /// Where it runs and counts; `None` for the whole machine.
    checkout: Option<Checkout>,
    probe: Probe,
}

impl Check {
    fn custom(check: &CapabilityCheck, checkout: Option<Checkout>) -> Self {
        Self {
            capability: capability_of(check),
            checkout,
            probe: Probe::Custom(check.clone()),
        }
    }

    fn project_id(&self) -> Option<ProjectId> {
        self.checkout.as_ref().map(|checkout| checkout.project_id)
    }

    fn cache(&self) -> Duration {
        match &self.probe {
            Probe::Tool(_) => TOOL_CACHE,
            Probe::Service(_) => SERVICE_CACHE,
            Probe::Custom(check) => Duration::from_secs(check.cache_seconds),
        }
    }
}

fn capability_of(check: &CapabilityCheck) -> Capability {
    Capability {
        kind: check.kind,
        name: check.name.clone(),
    }
}

/// The checks that apply to this machine and its checkouts, each once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan(Vec<Check>);

impl Plan {
    /// A check of the owner takes the place of the built-in one, in its project
    /// or everywhere.
    pub(crate) fn new(owners: &CapabilityChecks, checkouts: &BTreeMap<ProjectId, PathBuf>) -> Self {
        let is_replaced = |capability: &Capability, project_id: Option<ProjectId>| {
            owners.iter().any(|check| {
                capability_of(check) == *capability
                    && (check.project_id.is_none() || check.project_id == project_id)
            })
        };
        let checkouts: Vec<Checkout> = checkouts
            .iter()
            .map(|(project_id, root)| Checkout {
                project_id: *project_id,
                root: root.clone(),
            })
            .collect();
        let mut checks = Vec::new();

        for tool in &TOOLS {
            let in_projects = checkouts.iter().filter(|_| tool.can_be_overridden);
            let places = std::iter::once(None).chain(in_projects.cloned().map(Some));
            checks.extend(places.map(|checkout| Check {
                capability: Capability {
                    kind: CheckedKind::Tool,
                    name: tool.name.to_owned(),
                },
                checkout,
                probe: Probe::Tool(tool),
            }));
        }
        checks.extend(Service::ALL.map(|service| Check {
            capability: Capability {
                kind: CheckedKind::Service,
                name: service.name().to_owned(),
            },
            checkout: None,
            probe: Probe::Service(service),
        }));
        checks.retain(|check| !is_replaced(&check.capability, check.project_id()));

        for check in owners.iter() {
            let checkout = checkouts
                .iter()
                .find(|checkout| Some(checkout.project_id) == check.project_id);
            if check.project_id.is_none() || checkout.is_some() {
                checks.push(Check::custom(check, checkout.cloned()));
            }
        }
        Self(checks)
    }
}

#[derive(Debug, Clone)]
struct Observation {
    finding: Finding,
    /// When its check started.
    at: Instant,
}

/// Runs checks and keeps what they found until they are due again.
#[derive(Default)]
pub struct CapabilityMonitor {
    observations: Mutex<HashMap<Check, Observation>>,
}

impl CapabilityMonitor {
    /// Runs the checks that are due, quickly expiring ones first. Each has a
    /// time limit, and its result counts as soon as it is there.
    pub(crate) async fn refresh(&self, plan: &Plan, host: &Host) {
        let mut due: Vec<&Check> = {
            let mut observations = self.observations();
            observations.retain(|check, _| plan.0.contains(check));
            plan.0
                .iter()
                .filter(|check| {
                    observations
                        .get(check)
                        .is_none_or(|last| last.at.elapsed() >= check.cache())
                })
                .collect()
        };
        due.sort_by_key(|check| check.cache());

        futures::stream::iter(due)
            .for_each_concurrent(CONCURRENT_CHECKS, async |check| {
                let at = Instant::now();
                let root = check.checkout.as_ref().map(|it| it.root.as_path());
                let finding = check.probe.run(host, root).await;
                self.keep(check, Observation { finding, at });
            })
            .await;
    }

    /// What to tell Sacrum now.
    pub(crate) fn report(&self, plan: &Plan) -> EvidenceReport {
        EvidenceReport::new(plan, &self.observations(), Instant::now())
    }

    fn keep(&self, check: &Check, observation: Observation) {
        let mut observations = self.observations();
        let last = observations.get(check).map(|last| &last.finding);

        if last != Some(&observation.finding) {
            tracing::info!(
                kind = ?check.capability.kind,
                name = check.capability.name,
                project_id = ?check.project_id(),
                finding = ?observation.finding,
                "Capability checked"
            );
        }
        observations.insert(check.clone(), observation);
    }

    fn observations(&self) -> MutexGuard<'_, HashMap<Check, Observation>> {
        self.observations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes everything observed so far older.
    #[cfg(test)]
    fn age(&self, by: Duration) {
        for observation in self.observations().values_mut() {
            observation.at -= by;
        }
    }
}

/// The versioned `evidence` object of Sacrum's daemon reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct EvidenceReport {
    version: u8,
    ttl_seconds: u64,
    entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Entry {
    kind: CheckedKind,
    name: String,
    status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    /// Replaces the entry without a project there.
    #[serde(skip_serializing_if = "Option::is_none")]
    project_id: Option<ProjectId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Ready,
    Unavailable,
    Unknown,
}

impl EvidenceReport {
    /// A check without a recent result is reported as unknown. Leaving it out
    /// of a project would make the machine-wide entry count there.
    fn new(plan: &Plan, observations: &HashMap<Check, Observation>, now: Instant) -> Self {
        let mut ttl = MAX_TTL;
        let mut find = |check: &Check| {
            let Some(observation) = observations.get(check) else {
                return Finding::Unknown;
            };
            let age = now.saturating_duration_since(observation.at);
            let remaining = (check.cache() + GRACE).saturating_sub(age);
            if remaining < MIN_TTL {
                return Finding::Unknown;
            }

            ttl = ttl.min(remaining);
            observation.finding.clone()
        };

        let (in_projects, on_machine): (Vec<&Check>, Vec<&Check>) =
            plan.0.iter().partition(|check| check.checkout.is_some());
        let on_machine: BTreeMap<&Capability, Finding> = on_machine
            .into_iter()
            .map(|check| (&check.capability, find(check)))
            .collect();
        let overrides: Vec<(&Check, Finding)> = in_projects
            .into_iter()
            .map(|check| (check, find(check)))
            .filter(|(check, finding)| {
                on_machine
                    .get(&check.capability)
                    .unwrap_or(&Finding::Missing)
                    != finding
            })
            .collect();

        let mut entries: Vec<Entry> =
            on_machine
                .iter()
                .filter(|(_, finding)| **finding != Finding::Missing)
                .map(|(capability, finding)| Entry::new(capability, finding, None))
                .chain(overrides.iter().map(|(check, finding)| {
                    Entry::new(&check.capability, finding, check.project_id())
                }))
                .collect();
        limit(&mut entries);

        Self {
            version: EVIDENCE_VERSION,
            ttl_seconds: ttl.as_secs(),
            entries,
        }
    }

    /// A message of its own. Sacrum refuses a whole message because of one
    /// entry, which must not cost the daemon its liveness or resources.
    pub(crate) fn payload(&self) -> serde_json::Value {
        serde_json::json!({ "evidence": self })
    }
}

impl Entry {
    fn new(capability: &Capability, finding: &Finding, project_id: Option<ProjectId>) -> Self {
        let (status, version) = match finding {
            Finding::Ready(version) => (Status::Ready, version.clone()),
            Finding::Unavailable | Finding::Missing => (Status::Unavailable, None),
            Finding::Unknown => (Status::Unknown, None),
        };
        Self {
            kind: capability.kind,
            name: capability.name.clone(),
            status,
            version,
            project_id,
        }
    }
}

/// Gives up whole capabilities, those with the most entries first. Without only
/// some of its entries, a capability would look ready where it is not.
fn limit(entries: &mut Vec<Entry>) {
    while entries.len() > MAX_ENTRIES {
        let mut counts: BTreeMap<(CheckedKind, &str), usize> = BTreeMap::new();
        for entry in &*entries {
            *counts.entry((entry.kind, &entry.name)).or_default() += 1;
        }
        let Some(((kind, name), _)) = counts.into_iter().max_by_key(|(_, count)| *count) else {
            return;
        };

        let name = name.to_owned();
        tracing::warn!(?kind, name, "Too many observations; not reporting this one");
        entries.retain(|entry| (entry.kind, &entry.name) != (kind, &name));
    }
}

#[cfg(all(test, unix))]
mod tests;
