//! What Sacrum knows about a project's checkouts, as Sacrum puts it.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;
use vertebrae_core::ProjectId;

use super::{DaemonRow, Standing};
use crate::GraphqlClient;
use crate::client::with_fragments;
use crate::daemon_service::{
    DaemonServiceError, DaemonStatus, DaemonTransport, lacks_field, map_client_error,
};
use crate::queries::project_locations::{CHECKOUT_FIELDS, PROJECT_AVAILABILITY};

/// Whether the location's inventory lists a checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum CheckoutDiscovery {
    /// No current and complete inventory covers it.
    #[serde(alias = "UNKNOWN")]
    Unknown,
    #[serde(alias = "PRESENT")]
    Present,
    #[serde(alias = "ABSENT")]
    Absent,
}

/// What the owner decided about running the project at the location. Clients
/// read this and the enums around it in lower case from the local server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum CheckoutPolicy {
    #[serde(alias = "UNDECIDED")]
    Undecided,
    #[serde(alias = "ALLOWED")]
    Allowed,
    #[serde(alias = "DENIED")]
    Denied,
}

/// What the location last reported about the state of the checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum CheckoutReadiness {
    /// Nothing was reported, or the location could not decide.
    #[serde(alias = "UNKNOWN")]
    Unknown,
    /// The last report is too old to count.
    #[serde(alias = "STALE")]
    Stale,
    #[serde(alias = "NOT_READY")]
    NotReady,
    #[serde(alias = "READY")]
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutFacts {
    pub discovery: CheckoutDiscovery,
    pub policy: CheckoutPolicy,
    pub readiness: CheckoutReadiness,
    /// Sacrum's conclusion from the other three.
    pub available: bool,
    pub discovered_at: Option<DateTime<Utc>>,
}

impl CheckoutFacts {
    /// What the user can act on comes before the connection, which hides none
    /// of it.
    pub(crate) fn standing(&self, online: bool, requires_approval: bool) -> Standing {
        match (self.policy, self.discovery) {
            (CheckoutPolicy::Denied, _) => Standing::Blocked,
            (_, CheckoutDiscovery::Absent) => Standing::NoCheckout,
            (CheckoutPolicy::Undecided, _) if requires_approval => Standing::NeedsApproval,
            _ if !online => Standing::Offline,
            // Sacrum only asks for reports where the owner allowed the project.
            (CheckoutPolicy::Undecided, _) => Standing::Available,
            (CheckoutPolicy::Allowed, _) => match self.readiness {
                CheckoutReadiness::Ready => Standing::Available,
                CheckoutReadiness::NotReady => Standing::CheckoutUnusable,
                CheckoutReadiness::Unknown | CheckoutReadiness::Stale => Standing::AwaitingReport,
            },
        }
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct CheckoutRow {
    location_id: Uuid,
    #[serde(flatten)]
    facts: CheckoutFacts,
}

impl CheckoutRow {
    pub(crate) fn find(rows: &[Self], location_id: Option<Uuid>) -> Option<CheckoutFacts> {
        rows.iter()
            .find(|row| Some(row.location_id) == location_id)
            .map(|row| row.facts.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LocationAvailability {
    pub id: Uuid,
    pub daemon_id: Uuid,
    pub name: String,
    pub online: bool,
    pub last_seen_at: Option<DateTime<Utc>>,
    /// None when no checkout was discovered and the owner decided nothing.
    pub checkout: Option<CheckoutFacts>,
}

/// Where one project could run, before looking at any task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectAvailability {
    pub id: ProjectId,
    pub name: String,
    pub slug: String,
    /// The Git remote that checkouts are recognized by, without credentials.
    pub origin: Option<String>,
    /// Whether Sacrum only uses locations with an available checkout.
    pub requires_checkout: bool,
    pub locations: Vec<LocationAvailability>,
}

#[derive(Deserialize)]
struct Snapshot {
    daemons: Vec<DaemonRow>,
    projects: Vec<ProjectRow>,
}

#[derive(Deserialize)]
struct ProjectRow {
    id: ProjectId,
    name: String,
    slug: String,
    origin: Option<String>,
    require_locations: bool,
    require_capabilities: bool,
    availability: Vec<CheckoutRow>,
}

impl ProjectRow {
    fn at(self, daemons: &[DaemonRow]) -> ProjectAvailability {
        let locations = daemons
            .iter()
            .filter(|daemon| daemon.status == DaemonStatus::Active)
            .filter_map(|daemon| {
                Some(LocationAvailability {
                    id: daemon.location_id?,
                    daemon_id: daemon.id,
                    name: daemon.display_name.clone(),
                    online: daemon.is_online(),
                    last_seen_at: daemon.last_seen_at,
                    checkout: CheckoutRow::find(&self.availability, daemon.location_id),
                })
            })
            .collect();

        ProjectAvailability {
            id: self.id,
            name: self.name,
            slug: self.slug,
            origin: self.origin,
            requires_checkout: self.require_locations || self.require_capabilities,
            locations,
        }
    }
}

impl GraphqlClient {
    /// Every project of the account with what Sacrum knows about it at each
    /// location. Changes nothing.
    pub async fn project_availability(
        &self,
    ) -> Result<Vec<ProjectAvailability>, DaemonServiceError> {
        let query = with_fragments(PROJECT_AVAILABILITY, &[CHECKOUT_FIELDS]);
        let snapshot: Snapshot =
            self.execute_compound(&query, json!({}))
                .await
                .map_err(|error| {
                    if lacks_field(&error, "availability") {
                        DaemonServiceError::LocationsUnsupported
                    } else {
                        map_client_error(error, DaemonTransport::Read)
                    }
                })?;

        Ok(snapshot
            .projects
            .into_iter()
            .map(|project| project.at(&snapshot.daemons))
            .collect())
    }
}
