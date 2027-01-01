//! Why Sacrum would or would not place a task at each location, as Sacrum says.

use serde::{Deserialize, Serialize};
use uuid::Uuid;
use vertebrae_core::TaskId;

use super::{HostRow, TaskPlacement, TaskRow, take};
use crate::GraphqlClient;
use crate::daemon_service::DaemonServiceError;
use crate::project_locations::{CheckoutFacts, CheckoutRow};
use crate::queries::project_locations::CHECKOUT_FIELDS;
use crate::queries::task_placement::{PLACEMENT_DECISION_FIELDS, TASK_PLACEMENT_FIELDS};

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
    LocationDegraded,
    /// The location runs as many steps as it may.
    LocationSaturated,
    /// The location has not lately reported the resources that the task needs.
    ResourcesUnknown,
    InsufficientResources,
    /// A reason that this client does not know yet.
    #[serde(untagged)]
    Other(String),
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
struct ExplainedTaskRow {
    #[serde(flatten)]
    task: TaskRow,
    checkouts: CheckoutRows,
}

#[derive(Deserialize)]
struct CheckoutRows {
    availability: Vec<CheckoutRow>,
}

#[derive(Deserialize)]
struct DecisionRow {
    daemon_id: Uuid,
    location_id: Option<Uuid>,
    reason: Option<PlacementReason>,
    unmet: Vec<String>,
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
            checkout: CheckoutRow::find(checkouts, self.location_id),
        }
    }
}

impl ExplainedTaskRow {
    fn explanation(self, decisions: Vec<DecisionRow>, hosts: &[HostRow]) -> PlacementExplanation {
        let checkouts = self.checkouts.availability;
        let placement = self.task.placement(hosts);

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

        let fragments = [
            TASK_PLACEMENT_FIELDS,
            CHECKOUT_FIELDS,
            PLACEMENT_DECISION_FIELDS,
        ];
        let mut response = self
            .read_tasks(ids, &fragments, |index| {
                format!(
                    "task{index}: task(id: $id{index}) {{ \
                         ...TaskPlacementFields \
                         checkouts: project {{ availability {{ ...CheckoutFields }} }} \
                     }} \
                     decisions{index}: placement_decisions(task_id: $id{index}) {{ \
                         ...PlacementDecisionFields \
                     }}"
                )
            })
            .await?;

        let hosts: Vec<HostRow> = take(&mut response, "daemons")?;
        (0..ids.len())
            .map(|index| {
                let task: ExplainedTaskRow = take(&mut response, &format!("task{index}"))?;
                let decisions = take(&mut response, &format!("decisions{index}"))?;
                Ok(task.explanation(decisions, &hosts))
            })
            .collect()
    }
}
