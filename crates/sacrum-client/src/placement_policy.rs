//! What work needs from a machine, as its owner decided, next to what machines
//! last reported about it.
//!
//! Sacrum validates and stores policies. Saving sends nothing that an older
//! Sacrum could accept in part: it refuses the whole request, which ends in
//! [`DaemonServiceError::PlacementPolicyUnsupported`].

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;
use vertebrae_core::{ProjectId, ProjectRepositoryId, TaskId};

use crate::GraphqlClient;
use crate::client::{IdOnly, with_fragments};
use crate::daemon_service::{DaemonServiceError, DaemonTransport, lacks_field, map_client_error};
use crate::error::SacrumClientError;
use crate::project_locations::{CheckoutDiscovery, CheckoutReadiness};
use crate::queries::placement_policy::{
    CAPABILITY_EVIDENCE, CREATE_PROJECT_REPOSITORY, DELETE_PROJECT_REPOSITORY,
    LIST_DECLARED_REPOSITORIES, PLACEMENT_POLICY_FIELDS, PROJECT_PLACEMENT,
    PROJECT_REPOSITORY_FIELDS, SET_PROJECT_ENFORCEMENT, SET_PROJECT_PLACEMENT_POLICY,
    SET_TASK_PLACEMENT_ADDITIONS, TASK_PLACEMENT_POLICY, UPDATE_PROJECT_REPOSITORY,
};

mod notation;

pub(crate) use notation::Version;

/// The policy format that [`PlacementPolicy`] describes.
const POLICY_VERSION: u32 = 1;

/// The fields that came with placement policies. A Sacrum that lacks any of
/// them has none of the contract.
const CONTRACT_FIELDS: [&str; 10] = [
    "repositories",
    "placement_policy",
    "placement_additions",
    "effective_placement_policy",
    "capability_evidence",
    "set_project_placement_policy",
    "set_task_placement_additions",
    "create_project_repository",
    "update_project_repository",
    "delete_project_repository",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum CapabilityKind {
    #[serde(alias = "OS")]
    Os,
    #[serde(alias = "TOOL")]
    Tool,
    #[serde(alias = "SERVICE")]
    Service,
    #[serde(alias = "PROVIDER")]
    Provider,
    #[serde(alias = "HARNESS")]
    Harness,
}

impl CapabilityKind {
    fn graphql_name(self) -> &'static str {
        match self {
            Self::Os => "OS",
            Self::Tool => "TOOL",
            Self::Service => "SERVICE",
            Self::Provider => "PROVIDER",
            Self::Harness => "HARNESS",
        }
    }
}

/// One capability that can meet a requirement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PlacementAlternative {
    pub kind: CapabilityKind,
    pub name: String,
    /// Only tools and services have versions. The minimum is included, and
    /// `below_version` is not.
    pub minimum_version: Option<String>,
    pub below_version: Option<String>,
}

/// Met by any one of its alternatives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PlacementRequirement {
    pub any_of: Vec<PlacementAlternative>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ResourceQuantity {
    /// `cpu_cores`, `memory_mib`, `disk_mib` or `accelerator:<name>`.
    pub name: String,
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub amount: u64,
}

/// What a machine must have, all of it. Nothing here was observed on one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PlacementPolicy {
    /// Declared repositories that must be checked out.
    pub repository_ids: Vec<ProjectRepositoryId>,
    pub requirements: Vec<PlacementRequirement>,
    pub resources: Vec<ResourceQuantity>,
}

impl PlacementPolicy {
    fn input(&self) -> Value {
        let requirements: Vec<Value> = self
            .requirements
            .iter()
            .map(|requirement| {
                let any_of: Vec<Value> = requirement
                    .any_of
                    .iter()
                    .map(|alternative| {
                        json!({
                            "kind": alternative.kind.graphql_name(),
                            "name": alternative.name,
                            "minimum_version": alternative.minimum_version,
                            "below_version": alternative.below_version,
                        })
                    })
                    .collect();
                json!({ "any_of": any_of })
            })
            .collect();

        json!({
            "version": POLICY_VERSION,
            "repository_ids": self.repository_ids,
            "requirements": requirements,
            "resources": self.resources,
        })
    }
}

