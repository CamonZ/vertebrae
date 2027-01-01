//! Questions to the daemon on this machine, which has the project checkouts
//! and fetches their remotes.

use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use vertebrae_core::{ProjectFreshness, ProjectRevisions, TargetObservation, TargetUnknown};
use vertebrae_installer::daemon_control::{LocalServerConnection, read_local_server_connection};

/// Longer than the daemon waits for a fetch.
const ANSWER_LIMIT: Duration = Duration::from_secs(12);

pub(crate) const NO_ANSWER: TargetObservation = TargetObservation::Unknown {
    reason: TargetUnknown::DaemonUnavailable,
};

#[derive(Deserialize)]
struct Answer {
    data: Data,
}

#[derive(Deserialize)]
struct Data {
    value: Vec<ProjectFreshness>,
}

/// Where the revisions stand against their integration branches. Without an
/// answer that is unknown, which is no reason for a command to fail.
pub(crate) async fn compare_revisions(projects: Vec<ProjectRevisions>) -> Vec<ProjectFreshness> {
    if projects.is_empty() {
        return Vec::new();
    }

    let answer = match read_local_server_connection() {
        Ok(daemon) => ask(&daemon, &projects)
            .await
            .map_err(|error| error.to_string()),
        Err(error) => Err(error),
    };

    answer.unwrap_or_else(|error| {
        tracing::debug!(error, "The local daemon compared no revisions");
        projects
            .into_iter()
            .map(|project| ProjectFreshness {
                project_id: project.project_id,
                target: NO_ANSWER,
            })
            .collect()
    })
}

async fn ask(
    daemon: &LocalServerConnection,
    projects: &[ProjectRevisions],
) -> reqwest::Result<Vec<ProjectFreshness>> {
    // A proxy must not see the daemon's token.
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(ANSWER_LIMIT)
        .build()?;
    let answer: Answer = client
        .post(format!("{}/api/v1/rpc", daemon.http_url))
        .bearer_auth(&daemon.bearer_token)
        .json(&json!({ "op": "compare_revisions", "params": { "projects": projects } }))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    Ok(answer.data.value)
}
