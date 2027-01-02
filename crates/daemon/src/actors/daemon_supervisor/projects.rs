//! Which projects this daemon serves, and what it tells Sacrum about them.
//!
//! The project registry decides what is served here and from which
//! checkout; Sacrum decides which projects may be sent here. Neither is changed
//! by the other: a membership without a checkout is reported as not ready, and
//! a project without a membership keeps being served.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use ractor::{Actor, ActorCell, ActorRef};
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};

use super::evidence;
use super::freshness::{self, CheckoutFreshness};
use super::revisions;
use super::{ConnectionPhase, DaemonEvent, DaemonMessage, DaemonState};
use crate::actors::project_supervisor::{ProjectConfig, ProjectMessage, ProjectSupervisor};
use crate::checkouts::{
    MEMBERSHIPS_EVENT, Membership, NotReady, Observation, REPORT_EVENT, observe, parse_memberships,
};
use crate::config::ProjectEntry;
use crate::phoenix::PhoenixMessage;

pub(super) struct LocalProject {
    pub actor: ActorRef<ProjectMessage>,
    /// Where new steps start; `None` while the actor finishes the steps of a
    /// project that is no longer configured.
    pub root: Option<PathBuf>,
    pub freshness: CheckoutFreshness,
}

/// The request for this location's memberships on the current connection.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) enum MembershipFetch {
    #[default]
    Idle,
    Requested {
        msg_ref: String,
    },
    /// This Sacrum has no project locations.
    Unsupported,
}

#[derive(Default)]
pub(super) struct CheckoutObservations {
    /// Projects being observed. Another observation has to wait, so that a
    /// file system that hangs holds up only its own project.
    running: HashSet<String>,
    /// What each project was last found to be, to log only changes.
    last: HashMap<String, Observation>,
}

/// Serve what is configured now, then ask Sacrum which checkouts to report.
pub(super) async fn reconcile_projects(
    myself: &ActorRef<DaemonMessage>,
    state: &mut DaemonState,
) -> Option<DaemonEvent> {
    sync_projects(myself, state).await;
    freshness::observe_all(myself, state);
    if state.memberships == MembershipFetch::Unsupported {
        return None;
    }

    let request = state
        .socket
        .send_daemon_event(MEMBERSHIPS_EVENT, serde_json::json!({}))
        .await;
    match request {
        Ok(msg_ref) => {
            state.memberships = MembershipFetch::Requested { msg_ref };
            None
        }
        Err(error) => {
            tracing::warn!(%error, "Project membership request failed; reconnecting");
            Some(DaemonEvent::ConnectionLost)
        }
    }
}

/// Start, move and retire project actors to match the configuration. When it
/// cannot be read, the projects stay as they are.
pub(super) async fn sync_projects(myself: &ActorRef<DaemonMessage>, state: &mut DaemonState) {
    let load = Arc::clone(&state.config.load_projects);
    let mut configured = match tokio::task::spawn_blocking(move || load()).await {
        Ok(Ok(projects)) => checkouts_by_project(projects),
        Ok(Err(error)) => {
            tracing::warn!(%error, "Projects not reloaded; keeping the current ones");
            return;
        }
        Err(error) => {
            tracing::error!(%error, "Projects not reloaded; keeping the current ones");
            return;
        }
    };

    let checkouts = configured.values().cloned().collect();
    state.config.resources.watch(checkouts);

    for (project_id, project) in &mut state.projects {
        let root = configured.remove(project_id);
        if project.root == root {
            continue;
        }
        tracing::info!(project_id, ?root, "Project configuration changed");
        if let Err(error) = project.actor.cast(ProjectMessage::Configure(root.clone())) {
            tracing::warn!(project_id, %error, "Project is stopping; not reconfigured");
        }
        project.root = root;
        project.freshness.forget();
    }

    for (project_id, root) in configured {
        match start_project(myself, &project_id, &root, state).await {
            Ok(actor) => {
                tracing::info!(
                    root = %root.display(),
                    "Registered daemon project mapping {project_id}"
                );
                let root = Some(root);
                let project = LocalProject {
                    actor,
                    root,
                    freshness: CheckoutFreshness::default(),
                };
                state.projects.insert(project_id, project);
            }
            Err(error) => tracing::error!(project_id, error, "Project not started; will retry"),
        }
    }
}

pub(super) fn checkouts_by_project(projects: Vec<ProjectEntry>) -> BTreeMap<String, PathBuf> {
    let mut checkouts = BTreeMap::new();
    for ProjectEntry {
        slug,
        project_id,
        path,
    } in projects
    {
        let path = PathBuf::from(path);
        let kept = checkouts.entry(project_id).or_insert_with(|| path.clone());
        if *kept != path {
            tracing::warn!(
                slug,
                kept = %kept.display(),
                ignored = %path.display(),
                "Project is configured twice"
            );
        }
    }
    checkouts
}

async fn start_project(
    myself: &ActorRef<DaemonMessage>,
    project_id: &str,
    root: &Path,
    state: &DaemonState,
) -> Result<ActorRef<ProjectMessage>, String> {
    let directory = Path::new(project_id);
    if !matches!(directory.components().next(), Some(Component::Normal(name)) if name == project_id)
    {
        return Err("invalid project id for execution receipts".into());
    }
    let receipt_dir = crate::config::daemon_config_path()
        .map_err(|error| error.to_string())?
        .with_file_name("execution-receipts")
        .join(directory);

    let config = ProjectConfig {
        receipt_dir,
        project_id: project_id.to_string(),
        services: Arc::new(project_client(project_id, state)),
        project_root: root.to_path_buf(),
        capabilities: state.config.capabilities.clone(),
        script_worker: Arc::clone(&state.script_worker),
        harness_startups: Arc::clone(&state.harness_startups),
        resources: Arc::clone(&state.config.resources),
    };
    let name = Some(format!("project-{project_id}"));
    Actor::spawn_linked(name, ProjectSupervisor, config, myself.get_cell())
        .await
        .map(|(actor, _)| actor)
        .map_err(|error| error.to_string())
}

