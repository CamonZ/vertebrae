//! Looks for the commits that tickets need from each other, and tells Sacrum.

use ractor::ActorRef;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::projects::project_client;
use super::{ConnectionPhase, DaemonEvent, DaemonMessage, DaemonState};
use crate::revisions::ReadableRevisions;

/// The search under way, if any. Another has to wait, so that a file system
/// that hangs holds up only this.
#[derive(Default)]
pub(super) struct RevisionSearch(JoinSet<()>);

pub(super) fn search(myself: &ActorRef<DaemonMessage>, state: &mut DaemonState) {
    while state.revisions.0.try_join_next().is_some() {}
    if !state.revisions.0.is_empty() {
        return;
    }

    // The projects of the account, so none of them is named.
    let account = project_client("", state);
    let checkouts = state
        .projects
        .iter()
        .filter_map(|(id, project)| Some((id.parse().ok()?, project.root.clone()?)))
        .collect();
    let since = Instant::now();
    let supervisor = myself.clone();

    state.revisions.0.spawn(async move {
        let required = match account.list_required_revisions().await {
            Ok(Some(required)) => required,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(%error, "Needed commits are unknown; not looking for any");
                return;
            }
        };
        let searched = tokio::task::spawn_blocking(move || {
            ReadableRevisions::find(&required, &checkouts, since)
        });

        match searched.await {
            Ok(found) => {
                let _ = supervisor.cast(DaemonMessage::RevisionsFound(found));
            }
            Err(error) => tracing::error!(%error, "Search for needed commits failed"),
        }
    });
}

pub(super) async fn publish(
    found: &ReadableRevisions,
    state: &mut DaemonState,
) -> Option<DaemonEvent> {
    if state.model.phase != ConnectionPhase::Connected {
        return None;
    }
    let payload = found.payload()?;

    match state.socket.send_daemon_heartbeat(payload).await {
        Ok(_) => None,
        Err(error) => {
            tracing::warn!(%error, "Readable commits not sent; reconnecting");
            Some(DaemonEvent::ConnectionLost)
        }
    }
}
