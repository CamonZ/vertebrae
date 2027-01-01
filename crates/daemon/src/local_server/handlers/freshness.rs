//! Where the commits that locations reported stand against their project's
//! integration branch, seen from the checkouts of this machine.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use vertebrae_core::models::{
    ComparedRevision, ProjectFreshness, ProjectRevisions, RevisionRelation, TargetObservation,
    TargetUnknown,
};

use super::LocalServerState;
use crate::integration::{FETCH_INTERVAL, IntegrationBranches, Relation, Unknown};
use crate::local_server::protocol::{ApiError, LocalServerResult};

/// How long an answer waits for a fetch, which goes on without it.
const FETCH_WAIT: Duration = Duration::from_secs(8);

pub(super) async fn compare_revisions(
    state: &LocalServerState,
    projects: Vec<ProjectRevisions>,
) -> Result<LocalServerResult, ApiError> {
    let checkouts = state.projects()?;
    let compared = projects.into_iter().map(|project| {
        let id = project.project_id.to_string();
        let checkout = checkouts
            .values()
            .find(|checkout| checkout.id == id)
            .map(|checkout| PathBuf::from(&checkout.path));
        let branches = Arc::clone(state.local_host.integration());

        async move {
            let target = match checkout {
                Some(checkout) => observe(branches, checkout, project.revisions).await,
                None => unknown(TargetUnknown::NoCheckout),
            };
            ProjectFreshness {
                project_id: project.project_id,
                target,
            }
        }
    });

    Ok(LocalServerResult::ProjectFreshness(
        join_all(compared).await,
    ))
}

fn unknown(reason: TargetUnknown) -> TargetObservation {
    TargetObservation::Unknown { reason }
}

async fn observe(
    branches: Arc<IntegrationBranches>,
    checkout: PathBuf,
    revisions: Vec<String>,
) -> TargetObservation {
    let comparison = tokio::spawn(async move { compare(&branches, &checkout, revisions).await });

    match tokio::time::timeout(FETCH_WAIT, comparison).await {
        Ok(Ok(target)) => target,
        Ok(Err(error)) => {
            tracing::error!(%error, "Comparing revisions failed");
            unknown(TargetUnknown::FetchFailed)
        }
        Err(_) => unknown(TargetUnknown::Pending),
    }
}

/// Causes stay in the log, because they can name local paths.
async fn compare(
    branches: &IntegrationBranches,
    checkout: &Path,
    revisions: Vec<String>,
) -> TargetObservation {
    let (tip, compared) = match branches.compare(checkout, revisions, FETCH_INTERVAL).await {
        Ok(compared) => compared,
        Err(cause) => {
            tracing::debug!(checkout = %checkout.display(), %cause, "Integration branch unknown");
            return unknown(match cause {
                Unknown::NoTarget(_) => TargetUnknown::NoTarget,
                Unknown::NotFetched(_) | Unknown::NotCompared(_) => TargetUnknown::FetchFailed,
            });
        }
    };

    let compared = compared
        .into_iter()
        .map(|(revision, relation)| ComparedRevision {
            relation: match relation {
                Ok(Some(relation)) => in_commits(relation),
                Ok(None) => RevisionRelation::NotFound,
                Err(cause) => {
                    tracing::debug!(revision, %cause, "Revision not compared");
                    RevisionRelation::Unknown
                }
            },
            revision,
        })
        .collect();

    TargetObservation::Fetched {
        branch: tip.branch,
        revision: tip.revision,
        fetched_at: tip.at,
        compared,
    }
}

fn in_commits(relation: Relation) -> RevisionRelation {
    let count = |commits| u32::try_from(commits).unwrap_or(u32::MAX);

    match relation {
        Relation::Fresh => RevisionRelation::Equal,
        Relation::Ahead { ahead } => RevisionRelation::Ahead {
            ahead: count(ahead),
        },
        Relation::Behind { behind } => RevisionRelation::Behind {
            behind: count(behind),
        },
        Relation::Diverged { ahead, behind } => RevisionRelation::Diverged {
            ahead: count(ahead),
            behind: count(behind),
        },
    }
}
