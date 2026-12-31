//! Waiting for one particular installation to be able to take a project's work.

use std::time::Duration;

use uuid::Uuid;
use vertebrae_core::ProjectId;
use vertebrae_sacrum_client::{Availability, ProjectAtLocation, ProjectLocations};

/// Poll `list` until `project` is ready at the installation of `daemon`. What
/// other installations or projects report never ends the wait.
pub async fn wait_until_ready_at(
    project: ProjectId,
    daemon: Uuid,
    timeout: Duration,
    mut list: impl AsyncFnMut() -> ProjectLocations,
) -> Result<(), String> {
    let description = format!("project {project} to be ready at daemon {daemon}");

    crate::wait_until(&description, timeout, async || {
        let known = list().await;
        if is_ready_at(&known, project, daemon) {
            Ok(true)
        } else {
            Err(format!("{known:?}"))
        }
    })
    .await
}

/// A project names its locations by location ID only, so the daemon's own
/// location has to be looked up first.
fn is_ready_at(known: &ProjectLocations, project: ProjectId, daemon: Uuid) -> bool {
    let location = known
        .locations
        .iter()
        .find(|entry| entry.daemon_id == daemon);
    let project = known.projects.iter().find(|entry| entry.id == project);

    location.zip(project).is_some_and(|(location, project)| {
        project.locations.contains(&ProjectAtLocation {
            location_id: location.id,
            state: Availability::Ready,
        })
    })
}

#[cfg(test)]
mod tests;
