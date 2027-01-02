//! Why Sacrum would or would not place a task at each location, as Sacrum says.

use serde::{Deserialize, Serialize};
use uuid::Uuid;
use vertebrae_core::TaskId;

use super::{HostRow, TaskPlacement, TaskRow, take};
use crate::GraphqlClient;
use crate::daemon_service::DaemonServiceError;
use crate::project_locations::{CheckoutFacts, CheckoutRow};

/// Sacrum's reason for passing over a location.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlacementReason {
    /// The location is not connected.
    DaemonUnavailable,
    CheckoutNotReady,
    /// The location is connected, but its last report is too old to count.
    LocationOffline,
    LocationDraining,
    MissingCapability,
    /// The location cannot launch some steps of the task's workflow.
    MissingExecutionProfile,
    /// The location does not meet the project's or the ticket's policy.
    PlacementPolicyUnmet,
    LocationDegraded,
    /// The location runs as many steps as it may.
    LocationSaturated,
    /// The location has not lately reported the resources that the task needs.
    ResourcesUnknown,
    InsufficientResources,
    /// The location cannot read what a dependency of the task produced.
    DependencyInputsUnavailable,
    /// A reason that this client does not know yet.
    #[serde(untagged)]
    Other(String),
}

/// What a location's last report says against launching a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum LaunchProblem {
    /// The provider is not set up with the harness.
    Missing,
    /// It is set up, but not installed, not configured or signed out.
    Unavailable,
    /// The location could not tell whether the provider is signed in.
    Unknown,
    /// The report is too old to count.
    Stale,
    OperationUnsupported,
    ModelUnsupported,
    /// A problem that this version does not know.
    #[serde(other)]
    Unrecognized,
}

/// A workflow step that a location cannot launch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct BlockingStep {
    /// The placed task, or a child that shares its location.
    pub task_id: TaskId,
    pub workflow_id: Uuid,
    pub workflow_name: Option<String>,
    pub step_id: Uuid,
    pub step_name: Option<String>,
    /// The kind of inference that the step asks for.
    pub operation: String,
    pub harness: Option<String>,
    pub provider: Option<String>,
    /// None when the step leaves the model to the location.
    pub model: Option<String>,
    pub problem: LaunchProblem,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlacementDecision {
    pub daemon_id: Uuid,
    pub location_id: Option<Uuid>,
    /// None when the daemon left the account in the meantime.
    pub name: Option<String>,
    pub online: bool,
    /// None when the location can take the work now.
    pub reason: Option<PlacementReason>,
    /// The requirements or resources that the reason is about.
    pub unmet: Vec<String>,
    /// Empty unless the reason is a missing execution profile.
    pub blocking_steps: Vec<BlockingStep>,
    /// None when no checkout was discovered and the owner decided nothing.
    pub checkout: Option<CheckoutFacts>,
}

/// A location that the task may use, but that Sacrum does not even consider
/// because it has no available checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExcludedLocation {
    pub location_id: Uuid,
    pub name: String,
    pub checkout: Option<CheckoutFacts>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlacementExplanation {
    #[serde(flatten)]
    pub placement: TaskPlacement,
    /// In the order Sacrum tries them. The first without a reason is chosen.
    pub decisions: Vec<PlacementDecision>,
    pub excluded: Vec<ExcludedLocation>,
}

#[derive(Deserialize)]
pub(super) struct DecisionRow {
    pub(super) daemon_id: Uuid,
    location_id: Option<Uuid>,
    pub(super) reason: Option<PlacementReason>,
    pub(super) unmet: Vec<String>,
    #[serde(default)]
    pub(super) blocking_steps: Vec<BlockingStep>,
}

impl DecisionRow {
    fn decision(self, hosts: &[HostRow], checkouts: &[CheckoutRow]) -> PlacementDecision {
        let host = hosts.iter().find(|host| host.daemon.id == self.daemon_id);

        PlacementDecision {
            daemon_id: self.daemon_id,
            location_id: self.location_id,
            name: host.map(|host| host.daemon.display_name.clone()),
            online: host.is_some_and(|host| host.daemon.is_online()),
            reason: self.reason,
            unmet: self.unmet,
            blocking_steps: self.blocking_steps,
            checkout: CheckoutRow::find(checkouts, self.location_id),
        }
    }
}

impl TaskRow {
    fn explanation(self, decisions: Vec<DecisionRow>, hosts: &[HostRow]) -> PlacementExplanation {
        let checkouts = self.project.availability.clone();
        let placement = self.placement(hosts, &decisions);

        let excluded = placement
            .candidates
            .iter()
            .filter(|candidate| candidate.considered)
            .filter_map(|candidate| Some((candidate.location_id?, &candidate.name)))
            .filter(|(id, _)| decisions.iter().all(|row| row.location_id != Some(*id)))
            .map(|(location_id, name)| ExcludedLocation {
                location_id,
                name: name.clone(),
                checkout: CheckoutRow::find(&checkouts, Some(location_id)),
            })
            .collect();
        let decisions = decisions
            .into_iter()
            .map(|row| row.decision(hosts, &checkouts))
            .collect();

        PlacementExplanation {
            placement,
            decisions,
            excluded,
        }
    }
}

impl GraphqlClient {
    /// Sacrum's decision about every location for each task, in the order asked
    /// for. Changes and reserves nothing.
    pub async fn explain_placements(
        &self,
        ids: &[TaskId],
    ) -> Result<Vec<PlacementExplanation>, DaemonServiceError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let mut response = self.read_decided_tasks(ids).await?;

        let hosts: Vec<HostRow> = take(&mut response, "daemons")?;
        (0..ids.len())
            .map(|index| {
                let task: TaskRow = take(&mut response, &format!("task{index}"))?;
                let decisions = take(&mut response, &format!("decisions{index}"))?;
                Ok(task.explanation(decisions, &hosts))
            })
            .collect()
    }
}
