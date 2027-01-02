//! Checks the capabilities of this machine and its checkouts, and tells Sacrum.

use std::sync::Arc;

use ractor::ActorRef;
use tokio::task::JoinSet;

use super::projects::current_root;
use super::{ConnectionPhase, DaemonEvent, DaemonMessage, DaemonState};
use crate::checkouts::Membership;
use crate::evidence::{Host, Plan};

#[derive(Default)]
pub(super) struct CapabilityEvidence {
    /// `None` before Sacrum listed the memberships, and while the owner's
    /// checks are unknown.
    plan: Option<Arc<Plan>>,
    /// The round under way, if any. Dropped with the supervisor, which also
    /// stops its checks.
    round: JoinSet<()>,
}

/// Runs what is due and then publishes. Only projects with a membership are
/// checked, since Sacrum refuses evidence about those of another account.
pub(super) fn check(
    memberships: &[Membership],
    myself: &ActorRef<DaemonMessage>,
    state: &mut DaemonState,
) {
    let Some(monitor) = state.config.evidence.clone() else {
        return;
    };
    let capabilities = &state.config.capabilities;
    let Some(owners) = &capabilities.capability_checks else {
        state.evidence.plan = None;
        return;
    };

    let checkouts = memberships
        .iter()
        .filter_map(|membership| {
            let root = current_root(&membership.project_id, state)?;
            Some((membership.project_id.parse().ok()?, root))
        })
        .collect();
    let plan = Arc::new(Plan::new(owners, &checkouts));
    let host = Host::new(capabilities);
    let last = state.evidence.plan.replace(Arc::clone(&plan));

    while state.evidence.round.try_join_next().is_some() {}
    let is_running = !state.evidence.round.is_empty();
    // What was added is unknown until it is checked. Until Sacrum hears that,
    // it takes the machine-wide toolchain for that of a new project.
    if is_running || last.is_some_and(|last| last != plan) {
        let _ = myself.cast(DaemonMessage::PublishEvidence);
    }
    if is_running {
        return;
    }

    let supervisor = myself.clone();
    state.evidence.round.spawn(async move {
        monitor.refresh(&plan, &host).await;
        let _ = supervisor.cast(DaemonMessage::PublishEvidence);
    });
}

pub(super) async fn publish(state: &mut DaemonState) -> Option<DaemonEvent> {
    if state.model.phase != ConnectionPhase::Connected {
        return None;
    }
    let monitor = state.config.evidence.as_ref()?;
    let plan = state.evidence.plan.as_ref()?;
    let payload = monitor.report(plan).payload();

    match state.socket.send_daemon_heartbeat(payload).await {
        Ok(_) => None,
        Err(error) => {
            tracing::warn!(%error, "Capability evidence not sent; reconnecting");
            Some(DaemonEvent::ConnectionLost)
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
