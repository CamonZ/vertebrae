//! Questions to the daemon on this machine, which has the project checkouts,
//! fetches their remotes, and updates this installation.

use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use vertebrae_core::{ProjectFreshness, ProjectRevisions, TargetObservation, TargetUnknown};
use vertebrae_installer::daemon_control::read_local_server_connection;
use vertebrae_installer::update_status::{OfferedUpdate, UpdateStatus};

/// Longer than the daemon waits for a fetch.
const ANSWER_LIMIT: Duration = Duration::from_secs(12);
/// Longer than the daemon waits for the release server.
const CHECK_LIMIT: Duration = Duration::from_secs(100);

pub(crate) const NO_ANSWER: TargetObservation = TargetObservation::Unknown {
    reason: TargetUnknown::DaemonUnavailable,
};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DaemonError {
    /// It does not run, or restarted meanwhile.
    #[error("the daemon on this machine did not answer: {0}")]
    Unavailable(String),
    #[error("{0}")]
    Refused(String),
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Answer<T> {
    Ok { data: Data<T> },
    Error { error: Refusal },
}

#[derive(Deserialize)]
struct Data<T> {
    value: T,
}

#[derive(Deserialize)]
struct Refusal {
    message: String,
}

/// Where the revisions stand against their integration branches. Without an
/// answer that is unknown, which is no reason for a command to fail.
pub(crate) async fn compare_revisions(projects: Vec<ProjectRevisions>) -> Vec<ProjectFreshness> {
    if projects.is_empty() {
        return Vec::new();
    }

    let question = json!({ "op": "compare_revisions", "params": { "projects": projects } });
    let answer = ask(question, ANSWER_LIMIT).await;

    answer.unwrap_or_else(|error| {
        tracing::debug!(%error, "The local daemon compared no revisions");
        projects
            .into_iter()
            .map(|project| ProjectFreshness {
                project_id: project.project_id,
                target: NO_ANSWER,
            })
            .collect()
    })
}

pub(crate) async fn update_status() -> Result<UpdateStatus, DaemonError> {
    ask(json!({ "op": "update_status" }), ANSWER_LIMIT).await
}

pub(crate) async fn check_for_update() -> Result<UpdateStatus, DaemonError> {
    ask(json!({ "op": "check_for_update" }), CHECK_LIMIT).await
}

pub(crate) async fn install_update(offer: &OfferedUpdate) -> Result<UpdateStatus, DaemonError> {
    let release = json!({ "version": offer.version, "build": offer.build });
    ask(
        json!({ "op": "install_update", "params": release }),
        ANSWER_LIMIT,
    )
    .await
}

/// Finds the daemon anew each time, because it gets another address and token
/// whenever it starts.
async fn ask<T: DeserializeOwned>(question: Value, limit: Duration) -> Result<T, DaemonError> {
    let daemon = read_local_server_connection().map_err(DaemonError::Unavailable)?;
    let unavailable = |error: reqwest::Error| DaemonError::Unavailable(error.to_string());

    // A proxy must not see the daemon's token.
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(limit)
        .build()
        .map_err(unavailable)?;
    let answer: Answer<T> = client
        .post(format!("{}/api/v1/rpc", daemon.http_url))
        .bearer_auth(&daemon.bearer_token)
        .json(&question)
        .send()
        .await
        .map_err(unavailable)?
        .json()
        .await
        .map_err(unavailable)?;

    match answer {
        Answer::Ok { data } => Ok(data.value),
        Answer::Error { error } => Err(DaemonError::Refused(error.message)),
    }
}
