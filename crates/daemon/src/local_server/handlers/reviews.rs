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