/// What a location last reported about one declared repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct RepositoryObservation {
    pub location_id: Uuid,
    pub discovery: CheckoutDiscovery,
    pub readiness: CheckoutReadiness,
    pub revision: Option<String>,
    pub reported_at: Option<DateTime<Utc>>,
    /// From then on, the readiness is stale.
    pub expires_at: Option<DateTime<Utc>>,
}

/// A repository that the owner declared as part of a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ProjectRepository {
    pub id: ProjectRepositoryId,
    pub project_id: ProjectId,
    pub name: String,
    /// The Git remote as `host[:port]/path`.
    pub origin: String,
    /// One for each of the account's locations, also those without a report.
    pub locations: Vec<RepositoryObservation>,
}

/// What a location needs to recognize a declared repository.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DeclaredRepository {
    pub id: ProjectRepositoryId,
    pub project_id: ProjectId,
    pub name: String,
    /// The Git remote as `host[:port]/path`.
    pub origin: String,
}

/// What Sacrum insists on before it sends a project's work to a machine. With
/// neither, any connected machine will do. Allowing a location is only
/// permission, and has no effect until one of these is on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Enforcement {
    /// The location must be allowed and have a usable checkout.
    #[serde(alias = "require_locations")]
    pub locations: bool,
    /// The same, and the machine must meet all requirements too.
    #[serde(alias = "require_capabilities")]
    pub capabilities: bool,
}

