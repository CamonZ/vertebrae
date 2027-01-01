//! Which projects are available at which of the account's locations.
//!
//! Sacrum keeps what the owner enabled and the last checkout report of each
//! location. [`Availability`] is what the two mean together. Locations also say
//! which projects they have a checkout of; [`Standing`] is what all of it means
//! for new work.

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;
use vertebrae_core::ProjectId;

use crate::GraphqlClient;
use crate::client::with_fragments;
use crate::daemon_service::{
    DaemonServiceError, DaemonStatus, DaemonTransport, lacks_field, map_client_error,
};
use crate::queries::project_locations::{
    CHECKOUT_FIELDS, LIST_PROJECT_LOCATIONS, SET_PROJECT_LOCATION,
};

/// Sacrum sends no work to a checkout whose last report is older than this.
const REPORT_LIFETIME: TimeDelta = TimeDelta::minutes(5);

/// Where an enabled project stands at one location.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum Availability {
    /// The location has been offline since the project was enabled there.
    Requested,
    /// The location is online and has yet to report its checkout.
    Provisioning,
    Ready,
    /// The location reported before, but is offline now.
    Offline,
    /// The location has no checkout that work can start from.
    Failed,
}

/// What stands between new work of a project and one location, before Sacrum
/// looks at the capacity and capabilities of the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum Standing {
    Available,
    /// The owner blocked the project there.
    Blocked,
    /// The project only runs where the owner allowed it, which finding a
    /// checkout never does.
    NeedsApproval,
    /// The location looked and found no checkout.
    NoCheckout,
    /// The location has a checkout that work cannot start from.
    CheckoutUnusable,
    /// The location has yet to report its checkout, or did so too long ago.
    AwaitingReport,
    Offline,
}

/// An enrolled installation that projects can be enabled at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct EnrolledLocation {
    pub id: Uuid,
    pub daemon_id: Uuid,
    pub name: String,
    pub online: bool,
    /// When Sacrum last heard from the location, resources included.
    pub last_reported_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ProjectAtLocation {
    pub location_id: Uuid,
    pub state: Availability,
    pub reported: Option<ReportedRevision>,
}

/// The commit that a location's last checkout report named, whatever became of
/// the location since, and when Sacrum received it. It says nothing about the
/// location's `state`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ReportedRevision {
    pub revision: String,
    pub at: DateTime<Utc>,
}

/// A project at a location that has a checkout of it or a decision about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ProjectCheckout {
    pub location_id: Uuid,
    pub standing: Standing,
    pub policy: CheckoutPolicy,
    /// When the location last listed the checkout. None while it lists none.
    pub discovered_at: Option<DateTime<Utc>>,
    /// When the location last said whether work can start from the checkout.
    pub reported_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocatedProject {
    pub id: ProjectId,
    pub name: String,
    pub slug: String,
    /// Where the project is enabled. It is disabled everywhere else.
    pub locations: Vec<ProjectAtLocation>,
    /// Whether work only runs where the owner allowed it. Otherwise Sacrum may
    /// send it to any connected location, even a blocked one.
    pub requires_approval: bool,
    pub checkouts: Vec<ProjectCheckout>,
}

/// Every project and location of the account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ProjectLocations {
    pub locations: Vec<EnrolledLocation>,
    pub projects: Vec<LocatedProject>,
}

#[derive(Deserialize)]
struct Snapshot {
    daemons: Vec<DaemonRow>,
    projects: Vec<ProjectRow>,
}

#[derive(Deserialize)]
pub(crate) struct DaemonRow {
    pub(crate) id: Uuid,
    pub(crate) display_name: String,
    pub(crate) status: DaemonStatus,
    pub(crate) location_id: Option<Uuid>,
    connection_status: Option<String>,
    pub(crate) last_seen_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct ProjectRow {
    id: ProjectId,
    name: String,
    slug: String,
    require_locations: bool,
    require_capabilities: bool,
    locations: Vec<MembershipRow>,
    availability: Vec<CheckoutRow>,
}

#[derive(Deserialize)]
struct MembershipRow {
    location_id: Uuid,
    enabled: bool,
    ready: Option<bool>,
    #[serde(default)]
    revision: Option<String>,
    reported_at: Option<DateTime<Utc>>,
}

impl MembershipRow {
    fn reported(&self) -> Option<ReportedRevision> {
        let (revision, at) = self.revision.clone().zip(self.reported_at)?;
        Some(ReportedRevision { revision, at })
    }
}

impl DaemonRow {
    pub(crate) fn is_online(&self) -> bool {
        self.connection_status.as_deref() == Some("online")
    }

