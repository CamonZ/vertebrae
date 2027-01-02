//! What a change of requirements would mean for each machine, before it is
//! saved.
//!
//! Sacrum only decides about what is saved, and only for a ticket. Until then
//! this compares a draft with what the machines last reported, by the rules of
//! Sacrum's `PolicyEvaluation`. Slots and free resources are only known to
//! Sacrum.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;
use vertebrae_core::{ProjectId, TaskId};

use super::{HostRow, LocationCandidate, Obstacle, ProjectRow, TaskRow, take};
use crate::GraphqlClient;
use crate::capabilities::{CapabilityReport, normalize_name};
use crate::client::with_fragments;
use crate::daemon_service::{DaemonServiceError, DaemonStatus, DaemonTransport};
use crate::placement_policy::{
    CapabilityEvidence, CapabilityKind, Enforcement, EvidenceStatus, ObservedCapability,
    PlacementAlternative, PlacementPolicy, ProjectRepository, StoredPolicy, Version,
    contract_error, readable,
};
use crate::project_locations::{CheckoutDiscovery, CheckoutReadiness};
use crate::queries::placement_policy::{
    HOST_EVIDENCE, PLACEMENT_POLICY_FIELDS, PROJECT_REPOSITORY_FIELDS, REQUIREMENTS_FIELDS,
};
use crate::queries::project_locations::CHECKOUT_FIELDS;
use crate::queries::task_placement::{PLACEMENT_HOSTS, TASK_PLACEMENT_FIELDS};

/// Requirements as they would be saved. They replace what was there, and an
/// empty policy clears it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum RequirementsDraft {
    Project {
        project_id: ProjectId,
        enforcement: Enforcement,
        policy: PlacementPolicy,
    },
    /// What one ticket needs beyond its project.
    Task {
        task_id: TaskId,
        additions: PlacementPolicy,
    },
}