/// Sacrum as this daemon's account sees it, for one project.
pub(super) fn project_client(project_id: &str, state: &DaemonState) -> GraphqlClient {
    let sacrum = SacrumConfig::new(
        state.config.base_url.clone(),
        state.credential.get(),
        project_id.to_string(),
    );
    GraphqlClient::new_with_daemon_credential(
        sacrum,
        &state.config.identity.daemon_id,
        state.credential.clone(),
    )
    .with_daemon_credential_recovery(state.coordinator.clone())
}

/// Drop a stopped actor. If its project is configured, the next sync starts it
/// again.
pub(super) fn forget_project(stopped: &ActorCell, state: &mut DaemonState) {
    state
        .projects
        .retain(|_, project| project.actor.get_id() != stopped.get_id());
}

/// Handle Sacrum's answer to anything but a join.
pub(super) fn handle_reply(
    msg: &PhoenixMessage,
    myself: &ActorRef<DaemonMessage>,
    state: &mut DaemonState,
) {
    let accepted = msg.payload["status"] == "ok";
    let response = &msg.payload["response"];
    let requested = match &state.memberships {
        MembershipFetch::Requested { msg_ref } => msg.msg_ref.as_ref() == Some(msg_ref),
        MembershipFetch::Idle | MembershipFetch::Unsupported => false,
    };

    if !requested {
        // A stale report is made anew from the next list of memberships.
        if !accepted {
            tracing::warn!(reason = %response["reason"], "Sacrum refused a daemon message");
        }
        return;
    }

    state.memberships = MembershipFetch::Idle;
    if accepted {
        match parse_memberships(response) {
            Ok(memberships) => {
                evidence::check(&memberships, myself, state);
                revisions::search(myself, state);
                observe_checkouts(memberships, myself, state);
            }
            Err(error) => tracing::warn!(%error, "Project memberships not understood"),
        }
    } else if response["reason"] == "unsupported_operation" {
        tracing::info!("Sacrum has no project locations; not reporting checkouts");
        state.memberships = MembershipFetch::Unsupported;
    } else {
        tracing::warn!(reason = %response["reason"], "Project memberships refused");
    }
}

fn observe_checkouts(
    memberships: Vec<Membership>,
    myself: &ActorRef<DaemonMessage>,
    state: &mut DaemonState,
) {
    for membership in memberships {
        observe_checkout(membership, myself, state);
    }
}

fn observe_checkout(
    membership: Membership,
    myself: &ActorRef<DaemonMessage>,
    state: &mut DaemonState,
) {
    if !state
        .checkouts
        .running
        .insert(membership.project_id.clone())
    {
        tracing::warn!(
            project_id = membership.project_id,
            "Checkout is still being read"
        );
        return;
    }

    let root = current_root(&membership.project_id, state);
    let origin = state
        .discovery
        .folder_origin(&membership.project_id)
        .map(str::to_owned);
    let supervisor = myself.clone();
    tokio::task::spawn_blocking(move || {
        let observation = root
            .as_deref()
            .map_or(Err(NotReady::NotConfigured), |root| {
                observe(root, origin.as_deref())
            });
        let _ = supervisor.cast(DaemonMessage::CheckoutObserved {
            membership,
            root,
            observation,
        });
    });
}

pub(super) fn current_root(project_id: &str, state: &DaemonState) -> Option<PathBuf> {
    state.projects.get(project_id)?.root.clone()
}

/// Report what was observed at `root`, unless a newer observation has to take
/// its place.
pub(super) async fn report_checkout(
    membership: Membership,
    root: Option<PathBuf>,
    observation: Observation,
    myself: &ActorRef<DaemonMessage>,
    state: &mut DaemonState,
) -> Option<DaemonEvent> {
    let project_id = &membership.project_id;
    state.checkouts.running.remove(project_id);
    // Reconnecting asks for the memberships and observes again.
    if state.model.phase != ConnectionPhase::Connected {
        return None;
    }
    // So does the answer on its way, which cannot know a sequence used now.
    if matches!(state.memberships, MembershipFetch::Requested { .. }) {
        return None;
    }
    if root != current_root(project_id, state) {
        observe_checkout(membership, myself, state);
        return None;
    }

    let report = membership.report(&observation);
    if state.checkouts.last.get(project_id) != Some(&observation) {
        match &observation {
            Ok(revision) => tracing::info!(project_id, revision, "Checkout is ready"),
            Err(reason) => tracing::warn!(project_id, %reason, "Checkout is not ready"),
        }
        state.checkouts.last.insert(project_id.clone(), observation);
    }

    let Some(report) = report else {
        tracing::warn!(
            project_id,
            "Checkout report sequence exhausted; not reporting"
        );
        return None;
    };

    match state.socket.send_daemon_event(REPORT_EVENT, report).await {
        Ok(_) => None,
        Err(error) => {
            tracing::warn!(%error, "Checkout report failed; reconnecting");
            Some(DaemonEvent::ConnectionLost)
        }
    }
}

#[cfg(test)]
mod tests;