    fn availability(&self, membership: &MembershipRow) -> Availability {
        if !self.is_online() {
            return match membership.ready {
                None => Availability::Requested,
                Some(_) => Availability::Offline,
            };
        }

        // Both times are Sacrum's, so the clock of this machine is irrelevant.
        let expired = self
            .last_seen_at
            .zip(membership.reported_at)
            .is_some_and(|(seen, reported)| seen - reported > REPORT_LIFETIME);
        match membership.ready {
            Some(true) if !expired => Availability::Ready,
            Some(false) if !expired => Availability::Failed,
            _ => Availability::Provisioning,
        }
    }
}

impl ProjectRow {
    fn at(self, hosts: &[(Uuid, DaemonRow)]) -> LocatedProject {
        let requires_approval = self.require_locations || self.require_capabilities;
        let membership = |location_id: Uuid| {
            self.locations
                .iter()
                .find(|row| row.enabled && row.location_id == location_id)
        };

        let locations = hosts
            .iter()
            .filter_map(|(location_id, daemon)| {
                let membership = membership(*location_id)?;
                Some(ProjectAtLocation {
                    location_id: *location_id,
                    state: daemon.availability(membership),
                    reported: membership.reported(),
                })
            })
            .collect();
        let checkouts = hosts
            .iter()
            .filter_map(|(location_id, daemon)| {
                let facts = CheckoutRow::find(&self.availability, Some(*location_id))?;
                Some(ProjectCheckout {
                    location_id: *location_id,
                    standing: facts.standing(daemon.is_online(), requires_approval),
                    policy: facts.policy,
                    discovered_at: facts.discovered_at,
                    reported_at: membership(*location_id).and_then(|row| row.reported_at),
                })
            })
            .collect();

        LocatedProject {
            id: self.id,
            name: self.name,
            slug: self.slug,
            locations,
            requires_approval,
            checkouts,
        }
    }
}

impl From<Snapshot> for ProjectLocations {
    fn from(snapshot: Snapshot) -> Self {
        // Sacrum refuses changes at the location of any other daemon.
        let hosts: Vec<(Uuid, DaemonRow)> = snapshot
            .daemons
            .into_iter()
            .filter(|daemon| daemon.status == DaemonStatus::Active)
            .filter_map(|daemon| Some((daemon.location_id?, daemon)))
            .collect();

        let projects = snapshot
            .projects
            .into_iter()
            .map(|project| project.at(&hosts))
            .collect();

        let locations = hosts
            .into_iter()
            .map(|(id, daemon)| EnrolledLocation {
                id,
                daemon_id: daemon.id,
                online: daemon.is_online(),
                last_reported_at: daemon.last_seen_at,
                name: daemon.display_name,
            })
            .collect();

        Self {
            locations,
            projects,
        }
    }
}

impl GraphqlClient {
    pub async fn list_project_locations(&self) -> Result<ProjectLocations, DaemonServiceError> {
        let query = with_fragments(LIST_PROJECT_LOCATIONS, &[CHECKOUT_FIELDS]);
        self.execute_compound::<Snapshot>(&query, json!({}))
            .await
            .map(ProjectLocations::from)
            .map_err(|error| {
                let predates_locations = ["location_id", "locations", "availability"]
                    .into_iter()
                    .any(|field| lacks_field(&error, field));
                if predates_locations {
                    DaemonServiceError::LocationsUnsupported
                } else {
                    map_client_error(error, DaemonTransport::Read)
                }
            })
    }

    /// Enable or disable one project at one location.
    ///
    /// This only changes what Sacrum may send there. No location deletes files
    /// because of it.
    pub async fn set_project_location(
        &self,
        project_id: ProjectId,
        location_id: Uuid,
        enabled: bool,
    ) -> Result<(), DaemonServiceError> {
        let variables = json!({
            "projectId": project_id,
            "locationId": location_id,
            "enabled": enabled,
        });
        self.execute_void(SET_PROJECT_LOCATION, variables)
            .await
            .map_err(|error| {
                if lacks_field(&error, "setProjectLocation") {
                    DaemonServiceError::LocationsUnsupported
                } else {
                    map_client_error(error, DaemonTransport::Write)
                }
            })
    }
}

mod availability;
#[cfg(test)]
mod tests;

pub(crate) use availability::CheckoutRow;
pub use availability::{
    CheckoutDiscovery, CheckoutFacts, CheckoutPolicy, CheckoutReadiness, LocationAvailability,
    ProjectAvailability,
};
