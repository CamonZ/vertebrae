//! Keeps the discovered checkouts current and advertises them to Sacrum.
//!
//! Sacrum opens an inventory for each connection. Every round then asks for the
//! account's projects, looks through the roots, and sends what came of it. It
//! only says what is here: what may run here stays the owner's decision.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use ractor::ActorRef;
use tokio::time::Instant;
use vertebrae_project_registry::{Discovery, ProjectRegistry, RegistryError, Unmatched};
use vertebrae_sacrum_client::ProjectOrigin;

use super::projects::{checkouts_by_project, project_client, reconcile_projects, sync_projects};
use super::{ConnectionPhase, DaemonEvent, DaemonMessage, DaemonState};
use crate::config::load_projects;
use crate::discovery::{
    INVENTORY_EVENT, Inventory, MAX_DIRECTORIES, OPEN_EVENT, parse_opened, scan,
};
use crate::phoenix::PhoenixMessage;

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
    let Session::Open { generation, .. } = &state.discovery.session else {
        return;
    };
    let is_due = state
        .discovery
        .started
        .is_none_or(|started| started.elapsed() >= ROUND_INTERVAL);
    if state.discovery.running || !is_due {
        return;
    }

    let generation = generation.clone();
    state.discovery.running = true;
    state.discovery.started = Some(Instant::now());

    // The projects of the account, so none of them is named.
    let account = project_client("", state);
    let supervisor = myself.clone();
    tokio::spawn(async move {
        let result = match account.list_project_origins().await {
            Ok(authorized) => tokio::task::spawn_blocking(move || look(&registry, &authorized))
                .await
                .map_err(|error| error.to_string())
                .flatten(),
            Err(error) => Err(error.to_string()),
        };
        let _ = supervisor.cast(DaemonMessage::CheckoutsDiscovered(Round {
            generation,
            result,
        }));
    });
}

/// `None` if the roots changed meanwhile.
fn look(registry: &ProjectRegistry, authorized: &[ProjectOrigin]) -> Result<Option<Found>, String> {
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
    Ok(Some(Found {
        inventory: Inventory {
            project_ids,
            complete: scan.complete,
        },
        changed,
        unmatched,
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

    let has_changed = found.as_ref().is_some_and(|found| found.changed);
    if let Some(found) = &found {
        log_unmatched(&found.unmatched, state);
    }
    if has_changed {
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

    // Report the new checkouts without waiting for the next heartbeat. The next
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

async fn advertise(inventory: &Inventory, state: &mut DaemonState) -> Option<DaemonEvent> {
    let Session::Open {
        generation,
        sequence,
        sent,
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
        Ok((generation, sequence)) => Session::Open {
            generation,
            sequence,
            sent: HashSet::new(),
        },
        Err(error) => {
            tracing::warn!(%error, "Checkout inventory not understood");
            Session::Refused
        }
    }
}
