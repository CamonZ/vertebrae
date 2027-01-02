//! Keeps the discovered checkouts current and advertises them to Sacrum.
//!
//! Sacrum opens an inventory for each connection. Every round then asks for the
//! account's projects, looks through the roots, and sends what came of it. It
//! only says what is here: what may run here stays the owner's decision.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use ractor::ActorRef;
use tokio::time::Instant;
use vertebrae_project_registry::{Discovery, ProjectRegistry, RegistryError, Unmatched};
use vertebrae_sacrum_client::{DeclaredRepository, GraphqlClient, ProjectOrigin};

use super::projects::{checkouts_by_project, project_client, reconcile_projects, sync_projects};
use super::{ConnectionPhase, DaemonEvent, DaemonMessage, DaemonState};
use crate::checkouts::Observation;
use crate::config::load_projects;
use crate::discovery::{
    INVENTORY_EVENT, Inventory, MAX_DIRECTORIES, OPEN_EVENT, Opened, parse_opened, scan,
};
use crate::phoenix::PhoenixMessage;
use crate::repositories::{ObservedRepository, is_folder, observe_declared};

/// How long after a round the next one starts, with the first heartbeat then.
const ROUND_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct CheckoutDiscovery {
    session: Session,
    /// Whether a round is under way, also one of an earlier connection. Another
    /// has to wait, so that a file system that hangs holds up only this.
    running: bool,
    /// When the last round of this connection started, unless it is to be
    /// repeated at once.
    started: Option<Instant>,
    /// What was logged last, to log only changes.
    unmatched: Vec<Unmatched>,
    /// The same for declared repositories, by ID.
    repositories: BTreeMap<String, Observation>,
    /// By project, which repository in its folder is the project's own.
    folder_origins: BTreeMap<String, String>,
}

impl CheckoutDiscovery {
    /// The origin of the repository that stands for a project whose checkout
    /// is a folder around several.
    pub(super) fn folder_origin(&self, project_id: &str) -> Option<&str> {
        self.folder_origins.get(project_id).map(String::as_str)
    }
}

/// The inventory of the current connection.
#[derive(Debug, Default)]
enum Session {
    #[default]
    Closed,
    Opening {
        msg_ref: String,
    },
    Open {
        generation: String,
        sequence: u32,
        takes_repositories: bool,
        /// The snapshots without an answer.
        sent: HashSet<String>,
    },
    /// This Sacrum takes no inventory from this daemon.
    Refused,
}

/// What a round came to.
#[derive(Debug)]
pub struct Round {
    /// The inventory it was started for.
    generation: String,
    result: Result<Option<Found>, String>,
}

#[derive(Debug)]
struct Found {
    inventory: Inventory,
    changed: bool,
    unmatched: Vec<Unmatched>,
    folder_origins: BTreeMap<String, String>,
}

/// A new connection has no inventory yet.
pub(super) fn reset(state: &mut DaemonState) {
    state.discovery.session = Session::Closed;
    state.discovery.started = None;
}

/// Open the inventory, or start a round if one is due.
pub(super) async fn advance(
    myself: &ActorRef<DaemonMessage>,
    state: &mut DaemonState,
) -> Option<DaemonEvent> {
    state.config.registry.as_ref()?;

    match &state.discovery.session {
        Session::Closed | Session::Opening { .. } => {
            let opening = state
                .socket
                .send_daemon_event(OPEN_EVENT, serde_json::json!({}))
                .await;
            match opening {
                Ok(msg_ref) => state.discovery.session = Session::Opening { msg_ref },
                Err(error) => {
                    tracing::warn!(%error, "Checkout inventory not opened; reconnecting");
                    return Some(DaemonEvent::ConnectionLost);
                }
            }
        }
        Session::Open { .. } => start_round(myself, state),
        Session::Refused => {}
    }
    None
}

