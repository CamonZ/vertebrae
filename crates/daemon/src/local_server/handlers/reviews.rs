//! Reviews of branches, handled by the daemon's `ReviewService`.

use std::sync::Arc;

use crate::local_server::handlers::LocalServerState;
use crate::local_server::protocol::{ApiError, LocalServerResult};
use crate::reviews::{OpenReviewRequest, ReviewError, ReviewService};

type Handled = Result<LocalServerResult, ApiError>;

fn service(state: &LocalServerState) -> Result<&Arc<ReviewService>, ApiError> {
    state
        .local_host
        .reviews()
        .ok_or_else(|| ApiError::new("unavailable", "This daemon keeps no reviews"))
}

fn failed(error: ReviewError) -> ApiError {
    ApiError::new(error.code(), error.to_string())
}

pub(super) async fn list(state: &LocalServerState, project_id: String) -> Handled {
    let reviews = service(state)?.list(project_id).await.map_err(failed)?;

    Ok(LocalServerResult::BranchReviews(reviews))
}

pub(super) async fn branches(state: &LocalServerState, project_id: String) -> Handled {
    let branches = service(state)?.branches(project_id).await.map_err(failed)?;

    Ok(LocalServerResult::ReviewBranches(branches))
}

pub(super) async fn fetch_branches(state: &LocalServerState, project_id: String) -> Handled {
    let fetched = service(state)?.fetch_branches(project_id).await;

    Ok(LocalServerResult::ReviewBranches(fetched.map_err(failed)?))
}

pub(super) async fn measure_branch(
    state: &LocalServerState,
    project_id: String,
    branch: String,
    remote: Option<String>,
) -> Handled {
    let size = service(state)?
        .measure_branch(project_id, branch, remote)
        .await
        .map_err(failed)?;

    Ok(LocalServerResult::BranchSize(size))
}

pub(super) async fn open(
    state: &LocalServerState,
    project_id: String,
    request: OpenReviewRequest,
) -> Handled {
    let opened = service(state)?.open(project_id, request).await;

    Ok(LocalServerResult::BranchReview(Box::new(
        opened.map_err(failed)?,
    )))
}

pub(super) async fn get(state: &LocalServerState, review_id: String) -> Handled {
    let detail = service(state)?.get(review_id).await.map_err(failed)?;

    Ok(LocalServerResult::BranchReviewDetail(Box::new(detail)))
}

pub(super) async fn changes(state: &LocalServerState, revision_id: String) -> Handled {
    let changes = service(state)?.changes(revision_id).await.map_err(failed)?;

    Ok(LocalServerResult::ReviewChanges(Box::new(changes)))
}

pub(super) async fn set_reviewed(
    state: &LocalServerState,
    review_id: String,
    fingerprint: String,
    reviewed: bool,
) -> Handled {
    service(state)?
        .set_reviewed(review_id, fingerprint, reviewed)
        .await
        .map_err(failed)?;

    Ok(LocalServerResult::Unit)
}

pub(super) async fn delete(state: &LocalServerState, review_id: String) -> Handled {
    service(state)?.delete(review_id).await.map_err(failed)?;

    Ok(LocalServerResult::Unit)
}

pub(super) async fn remove_worktree(
    state: &LocalServerState,
    review_id: String,
    discard_uncommitted: bool,
) -> Handled {
    let removal = service(state)?
        .remove_worktree(review_id, discard_uncommitted)
        .await
        .map_err(failed)?;

    Ok(LocalServerResult::WorktreeRemoval(removal))
}