impl Enforcement {
    pub fn requires_checkout(self) -> bool {
        self.locations || self.capabilities
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ProjectPlacement {
    pub project_id: ProjectId,
    pub enforcement: Enforcement,
    pub repositories: Vec<ProjectRepository>,
    /// What every ticket of the project needs.
    pub policy: Option<PlacementPolicy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct TaskPlacementPolicy {
    /// What the ticket needs beyond its project's policy.
    pub additions: Option<PlacementPolicy>,
    /// Both together, as Sacrum combines them.
    pub effective: Option<PlacementPolicy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum RepositoryChange {
    Declare {
        project_id: ProjectId,
        name: String,
        origin: String,
    },
    /// Whatever is None stays as it is. A new origin discards what machines
    /// reported for the old one.
    Update {
        id: ProjectRepositoryId,
        name: Option<String>,
        origin: Option<String>,
    },
    /// Refused while a policy requires the repository.
    Remove { id: ProjectRepositoryId },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum EvidenceStatus {
    /// A check confirmed that it works, not only that it is installed.
    #[serde(alias = "READY")]
    Ready,
    /// A check found it missing or broken.
    #[serde(alias = "UNAVAILABLE")]
    Unavailable,
    /// The machine could not decide.
    #[serde(alias = "UNKNOWN")]
    Unknown,
    /// The report expired.
    #[serde(alias = "STALE")]
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ObservedCapability {
    pub kind: CapabilityKind,
    pub name: String,
    pub status: EvidenceStatus,
    pub version: Option<String>,
    /// Set when this only holds inside one project, where it replaces the
    /// machine-wide observation.
    pub project_id: Option<ProjectId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct CapabilityEvidence {
    pub reported_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub entries: Vec<ObservedCapability>,
}

/// The tools and services that one daemon checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct DaemonEvidence {
    #[serde(alias = "id")]
    pub daemon_id: Uuid,
    pub location_id: Option<Uuid>,
    /// None until the daemon reports some on its current connection.
    #[serde(alias = "capability_evidence")]
    pub evidence: Option<CapabilityEvidence>,
}

/// A policy as Sacrum sent it, whose format may be newer than this client.
#[derive(Deserialize)]
pub(crate) struct StoredPolicy(Value);

impl TryFrom<StoredPolicy> for PlacementPolicy {
    type Error = DaemonServiceError;

    fn try_from(StoredPolicy(stored): StoredPolicy) -> Result<Self, Self::Error> {
        let version = &stored["version"];
        if *version != json!(POLICY_VERSION) {
            return Err(DaemonServiceError::PolicyVersionUnsupported(
                version.to_string(),
            ));
        }

        serde_json::from_value(stored).map_err(|error| {
            DaemonServiceError::MalformedResponse(format!("placement policy: {error}"))
        })
    }
}

pub(crate) fn readable(
    stored: Option<StoredPolicy>,
) -> Result<Option<PlacementPolicy>, DaemonServiceError> {
    stored.map(PlacementPolicy::try_from).transpose()
}

#[derive(Deserialize)]
struct ProjectRow {
    id: ProjectId,
    #[serde(flatten)]
    enforcement: Enforcement,
    repositories: Vec<ProjectRepository>,
    placement_policy: Option<StoredPolicy>,
}

#[derive(Deserialize)]
struct ProjectPolicyRow {
    placement_policy: Option<StoredPolicy>,
}

#[derive(Deserialize)]
struct TaskRow {
    placement_additions: Option<StoredPolicy>,
    effective_placement_policy: Option<StoredPolicy>,
}

impl TryFrom<TaskRow> for TaskPlacementPolicy {
    type Error = DaemonServiceError;

    fn try_from(row: TaskRow) -> Result<Self, Self::Error> {
        Ok(Self {
            additions: readable(row.placement_additions)?,
            effective: readable(row.effective_placement_policy)?,
        })
    }
}

pub(crate) fn contract_error(
    error: SacrumClientError,
    transport: DaemonTransport,
) -> DaemonServiceError {
    if CONTRACT_FIELDS
        .iter()
        .any(|field| lacks_field(&error, field))
    {
        return DaemonServiceError::PlacementPolicyUnsupported;
    }

    let error = map_client_error(error, transport);
    let DaemonServiceError::InvalidName(message) = error else {
        return error;
    };
    // The only names sent from here are those of repositories.
    DaemonServiceError::InvalidInput {
        field: "repository name",
        message,
    }
}

impl GraphqlClient {
    /// The repositories and the default policy of a project.
    pub async fn project_placement(
        &self,
        project_id: ProjectId,
    ) -> Result<ProjectPlacement, DaemonServiceError> {
        let query = with_fragments(
            PROJECT_PLACEMENT,
            &[PLACEMENT_POLICY_FIELDS, PROJECT_REPOSITORY_FIELDS],
        );
        let row: ProjectRow = self
            .execute(&query, json!({ "id": project_id }), "project")
            .await
            .map_err(|error| contract_error(error, DaemonTransport::Read))?;

        Ok(ProjectPlacement {
            project_id: row.id,
            enforcement: row.enforcement,
            repositories: row.repositories,
            policy: readable(row.placement_policy)?,
        })
    }

    /// The declared repositories of all projects of the account.
    pub async fn list_declared_repositories(
        &self,
    ) -> Result<Vec<DeclaredRepository>, DaemonServiceError> {
        #[derive(Deserialize)]
        struct Row {
            repositories: Vec<DeclaredRepository>,
        }

        let projects: Vec<Row> = self
            .execute(LIST_DECLARED_REPOSITORIES, json!({}), "projects")
            .await
            .map_err(|error| contract_error(error, DaemonTransport::Read))?;

        Ok(projects
            .into_iter()
            .flat_map(|project| project.repositories)
            .collect())
    }

    /// Replace a project's default policy; None clears it. Answers with the
    /// policy as Sacrum stored it, which spells names in lower case.
    pub async fn set_project_placement_policy(
        &self,
        project_id: ProjectId,
        policy: Option<&PlacementPolicy>,
    ) -> Result<Option<PlacementPolicy>, DaemonServiceError> {
        let query = with_fragments(SET_PROJECT_PLACEMENT_POLICY, &[PLACEMENT_POLICY_FIELDS]);
        let variables = json!({
            "id": project_id,
            "policy": policy.map(PlacementPolicy::input),
        });
        let row: ProjectPolicyRow = self
            .execute(&query, variables, "set_project_placement_policy")
            .await
            .map_err(|error| contract_error(error, DaemonTransport::Write))?;

        readable(row.placement_policy)
    }

    /// Answers with what Sacrum enforces from now on.
    pub async fn set_project_enforcement(
        &self,
        project_id: ProjectId,
        enforcement: Enforcement,
    ) -> Result<Enforcement, DaemonServiceError> {
        let variables = json!({
            "id": project_id,
            "locations": enforcement.locations,
            "capabilities": enforcement.capabilities,
        });
        self.execute(SET_PROJECT_ENFORCEMENT, variables, "update_project")
            .await
            .map_err(|error| contract_error(error, DaemonTransport::Write))
    }

    pub async fn task_placement_policy(
        &self,
        task_id: TaskId,
    ) -> Result<TaskPlacementPolicy, DaemonServiceError> {
        let query = with_fragments(TASK_PLACEMENT_POLICY, &[PLACEMENT_POLICY_FIELDS]);
        self.execute::<TaskRow>(&query, json!({ "id": task_id }), "task")
            .await
            .map_err(|error| contract_error(error, DaemonTransport::Read))?
            .try_into()
    }

    /// Replace what a ticket needs beyond its project's policy; None clears
    /// it. Sacrum refuses this during a run.
    pub async fn set_task_placement_additions(
        &self,
        task_id: TaskId,
        additions: Option<&PlacementPolicy>,
    ) -> Result<TaskPlacementPolicy, DaemonServiceError> {
        let query = with_fragments(SET_TASK_PLACEMENT_ADDITIONS, &[PLACEMENT_POLICY_FIELDS]);
        let variables = json!({
            "id": task_id,
            "additions": additions.map(PlacementPolicy::input),
        });
        self.execute::<TaskRow>(&query, variables, "set_task_placement_additions")
            .await
            .map_err(|error| contract_error(error, DaemonTransport::Write))?
            .try_into()
    }

    /// Answers with the repository as it is now, or None once it is removed.
    pub async fn change_project_repository(
        &self,
        change: &RepositoryChange,
    ) -> Result<Option<ProjectRepository>, DaemonServiceError> {
        let fields = [PROJECT_REPOSITORY_FIELDS];
        let saved = match change {
            RepositoryChange::Declare {
                project_id,
                name,
                origin,
            } => {
                let query = with_fragments(CREATE_PROJECT_REPOSITORY, &fields);
                let variables = json!({ "project_id": project_id, "name": name, "origin": origin });
                self.execute(&query, variables, "create_project_repository")
                    .await
            }
            RepositoryChange::Update { id, name, origin } => {
                let query = with_fragments(UPDATE_PROJECT_REPOSITORY, &fields);
                let mut variables = json!({ "id": id });
                for (field, value) in [("name", name), ("origin", origin)] {
                    if let Some(value) = value {
                        variables[field] = json!(value);
                    }
                }
                self.execute(&query, variables, "update_project_repository")
                    .await
            }
            RepositoryChange::Remove { id } => self
                .execute::<IdOnly<ProjectRepositoryId>>(
                    DELETE_PROJECT_REPOSITORY,
                    json!({ "id": id }),
                    "delete_project_repository",
                )
                .await
                .map(|_| None),
        };

        saved.map_err(|error| contract_error(error, DaemonTransport::Write))
    }

    /// What each of the account's daemons said about its tools and services.
    pub async fn capability_evidence(&self) -> Result<Vec<DaemonEvidence>, DaemonServiceError> {
        self.execute(CAPABILITY_EVIDENCE, json!({}), "daemons")
            .await
            .map_err(|error| contract_error(error, DaemonTransport::Read))
    }
}

#[cfg(test)]
mod tests;