fn start_round(myself: &ActorRef<DaemonMessage>, state: &mut DaemonState) {
    let Some(registry) = state.config.registry.clone() else {
        return;
    };
    let Session::Open {
        generation,
        takes_repositories,
        ..
    } = &state.discovery.session
    else {
        return;
    };
    let is_due = state
        .discovery
        .started
        .is_none_or(|started| started.elapsed() >= ROUND_INTERVAL);
    if state.discovery.running || !is_due {
        return;
    }

    let (generation, takes_repositories) = (generation.clone(), *takes_repositories);
    state.discovery.running = true;
    state.discovery.started = Some(Instant::now());

    // The projects of the account, so none of them is named.
    let account = project_client("", state);
    let supervisor = myself.clone();
    tokio::spawn(async move {
        let result = match ask(&account, takes_repositories).await {
            Ok((authorized, declared)) => {
                tokio::task::spawn_blocking(move || look(&registry, &authorized, declared))
                    .await
                    .map_err(|error| error.to_string())
                    .flatten()
            }
            Err(error) => Err(error),
        };
        let _ = supervisor.cast(DaemonMessage::CheckoutsDiscovered(Round {
            generation,
            result,
        }));
    });
}

/// The projects of the account, and the repositories declared in them unless
/// this Sacrum takes none.
async fn ask(
    account: &GraphqlClient,
    takes_repositories: bool,
) -> Result<(Vec<ProjectOrigin>, Option<Vec<DeclaredRepository>>), String> {
    let authorized = async {
        let projects = account.list_project_origins().await;
        projects.map_err(|error| error.to_string())
    };
    let declared = async {
        if !takes_repositories {
            return Ok(None);
        }
        let repositories = account.list_declared_repositories().await;
        repositories.map(Some).map_err(|error| error.to_string())
    };
    tokio::try_join!(authorized, declared)
}

/// `None` if the roots changed meanwhile.
fn look(
    registry: &ProjectRegistry,
    authorized: &[ProjectOrigin],
    declared: Option<Vec<DeclaredRepository>>,
) -> Result<Option<Found>, String> {
    let failed = |error: RegistryError| error.to_string();
    let discovered = registry.checkouts().map_err(failed)?.discovered;
    let known = discovered
        .into_values()
        .map(|checkout| PathBuf::from(checkout.path))
        .collect();
    let scan = scan(registry.roots().map_err(failed)?, known, MAX_DIRECTORIES);

    let (changed, unmatched) = match registry.associate(authorized, &scan).map_err(failed)? {
        Discovery::Decided { changed, unmatched } => (changed, unmatched),
        Discovery::RootsChanged => return Ok(None),
    };

    // A project of another account may be registered here too.
    let served = checkouts_by_project(load_projects(registry).map_err(|error| error.to_string())?);
    let project_ids = authorized
        .iter()
        .map(|project| &project.id)
        .filter(|id| served.get(*id).is_some_and(|checkout| checkout.is_dir()))
        .cloned()
        .collect();
    let folder_origins = authorized
        .iter()
        .filter(|project| served.get(&project.id).is_some_and(|path| is_folder(path)))
        .filter_map(|project| Some((project.id.clone(), project.origin.clone()?)))
        .collect();
    let (repositories, saw_all) = declared
        .map(|declared| observe_declared(declared, &served))
        .unzip();

    Ok(Some(Found {
        inventory: Inventory {
            project_ids,
            repositories,
            complete: scan.complete && saw_all.unwrap_or(true),
        },
        changed,
        unmatched,
        folder_origins,
    }))
}

/// Serve what a round discovered, and advertise it.
pub(super) async fn finish_round(
    round: Round,
    myself: &ActorRef<DaemonMessage>,
    state: &mut DaemonState,
) -> Option<DaemonEvent> {
    state.discovery.running = false;
    let found = match round.result {
        Ok(Some(found)) => Some(found),
        Ok(None) => {
            state.discovery.started = None;
            None
        }
        Err(error) => {
            tracing::warn!(error, "Checkouts not discovered; keeping the current ones");
            None
        }
    };

    let has_new_checkouts = found.as_ref().is_some_and(|found| found.changed);
    let mut has_changed = has_new_checkouts;
    if let Some(found) = &found {
        log_unmatched(&found.unmatched, state);
        log_repositories(&found.inventory, state);
        if state.discovery.folder_origins != found.folder_origins {
            state
                .discovery
                .folder_origins
                .clone_from(&found.folder_origins);
            has_changed = true;
        }
    }
    if has_new_checkouts {
        sync_projects(myself, state).await;
    }

    // Joining again starts over.
    if state.model.phase != ConnectionPhase::Connected {
        return None;
    }
    // What was seen before this inventory was opened may be over.
    let is_current = matches!(
        &state.discovery.session,
        Session::Open { generation, .. } if *generation == round.generation
    );
    if !is_current {
        start_round(myself, state);
    } else if let Some(found) = &found
        && let Some(lost) = advertise(&found.inventory, state).await
    {
        return Some(lost);
    }

    // Report the checkouts again without waiting for the next heartbeat. The next
    // round finds nothing new, so this also counts for one that is repeated.
    if has_changed {
        return reconcile_projects(myself, state).await;
    }
    None
}

