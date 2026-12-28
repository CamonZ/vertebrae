//! Reviews of branches, handled by the daemon's `ReviewService`.

use std::sync::Arc;

use vertebrae_chat_runtime::store::{ReviewDiscussionAnchor, StoryMode};
use vertebrae_review_engine::github::PrBranch;
use vertebrae_review_engine::review_story::ReviewStoryPr;

use crate::local_server::handlers::{LocalServerState, github::github_lookup};
use crate::local_server::protocol::{ApiError, LocalServerResult};
use crate::reviews::{OpenReviewRequest, ReviewError, ReviewReport, ReviewService, SyncBranch};
use crate::story_run::DiscussionModelDto;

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

pub(super) async fn tickets(
    state: &LocalServerState,
    project_id: String,
    review_ids: Vec<String>,
) -> Handled {
    let reviews = service(state)?;
    let client = state.require_sacrum().await?;
    if client.project_id() != project_id {
        return Err(ApiError::bad_request(format!(
            "Project {project_id} is not the active one"
        )));
    }
    let tasks = client
        .list_task_checkouts()
        .await
        .map_err(|error| ApiError::sacrum(error.to_string()))?;
    let tickets = reviews.tickets(project_id, review_ids, tasks).await;

    Ok(LocalServerResult::ReviewTickets(tickets.map_err(failed)?))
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

pub(super) async fn intent(
    state: &LocalServerState,
    review_id: String,
    pr: Option<ReviewStoryPr>,
) -> Handled {
    // Without Sacrum there is no ticket to read, and the rest still is.
    let sacrum = state.require_sacrum().await.ok();
    let intent = service(state)?
        .intent(review_id, pr, &github_lookup(), sacrum.as_deref())
        .await
        .map_err(failed)?;

    Ok(LocalServerResult::ReviewIntent(intent))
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

pub(super) async fn start_discussion(
    state: &LocalServerState,
    review_id: String,
    anchor: ReviewDiscussionAnchor,
    question: String,
) -> Handled {
    let started = service(state)?
        .start_discussion(review_id, anchor, question)
        .await;

    Ok(LocalServerResult::ReviewDiscussion(Box::new(
        started.map_err(failed)?,
    )))
}

pub(super) async fn delete_discussion(state: &LocalServerState, discussion_id: String) -> Handled {
    service(state)?
        .delete_discussion(discussion_id)
        .await
        .map_err(failed)?;

    Ok(LocalServerResult::Unit)
}

pub(super) async fn edit_changes(state: &LocalServerState, edit_id: String) -> Handled {
    let changes = service(state)?.edit_changes(edit_id).await;

    Ok(LocalServerResult::WorktreeChanges(changes.map_err(failed)?))
}

pub(super) async fn undo_edit(state: &LocalServerState, edit_id: String) -> Handled {
    let undo = service(state)?.undo_edit(edit_id).await.map_err(failed)?;

    Ok(LocalServerResult::EditUndo(undo))
}

pub(super) async fn fix_finding(
    state: &LocalServerState,
    review_id: String,
    finding_id: String,
) -> Handled {
    let started = service(state)?.fix_finding(review_id, finding_id).await;

    Ok(LocalServerResult::ReviewDiscussion(Box::new(
        started.map_err(failed)?,
    )))
}

pub(super) async fn report_findings(
    state: &LocalServerState,
    review_id: String,
    report: ReviewReport,
) -> Handled {
    let reported = service(state)?.report_findings(review_id, report).await;

    Ok(LocalServerResult::ReportedFindings(
        reported.map_err(failed)?,
    ))
}

pub(super) async fn resolve_finding(
    state: &LocalServerState,
    review_id: String,
    source: String,
    key: String,
    note: Option<String>,
) -> Handled {
    service(state)?
        .resolve_finding(review_id, source, key, note)
        .await
        .map_err(failed)?;

    Ok(LocalServerResult::Unit)
}

pub(super) async fn dismiss_finding(
    state: &LocalServerState,
    review_id: String,
    finding_id: String,
    reason: String,
) -> Handled {
    service(state)?
        .dismiss_finding(review_id, finding_id, reason)
        .await
        .map_err(failed)?;

    Ok(LocalServerResult::Unit)
}

pub(super) async fn reopen_finding(
    state: &LocalServerState,
    review_id: String,
    finding_id: String,
) -> Handled {
    service(state)?
        .reopen_finding(review_id, finding_id)
        .await
        .map_err(failed)?;

    Ok(LocalServerResult::Unit)
}

pub(super) async fn update_story(
    state: &LocalServerState,
    review_id: String,
    mode: StoryMode,
    model: Option<DiscussionModelDto>,
) -> Handled {
    service(state)?
        .update_story(review_id, mode, model)
        .await
        .map_err(failed)?;

    Ok(LocalServerResult::Unit)
}

pub(super) async fn stop_story(state: &LocalServerState, review_id: String) -> Handled {
    service(state)?
        .stop_story(review_id)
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

pub(super) async fn branch_prs(
    state: &LocalServerState,
    project_id: String,
    branches: Vec<PrBranch>,
) -> Handled {
    let found = service(state)?
        .branch_prs(project_id, branches, &github_lookup())
        .await
        .map_err(failed)?;

    Ok(LocalServerResult::BranchPrs(found))
}

pub(super) async fn branch_standings(
    state: &LocalServerState,
    project_id: String,
    branches: Vec<SyncBranch>,
) -> Handled {
    let standings = service(state)?
        .branch_standings(project_id, branches)
        .await
        .map_err(failed)?;

    Ok(LocalServerResult::BranchStandings(standings))
}

pub(super) async fn fetch_review_branch(
    state: &LocalServerState,
    review_id: String,
    pr_head: Option<String>,
) -> Handled {
    let standing = service(state)?
        .fetch_review_branch(review_id, pr_head)
        .await
        .map_err(failed)?;

    Ok(LocalServerResult::BranchStanding(standing))
}

pub(super) async fn update_review_branch(
    state: &LocalServerState,
    review_id: String,
    pr_head: Option<String>,
) -> Handled {
    let update = service(state)?
        .update_review_branch(review_id, pr_head)
        .await
        .map_err(failed)?;

    Ok(LocalServerResult::BranchUpdate(update))
}