/// One machine against a draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct MachinePreview {
    pub daemon_id: Uuid,
    pub name: String,
    pub last_reported_at: Option<DateTime<Utc>>,
    /// Whether work could start here, apart from slots and resources.
    pub eligible: bool,
    /// False when the ticket is pinned or already assigned to another machine.
    pub considered: bool,
    /// What stands in the way besides the requirements.
    pub obstacles: Vec<Obstacle>,
    /// Requirements that the machine reported not to meet.
    pub unmet: Vec<String>,
    /// Requirements about which it has no current report. Sacrum counts them
    /// as unmet.
    pub unreported: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum PreviewWarning {
    /// There are requirements, but Sacrum ignores them.
    NotEnforced,
    /// Work would wait, as no machine is eligible.
    NoEligibleMachine,
    /// These connected machines have not reported everything that is required.
    PartialReports { machines: Vec<String> },
    /// Only Sacrum can compare these, when a ticket is placed.
    ResourcesNotCompared { resources: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct RequirementsPreview {
    /// What Sacrum enforces now.
    pub enforcement_before: Enforcement,
    /// What it would enforce.
    pub enforcement: Enforcement,
    /// Requirements that the draft has and the saved ones do not.
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// For a ticket, what it also needs because its project does.
    pub inherited: Vec<String>,
    pub machines: Vec<MachinePreview>,
    pub warnings: Vec<PreviewWarning>,
}

impl RequirementsPreview {
    pub fn has_changes(&self) -> bool {
        self.enforcement_before != self.enforcement
            || !self.added.is_empty()
            || !self.removed.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct RequirementsSaved {
    /// Why the project's enforcement stayed as it was, although its
    /// requirements are saved.
    pub enforcement_error: Option<String>,
}

/// The project of a draft, as it is saved.
#[derive(Deserialize)]
struct SavedProject {
    id: ProjectId,
    #[serde(flatten)]
    enforcement: Enforcement,
    repositories: Vec<ProjectRepository>,
    placement_policy: Option<StoredPolicy>,
}

#[derive(Deserialize)]
struct SavedTask {
    #[serde(flatten)]
    placement: TaskRow,
    placement_additions: Option<StoredPolicy>,
    requirements: SavedProject,
}

#[derive(Deserialize)]
struct Machine {
    #[serde(flatten)]
    host: HostRow,
    #[serde(rename = "capability_evidence")]
    evidence: Option<CapabilityEvidence>,
}

/// Why a machine does not meet something.
struct Shortfall {
    found: String,
    /// False when the machine may well have it, but did not say so lately.
    reported: bool,
}

impl Shortfall {
    fn reported(found: impl Into<String>) -> Option<Self> {
        Some(Self {
            found: found.into(),
            reported: true,
        })
    }

    fn unreported(found: impl Into<String>) -> Option<Self> {
        Some(Self {
            found: found.into(),
            reported: false,
        })
    }
}

impl Machine {
    fn lacks_repository(&self, repository: &ProjectRepository) -> Option<Shortfall> {
        let observed = repository
            .locations
            .iter()
            .find(|observed| Some(observed.location_id) == self.host.daemon.location_id);
        let Some(observed) = observed else {
            return Shortfall::unreported("unknown");
        };

        match (observed.readiness, observed.discovery) {
            (CheckoutReadiness::Ready, _) => None,
            (_, CheckoutDiscovery::Absent) => Shortfall::reported("absent"),
            (CheckoutReadiness::NotReady, _) => Shortfall::reported("not_ready"),
            (CheckoutReadiness::Stale, _) => Shortfall::unreported("stale"),
            (CheckoutReadiness::Unknown, _) => Shortfall::unreported("unknown"),
        }
    }

    fn lacks_capability(
        &self,
        wanted: &PlacementAlternative,
        project: ProjectId,
    ) -> Option<Shortfall> {
        match wanted.kind {
            CapabilityKind::Os => match self.host.os.as_deref().map(normalize_name) {
                Some(os) if os == wanted.name => None,
                Some(os) => Shortfall::reported(format!("found {os}")),
                None => Shortfall::unreported("unknown"),
            },
            CapabilityKind::Provider => self.lacks_runtime(wanted, |report| &report.providers),
            CapabilityKind::Harness => self.lacks_runtime(wanted, |report| &report.harnesses),
            CapabilityKind::Tool | CapabilityKind::Service => {
                let Some(observed) = self.observed(wanted, project) else {
                    return Shortfall::unreported("not reported");
                };
                match observed.status {
                    EvidenceStatus::Ready => lacks_version(wanted, observed.version.as_deref()),
                    EvidenceStatus::Unavailable => Shortfall::reported("unavailable"),
                    EvidenceStatus::Unknown => Shortfall::unreported("unknown"),
                    EvidenceStatus::Stale => Shortfall::unreported("stale"),
                }
            }
        }
    }

    /// Providers and harnesses are reported as ready or not, without evidence.
    fn lacks_runtime(
        &self,
        wanted: &PlacementAlternative,
        ready: impl Fn(&CapabilityReport) -> &BTreeMap<String, bool>,
    ) -> Option<Shortfall> {
        let Some(capabilities) = &self.host.capabilities else {
            return Shortfall::unreported("unknown");
        };
        if ready(&capabilities.report).get(&wanted.name) == Some(&true) {
            None
        } else {
            Shortfall::reported("missing")
        }
    }

    /// What was observed inside the project replaces the machine-wide report.
    fn observed(
        &self,
        wanted: &PlacementAlternative,
        project: ProjectId,
    ) -> Option<&ObservedCapability> {
        let entries = &self.evidence.as_ref()?.entries;
        let within = |scope: Option<ProjectId>| {
            entries.iter().find(move |entry| {
                entry.project_id == scope && entry.kind == wanted.kind && entry.name == wanted.name
            })
        };
        within(Some(project)).or_else(|| within(None))
    }

    fn preview(
        &self,
        candidate: LocationCandidate,
        policies: &[&PlacementPolicy],
        project: &SavedProject,
        enforcement: Enforcement,
    ) -> MachinePreview {
        let mut unmet = Vec::new();
        let mut unreported = Vec::new();
        let mut note = |need: String, reported: bool| {
            let needs = if reported {
                &mut unmet
            } else {
                &mut unreported
            };
            if !needs.contains(&need) {
                needs.push(need);
            }
        };

        for id in policies.iter().flat_map(|policy| &policy.repository_ids) {
            let declared = project.repositories.iter().find(|each| each.id == *id);
            let Some(repository) = declared else { continue };
            if let Some(shortfall) = self.lacks_repository(repository) {
                let need = format!("repository:{} ({})", repository.name, shortfall.found);
                note(need, shortfall.reported);
            }
        }

        for requirement in policies.iter().flat_map(|policy| &policy.requirements) {
            let shortfalls: Option<Vec<Shortfall>> = requirement
                .any_of
                .iter()
                .map(|wanted| self.lacks_capability(wanted, project.id))
                .collect();
            let Some(shortfalls) = shortfalls else {
                continue;
            };
            let need: Vec<String> = requirement
                .any_of
                .iter()
                .zip(&shortfalls)
                .map(|(wanted, shortfall)| format!("{wanted} ({})", shortfall.found))
                .collect();
            note(
                need.join(" or "),
                shortfalls.iter().all(|shortfall| shortfall.reported),
            );
        }

        let meets_all = unmet.is_empty() && unreported.is_empty();
        MachinePreview {
            daemon_id: self.host.daemon.id,
            name: candidate.name,
            last_reported_at: candidate.last_reported_at,
            eligible: candidate.considered
                && candidate.obstacles.is_empty()
                && (meets_all || !enforcement.capabilities),
            considered: candidate.considered,
            obstacles: candidate.obstacles,
            unmet,
            unreported,
        }
    }
}

fn lacks_version(wanted: &PlacementAlternative, found: Option<&str>) -> Option<Shortfall> {
    let bound = |version: &Option<String>| version.as_deref().and_then(Version::parse);
    let (minimum, below) = (bound(&wanted.minimum_version), bound(&wanted.below_version));
    if minimum.is_none() && below.is_none() {
        return None;
    }

    let Some((text, version)) = found.and_then(|text| Some((text, Version::parse(text)?))) else {
        return Shortfall::unreported("version unknown");
    };
    let in_range = minimum.is_none_or(|minimum| version >= minimum)
        && below.is_none_or(|below| version < below);
    if in_range {
        None
    } else {
        Shortfall::reported(format!("found {text}"))
    }
}

/// Each part of a policy on its own, in the notation of Sacrum's decisions.
fn describe(policy: &PlacementPolicy, repositories: &[ProjectRepository]) -> Vec<String> {
    let required = policy.repository_ids.iter().map(|id| {
        let declared = repositories.iter().find(|each| each.id == *id);
        declared.map_or_else(
            || format!("repository:{id}"),
            |each| format!("repository:{}", each.name),
        )
    });
    required
        .chain(policy.requirements.iter().map(ToString::to_string))
        .chain(policy.resources.iter().map(ToString::to_string))
        .collect()
}

fn without(lines: &[String], others: &[String]) -> Vec<String> {
    lines
        .iter()
        .filter(|line| !others.contains(line))
        .cloned()
        .collect()
}

/// What a draft is compared with, once its own shape no longer matters.
struct Comparison<'a> {
    project: &'a SavedProject,
    enforcement: Enforcement,
    before: PlacementPolicy,
    draft: &'a PlacementPolicy,
    inherited: Option<PlacementPolicy>,
}

impl Comparison<'_> {
    fn preview(
        self,
        machines: &[Machine],
        candidates: Vec<LocationCandidate>,
    ) -> Result<RequirementsPreview, DaemonServiceError> {
        let repositories = &self.project.repositories;
        let declared = |id| repositories.iter().any(|each| each.id == id);
        if !self.draft.repository_ids.iter().all(|id| declared(*id)) {
            return Err(DaemonServiceError::InvalidInput {
                field: "requirement",
                message: "a required repository is no longer declared in the project".into(),
            });
        }

        let inherited = self.inherited.unwrap_or_default();
        let policies = [&inherited, self.draft];
        let machines: Vec<MachinePreview> = machines
            .iter()
            .zip(candidates)
            .map(|(machine, candidate)| {
                machine.preview(candidate, &policies, self.project, self.enforcement)
            })
            .collect();

        let before = describe(&self.before, repositories);
        let after = describe(self.draft, repositories);
        Ok(RequirementsPreview {
            enforcement_before: self.project.enforcement,
            enforcement: self.enforcement,
            added: without(&after, &before),
            removed: without(&before, &after),
            inherited: describe(&inherited, repositories),
            warnings: warnings(self.enforcement, &policies, &machines),
            machines,
        })
    }
}

fn warnings(
    enforcement: Enforcement,
    policies: &[&PlacementPolicy],
    machines: &[MachinePreview],
) -> Vec<PreviewWarning> {
    let mut warnings = Vec::new();
    if !enforcement.capabilities && policies.iter().any(|policy| !policy.is_empty()) {
        warnings.push(PreviewWarning::NotEnforced);
    }
    if !machines.iter().any(|machine| machine.eligible) {
        warnings.push(PreviewWarning::NoEligibleMachine);
    }

    let partial: Vec<String> = machines
        .iter()
        .filter(|machine| machine.considered && !machine.unreported.is_empty())
        .filter(|machine| !machine.obstacles.contains(&Obstacle::Offline))
        .map(|machine| machine.name.clone())
        .collect();
    if !partial.is_empty() {
        warnings.push(PreviewWarning::PartialReports { machines: partial });
    }

    let mut resources: Vec<String> = policies
        .iter()
        .flat_map(|policy| &policy.resources)
        .map(|resource| resource.name.clone())
        .collect();
    resources.sort();
    resources.dedup();
    if enforcement.capabilities && !resources.is_empty() {
        warnings.push(PreviewWarning::ResourcesNotCompared { resources });
    }
    warnings
}

fn machines(response: &mut HashMap<String, Value>) -> Result<Vec<Machine>, DaemonServiceError> {
    let machines: Vec<Machine> = take(response, "daemons")?;
    Ok(machines
        .into_iter()
        .filter(|machine| machine.host.daemon.status == DaemonStatus::Active)
        .collect())
}

impl GraphqlClient {
    /// What saving a draft would change, and which machines could then take the
    /// work. Changes nothing.
    pub async fn preview_requirements(
        &self,
        draft: &RequirementsDraft,
    ) -> Result<RequirementsPreview, DaemonServiceError> {
        match draft {
            RequirementsDraft::Project {
                project_id,
                enforcement,
                policy,
            } => {
                let policy = policy.checked()?;
                self.preview_project(*project_id, *enforcement, &policy)
                    .await
            }
            RequirementsDraft::Task { task_id, additions } => {
                let additions = additions.checked()?;
                self.preview_task(*task_id, &additions).await
            }
        }
    }

    async fn preview_project(
        &self,
        project_id: ProjectId,
        enforcement: Enforcement,
        policy: &PlacementPolicy,
    ) -> Result<RequirementsPreview, DaemonServiceError> {
        let root = "availability: project(id: $id) {
                require_locations
                require_capabilities
                availability { ...CheckoutFields }
            }
            requirements: project(id: $id) { ...RequirementsFields }";
        let mut response = self
            .read_for_preview(root, &[CHECKOUT_FIELDS], json!(project_id))
            .await?;
        let machines = machines(&mut response)?;
        let mut availability: ProjectRow = take(&mut response, "availability")?;
        let mut requirements: SavedProject = take(&mut response, "requirements")?;
        availability.require_locations = enforcement.locations;
        availability.require_capabilities = enforcement.capabilities;

        let candidates = machines
            .iter()
            .map(|Machine { host, .. }| LocationCandidate {
                location_id: host.daemon.location_id,
                name: host.daemon.display_name.clone(),
                considered: host.daemon.location_id.is_some() || !enforcement.requires_checkout(),
                last_reported_at: host.daemon.last_seen_at,
                obstacles: host.expected_obstacles(&availability, &[]),
            })
            .collect();

        let before = readable(requirements.placement_policy.take())?;
        Comparison {
            project: &requirements,
            enforcement,
            before: before.unwrap_or_default(),
            draft: policy,
            inherited: None,
        }
        .preview(&machines, candidates)
    }

    async fn preview_task(
        &self,
        task_id: TaskId,
        additions: &PlacementPolicy,
    ) -> Result<RequirementsPreview, DaemonServiceError> {
        let root = "task(id: $id) {
                ...TaskPlacementFields
                placement_additions { ...PlacementPolicyFields }
                requirements: project { ...RequirementsFields }
            }";
        let fragments = [TASK_PLACEMENT_FIELDS, CHECKOUT_FIELDS];
        let mut response = self
            .read_for_preview(root, &fragments, json!(task_id))
            .await?;
        let machines = machines(&mut response)?;
        let SavedTask {
            placement,
            placement_additions,
            mut requirements,
        } = take(&mut response, "task")?;

        let (hosts, evidence): (Vec<HostRow>, Vec<_>) = machines
            .into_iter()
            .map(|machine| (machine.host, machine.evidence))
            .unzip();
        let candidates = placement.placement(&hosts, &[]).candidates;
        let machines: Vec<Machine> = hosts
            .into_iter()
            .zip(evidence)
            .map(|(host, evidence)| Machine { host, evidence })
            .collect();

        let inherited = readable(requirements.placement_policy.take())?;
        Comparison {
            enforcement: requirements.enforcement,
            project: &requirements,
            before: readable(placement_additions)?.unwrap_or_default(),
            draft: additions,
            inherited,
        }
        .preview(&machines, candidates)
    }

    async fn read_for_preview(
        &self,
        root: &str,
        fragments: &[&str],
        id: Value,
    ) -> Result<HashMap<String, Value>, DaemonServiceError> {
        let fragments = [
            fragments,
            &[
                REQUIREMENTS_FIELDS,
                PLACEMENT_POLICY_FIELDS,
                PROJECT_REPOSITORY_FIELDS,
            ],
        ]
        .concat();
        let query = with_fragments(
            &format!(
                "query PreviewRequirements($id: Uuid4!) \
                 {{ {PLACEMENT_HOSTS} {HOST_EVIDENCE} {root} }}"
            ),
            &fragments,
        );
        self.execute_compound(&query, json!({ "id": id }))
            .await
            .map_err(|error| contract_error(error, DaemonTransport::Read))
    }

    /// Save a draft. Only what differs from the saved state is sent, and no
    /// task is moved: running work keeps its machine.
    pub async fn save_requirements(
        &self,
        draft: &RequirementsDraft,
    ) -> Result<RequirementsSaved, DaemonServiceError> {
        let as_sent = |policy: &PlacementPolicy| -> Result<_, DaemonServiceError> {
            let policy = policy.checked()?;
            Ok((!policy.is_empty()).then_some(policy))
        };
        let mut saved = RequirementsSaved {
            enforcement_error: None,
        };

        match draft {
            RequirementsDraft::Task { task_id, additions } => {
                let additions = as_sent(additions)?;
                self.set_task_placement_additions(*task_id, additions.as_ref())
                    .await?;
            }
            RequirementsDraft::Project {
                project_id,
                enforcement,
                policy,
            } => {
                let policy = as_sent(policy)?;
                let current = self.project_placement(*project_id).await?;

                let policy_changes = current.policy != policy;
                if policy_changes {
                    self.set_project_placement_policy(*project_id, policy.as_ref())
                        .await?;
                }
                if current.enforcement != *enforcement {
                    let enforced = self
                        .set_project_enforcement(*project_id, *enforcement)
                        .await;
                    match enforced {
                        Err(error) if policy_changes => {
                            saved.enforcement_error = Some(error.to_string());
                        }
                        enforced => {
                            enforced?;
                        }
                    }
                }
            }
        }
        Ok(saved)
    }
}

#[cfg(test)]
mod tests;