fn log_unmatched(unmatched: &[Unmatched], state: &mut DaemonState) {
    if state.discovery.unmatched == unmatched {
        return;
    }

    for reason in unmatched {
        tracing::warn!(%reason, "Checkout not used; register one with `vtb checkout add`");
    }
    state.discovery.unmatched = unmatched.to_vec();
}

fn log_repositories(inventory: &Inventory, state: &mut DaemonState) {
    let observed = inventory.repositories.iter().flatten();
    let now = observed
        .map(
            |ObservedRepository {
                 declared,
                 observation,
             }| {
                let id = declared.id.to_string();
                if state.discovery.repositories.get(&id) != Some(observation) {
                    let (project_id, name) = (&declared.project_id, &declared.name);
                    match observation {
                        Ok(revision) => {
                            tracing::info!(%project_id, name, revision, "Repository is ready");
                        }
                        Err(reason) => {
                            tracing::warn!(%project_id, name, %reason, "Repository is not ready");
                        }
                    }
                }
                (id, observation.clone())
            },
        )
        .collect();
    state.discovery.repositories = now;
}

async fn advertise(inventory: &Inventory, state: &mut DaemonState) -> Option<DaemonEvent> {
    let Session::Open {
        generation,
        sequence,
        sent,
        ..
    } = &mut state.discovery.session
    else {
        return None;
    };

    for snapshot in inventory.snapshots(generation, *sequence + 1) {
        let sending = state.socket.send_daemon_event(INVENTORY_EVENT, snapshot);
        match sending.await {
            Ok(msg_ref) => {
                *sequence += 1;
                sent.insert(msg_ref);
            }
            Err(error) => {
                tracing::warn!(%error, "Checkout inventory not sent; reconnecting");
                return Some(DaemonEvent::ConnectionLost);
            }
        }
    }
    None
}

/// Whether `msg` answers a request made here, which is then dealt with.
pub(super) fn handle_reply(
    msg: &PhoenixMessage,
    myself: &ActorRef<DaemonMessage>,
    state: &mut DaemonState,
) -> bool {
    let Some(msg_ref) = &msg.msg_ref else {
        return false;
    };
    let accepted = msg.payload["status"] == "ok";
    let response = &msg.payload["response"];
    let reason = &response["reason"];

    match &mut state.discovery.session {
        Session::Opening { msg_ref: opening } if opening == msg_ref => {
            state.discovery.session = if accepted {
                opened(response)
            } else {
                tracing::info!(%reason, "Sacrum takes no checkout inventory; not discovering any");
                Session::Refused
            };
            start_round(myself, state);
            true
        }
        Session::Open { sent, .. } if sent.contains(msg_ref) => {
            sent.remove(msg_ref);
            if accepted {
                return true;
            }
            tracing::warn!(%reason, "Checkout inventory refused");
            if reason == "stale_report" {
                state.discovery.session = Session::Closed;
            }
            // The next heartbeat asks again which projects there are.
            state.discovery.started = None;
            true
        }
        Session::Closed | Session::Opening { .. } | Session::Open { .. } | Session::Refused => {
            false
        }
    }
}

fn opened(response: &serde_json::Value) -> Session {
    match parse_opened(response) {
        Ok(Opened {
            generation,
            sequence,
            takes_repositories,
        }) => Session::Open {
            generation,
            sequence,
            takes_repositories,
            sent: HashSet::new(),
        },
        Err(error) => {
            tracing::warn!(%error, "Checkout inventory not understood");
            Session::Refused
        }
    }
}
