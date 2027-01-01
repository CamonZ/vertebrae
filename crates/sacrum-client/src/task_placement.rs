//! Where tasks are asked to run, where they are, and what stands in the way.
//!
//! Sacrum decides where a run goes. [`TaskPlacement`] applies the same rules to
//! what the locations last reported, so that a task which cannot start is seen
//! before it is run. Free capacity is only known to Sacrum, so a
//! [`PlacementExplanation`] adds Sacrum's own decision about each location.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use futures::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;
use vertebrae_core::{TaskId, TaskKey};

use crate::GraphqlClient;
use crate::capabilities::{CapabilityReport, normalize_name};
use crate::client::with_fragments;
use crate::daemon_service::{
    DaemonServiceError, DaemonStatus, DaemonTransport, lacks_field, map_client_error,
};
use crate::error::SacrumClientError;
use crate::project_locations::{Availability, DaemonRow, MembershipRow};
use crate::queries::task_placement::{PLACE_TASK, PLACEMENT_HOSTS, TASK_PLACEMENT_FIELDS};

/// How many tasks of one bulk change are sent at a time.
const CONCURRENT_CHANGES: usize = 8;

/// Where the owner wants a task to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum RequestedPlacement {
    /// Sacrum picks an eligible location when a run starts.
    Automatic,
    /// Only this location will do; the task waits for it if need be.
    Pinned { location_id: Uuid },
}

/// Why a task cannot start at a location now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum Obstacle {
    Offline,
    /// The task's project is not enabled there.
    ProjectDisabled,
    /// The location has not reported a usable checkout lately.
    CheckoutNotReady,
    /// The location takes no new work.
    Draining,
    MissingCapability {
        requirement: String,
    },
    /// The location reports that something it offers is broken.
    Degraded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocationCandidate {
    /// None for a daemon that was never bound to a location. Tasks cannot be
    /// pinned to it.
    pub location_id: Option<Uuid>,
    pub name: String,
    /// Whether the task may go here at all. A pin or an assigned workspace
    /// rules out every other location, and a project that works with locations
    /// rules out daemons without one.
    pub considered: bool,
    /// Empty when the task could start here.
    pub obstacles: Vec<Obstacle>,
}

/// The location that holds a task's workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ResolvedPlacement {
    pub daemon_id: Uuid,
    /// None when the daemon is gone or was never bound to a location.
    pub location_id: Option<Uuid>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct TaskPlacement {
    pub task_id: TaskId,
    pub key: Option<TaskKey>,
    pub title: String,
    pub requested: RequestedPlacement,
    /// None until a run assigns the task to a location.
    pub resolved: Option<ResolvedPlacement>,
    /// Can be set without a resolved location.
    pub worktree_path: Option<String>,
    pub requirements: Vec<String>,
    /// Whether the project makes Sacrum check requirements at all.
    pub requirements_enforced: bool,
    /// Placement cannot change during a run.
    pub has_active_run: bool,
    pub candidates: Vec<LocationCandidate>,
}

/// What to change about where tasks run. Whatever is `None` stays as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PlacementChange {
    pub requested: Option<RequestedPlacement>,
    /// Replaces all requirements of each task.
    pub requirements: Option<Vec<String>>,
    /// Forget the current location and worktree path, so that the task can
    /// move. Its files stay where they are. Without this, Sacrum refuses to
    /// move a task away from its workspace. A task pinned to where it already
    /// is keeps its workspace.
    pub release_workspace: bool,
}

/// Why Sacrum left a task as it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum PlacementRefusal {
    ActiveRun,
    /// The task has a workspace elsewhere that must be released first.
    WorkspaceElsewhere,
    LocationUnavailable,
    Other {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum PlacementOutcome {
    Saved,
    Refused {
        reason: PlacementRefusal,
    },
    /// The request never reached Sacrum.
    NotSent,
    /// No answer came back, so the change may or may not be saved.
    Unconfirmed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PlacementResult {
    pub task_id: TaskId,
    pub outcome: PlacementOutcome,
}

#[derive(Deserialize)]
struct HostRow {
    #[serde(flatten)]
    daemon: DaemonRow,
    os: Option<String>,
    health: Option<String>,
    capabilities: Option<HostCapabilities>,
}

#[derive(Deserialize)]
struct HostCapabilities {
    #[serde(default)]
    draining: bool,
    #[serde(flatten)]
    report: CapabilityReport,
}

#[derive(Deserialize)]
struct TaskRow {
    id: TaskId,
    key: Option<TaskKey>,
    title: String,
    pinned_location_id: Option<Uuid>,
    placement_requirements: Option<Vec<String>>,
    workspace: Option<WorkspaceRow>,
    run_controls: Option<RunControlsRow>,
    current_step: Option<StepRow>,
    project: ProjectRow,
}

#[derive(Deserialize)]
struct WorkspaceRow {
    daemon_id: Option<Uuid>,
    worktree_path: Option<String>,
}

#[derive(Deserialize)]
struct RunControlsRow {
    active_run: Option<Value>,
}

#[derive(Deserialize)]
struct StepRow {
    config: Option<Value>,
}

#[derive(Deserialize)]
struct ProjectRow {
    require_locations: bool,
    require_capabilities: bool,
    locations: Vec<MembershipRow>,
}

impl ProjectRow {
    fn works_with_locations(&self) -> bool {
        self.require_locations || self.require_capabilities
    }
}

impl StepRow {
    fn provider(&self) -> Option<String> {
        let config = self.config.as_ref()?;
        let provider = config
            .get("provider")
            .or_else(|| config.get("agent_config")?.get("provider"))?
            .as_str()?
            .trim();
        (!provider.is_empty()).then(|| provider.to_lowercase())
    }
}

impl HostRow {
    /// An offline location reports nothing, so that is all there is to say
    /// about its machine.
    fn obstacles(&self, project: &ProjectRow, requirements: &[String]) -> Vec<Obstacle> {
        let online = self.daemon.is_online();
        let mut obstacles = Vec::new();
        if !online {
            obstacles.push(Obstacle::Offline);
        }

        if project.works_with_locations() {
            let membership = project
                .locations
                .iter()
                .find(|row| row.enabled && Some(row.location_id) == self.daemon.location_id);
            match membership.map(|row| self.daemon.availability(row)) {
                None => obstacles.push(Obstacle::ProjectDisabled),
                Some(Availability::Provisioning | Availability::Failed) => {
                    obstacles.push(Obstacle::CheckoutNotReady);
                }
                Some(Availability::Ready | Availability::Requested | Availability::Offline) => {}
            }
        }

        if project.require_capabilities && online {
            obstacles.extend(self.capability_obstacles(requirements));
        }
        obstacles
    }

    fn capability_obstacles(&self, requirements: &[String]) -> Vec<Obstacle> {
        let (Some(os), Some(capabilities)) = (&self.os, &self.capabilities) else {
            return vec![Obstacle::Degraded];
        };

        let mut obstacles = Vec::new();
        if capabilities.draining {
            obstacles.push(Obstacle::Draining);
        }
        obstacles.extend(
            requirements
                .iter()
                .filter(|requirement| !capabilities.report.satisfies(requirement, os))
                .map(|requirement| Obstacle::MissingCapability {
                    requirement: requirement.clone(),
                }),
        );
        if self.health.as_deref() != Some("healthy") {
            obstacles.push(Obstacle::Degraded);
        }
        obstacles
    }
}

impl TaskRow {
    fn placement(self, hosts: &[HostRow]) -> TaskPlacement {
        let (assigned_to, worktree_path) = match self.workspace {
            Some(workspace) => (workspace.daemon_id, workspace.worktree_path),
            None => (None, None),
        };
        let requirements = self.placement_requirements.unwrap_or_default();

        let step_provider = self.current_step.as_ref().and_then(StepRow::provider);
        let mut needed = requirements.clone();
        needed.extend(step_provider.map(|provider| format!("provider:{provider}")));

        let candidates = hosts
            .iter()
            .filter(|host| host.daemon.status == DaemonStatus::Active)
            .map(|host| {
                let location_id = host.daemon.location_id;
                let pin_allows =
                    self.pinned_location_id.is_none() || self.pinned_location_id == location_id;
                let workspace_allows = assigned_to.is_none_or(|id| id == host.daemon.id);
                let project_allows = location_id.is_some() || !self.project.works_with_locations();
                LocationCandidate {
                    location_id,
                    name: host.daemon.display_name.clone(),
                    considered: pin_allows && workspace_allows && project_allows,
                    obstacles: host.obstacles(&self.project, &needed),
                }
            })
            .collect();

        let resolved = assigned_to.map(|daemon_id| {
            let host = hosts.iter().find(|host| host.daemon.id == daemon_id);
            ResolvedPlacement {
                daemon_id,
                location_id: host.and_then(|host| host.daemon.location_id),
                name: host.map(|host| host.daemon.display_name.clone()),
            }
        });

        TaskPlacement {
            task_id: self.id,
            key: self.key,
            title: self.title,
            requested: match self.pinned_location_id {
                Some(location_id) => RequestedPlacement::Pinned { location_id },
                None => RequestedPlacement::Automatic,
            },
            resolved,
            worktree_path,
            requirements,
            requirements_enforced: self.project.require_capabilities,
            has_active_run: self
                .run_controls
                .is_some_and(|controls| controls.active_run.is_some()),
            candidates,
        }
    }
}

impl TaskPlacement {
    /// The locations where the task could start now.
    pub fn eligible(&self) -> impl Iterator<Item = &LocationCandidate> {
        self.candidates
            .iter()
            .filter(|candidate| candidate.considered && candidate.obstacles.is_empty())
    }
}

impl PlacementChange {
    fn variables(&self) -> Result<Map<String, Value>, DaemonServiceError> {
        let mut variables = Map::new();
        if let Some(requested) = self.requested {
            let pin = match requested {
                RequestedPlacement::Automatic => None,
                RequestedPlacement::Pinned { location_id } => Some(location_id),
            };
            variables.insert("pinned_location_id".into(), json!(pin));
        }
        if let Some(requirements) = &self.requirements {
            let requirements = normalize_requirements(requirements)?;
            variables.insert("placement_requirements".into(), json!(requirements));
        }
        Ok(variables)
    }

    /// Only Sacrum knows for sure whether a pin moves a task, so it is asked
    /// to keep the workspace first.
    fn releases_only_to_move(&self) -> bool {
        self.release_workspace && matches!(self.requested, Some(RequestedPlacement::Pinned { .. }))
    }
}

fn normalize_requirements(requirements: &[String]) -> Result<Vec<String>, DaemonServiceError> {
    let mut normalized: Vec<String> = Vec::with_capacity(requirements.len());
    for requirement in requirements {
        let requirement = normalize_name(requirement);
        if requirement.is_empty() {
            return Err(DaemonServiceError::InvalidInput {
                field: "placement requirement",
                message: "must not be blank".into(),
            });
        }
        if !normalized.contains(&requirement) {
            normalized.push(requirement);
        }
    }
    Ok(normalized)
}

impl PlacementOutcome {
    fn from_error(error: SacrumClientError) -> Self {
        if let SacrumClientError::GraphqlError { items, .. } = &error
            && let Some(reason) = items.iter().find_map(|item| known_refusal(&item.message))
        {
            return Self::Refused { reason };
        }

        let error = map_client_error(error, DaemonTransport::Write);
        if matches!(error, DaemonServiceError::AmbiguousTransport(_)) {
            return Self::Unconfirmed;
        }
        if matches!(
            error,
            DaemonServiceError::Unavailable(SacrumClientError::HttpError(_))
        ) {
            return Self::NotSent;
        }
        Self::Refused {
            reason: PlacementRefusal::Other {
                message: error.to_string(),
            },
        }
    }
}

fn known_refusal(message: &str) -> Option<PlacementRefusal> {
    match message {
        "workspace_locked" => Some(PlacementRefusal::ActiveRun),
        "worktree_decision_required" | "legacy_worktree_decision_required" => {
            Some(PlacementRefusal::WorkspaceElsewhere)
        }
        "daemon_not_found" => Some(PlacementRefusal::LocationUnavailable),
        _ => None,
    }
}

impl GraphqlClient {
    /// The placement of each task, in the order asked for.
    pub async fn task_placements(
        &self,
        ids: &[TaskId],
    ) -> Result<Vec<TaskPlacement>, DaemonServiceError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let mut response = self
            .read_tasks(ids, &[TASK_PLACEMENT_FIELDS], |index| {
                format!("task{index}: task(id: $id{index}) {{ ...TaskPlacementFields }}")
            })
            .await?;

        let hosts: Vec<HostRow> = take(&mut response, "daemons")?;
        (0..ids.len())
            .map(|index| {
                let task: TaskRow = take(&mut response, &format!("task{index}"))?;
                Ok(task.placement(&hosts))
            })
            .collect()
    }

    /// The hosts and the root fields that `roots_of` asks for about each task, in
    /// one response. `$id<index>` is the ID of a task.
    async fn read_tasks(
        &self,
        ids: &[TaskId],
        fragments: &[&str],
        roots_of: impl Fn(usize) -> String,
    ) -> Result<HashMap<String, Value>, DaemonServiceError> {
        let mut parameters = String::new();
        let mut roots = String::new();
        let mut variables = Map::new();
        for (index, id) in ids.iter().enumerate() {
            let _ = write!(parameters, "$id{index}: Uuid4! ");
            roots.push_str(&roots_of(index));
            roots.push(' ');
            variables.insert(format!("id{index}"), json!(id));
        }
        let query = with_fragments(
            &format!("query TaskPlacements({parameters}) {{ {PLACEMENT_HOSTS} {roots} }}"),
            fragments,
        );

        self.execute_compound(&query, Value::Object(variables))
            .await
            .map_err(|error| {
                let predates_placement = [
                    "location_id",
                    "pinned_location_id",
                    "locations",
                    "placement_decisions",
                    "availability",
                ]
                .into_iter()
                .any(|field| lacks_field(&error, field));
                if predates_placement {
                    DaemonServiceError::LocationsUnsupported
                } else {
                    map_client_error(error, DaemonTransport::Read)
                }
            })
    }

    /// Apply one change to each task on its own, so that a refusal for one
    /// leaves the others changed. Every task has exactly one result.
    pub async fn place_tasks(
        &self,
        ids: &[TaskId],
        change: &PlacementChange,
    ) -> Result<Vec<PlacementResult>, DaemonServiceError> {
        let variables = change.variables()?;
        let mut seen = HashSet::new();
        let distinct = ids.iter().copied().filter(|id| seen.insert(*id));

        let results = stream::iter(distinct)
            .map(|task_id| {
                let mut variables = variables.clone();
                variables.insert("id".into(), json!(task_id));
                async move {
                    PlacementResult {
                        task_id,
                        outcome: self.place_task(variables, change).await,
                    }
                }
            })
            .buffered(CONCURRENT_CHANGES)
            .collect()
            .await;
        Ok(results)
    }

    async fn place_task(
        &self,
        mut variables: Map<String, Value>,
        change: &PlacementChange,
    ) -> PlacementOutcome {
        if change.releases_only_to_move() {
            let kept = self.send_placement(variables.clone()).await;
            let must_release = PlacementOutcome::Refused {
                reason: PlacementRefusal::WorkspaceElsewhere,
            };
            if kept != must_release {
                return kept;
            }
        }

        if change.release_workspace {
            variables.insert("clear_workspace".into(), json!(true));
        }
        self.send_placement(variables).await
    }

    async fn send_placement(&self, variables: Map<String, Value>) -> PlacementOutcome {
        match self
            .execute_void(PLACE_TASK, Value::Object(variables))
            .await
        {
            Ok(()) => PlacementOutcome::Saved,
            Err(error) => PlacementOutcome::from_error(error),
        }
    }
}

fn take<T: serde::de::DeserializeOwned>(
    response: &mut HashMap<String, Value>,
    root: &str,
) -> Result<T, DaemonServiceError> {
    let value = response.remove(root).unwrap_or(Value::Null);
    serde_json::from_value(value)
        .map_err(|error| DaemonServiceError::MalformedResponse(format!("{root}: {error}")))
}

mod explanation;
#[cfg(test)]
mod tests;

pub use explanation::{ExcludedLocation, PlacementDecision, PlacementExplanation, PlacementReason};
