//! Thin Tauri IPC forwarding layer delegating review thread and anchor
//! commands to `vertebrae_chat_runtime::account_catalog`.

use super::{catalog_adapter, AppState, CommandError};
use crate::local_chat::LocalChatAnnotationStore;
use tauri::{AppHandle, State};
use uuid::Uuid;
use vertebrae_chat_runtime::account_catalog::{
    self as ac, ReviewLineRange, ReviewThread, ReviewThreadUpdate,
};
use vertebrae_review_engine::review_threads::{
    CapturedReviewAnchor, DiscussionEditRequest, MappedReviewRange, MappedReviewThread,
    ReviewAnchorError, ReviewAnchorLocation, ReviewAnchorRequest, ReviewMappingRequest,
};

#[tauri::command]
#[specta::specta]
pub async fn list_review_threads(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ReviewThread>, CommandError> {
    catalog_adapter::ctx(&state)
        .list_threads(project_id)
        .await
        .map_err(catalog_adapter::err)
}

#[tauri::command]
#[specta::specta]
pub async fn put_review_thread(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    thread_id: Uuid,
    payload: ReviewThreadUpdate,
) -> Result<(), CommandError> {
    let fx = catalog_adapter::ctx(&state)
        .put_thread(project_id, thread_id, payload)
        .await
        .map_err(catalog_adapter::err)?;
    catalog_adapter::emit(&app, fx);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn tombstone_review_thread(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    thread_id: Uuid,
) -> Result<(), CommandError> {
    let fx = catalog_adapter::ctx(&state)
        .tombstone_thread(project_id, thread_id)
        .await
        .map_err(catalog_adapter::err)?;
    catalog_adapter::emit(&app, fx);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn check_review_anchor_worktree(worktree: String) -> Result<(), ReviewAnchorError> {
    ac::check_review_anchor_worktree(worktree).await
}

#[tauri::command]
#[specta::specta]
pub async fn capture_review_anchor(
    app: AppHandle,
    state: State<'_, AppState>,
    annotations: State<'_, LocalChatAnnotationStore>,
    request: ReviewAnchorRequest,
) -> Result<CapturedReviewAnchor, ReviewAnchorError> {
    let (anchor, fx) = catalog_adapter::ctx(&state)
        .capture_anchor(annotations.inner().clone(), request)
        .await?;
    catalog_adapter::emit(&app, fx);
    Ok(anchor)
}

#[tauri::command]
#[specta::specta]
pub async fn map_review_threads(
    worktree: String,
    threads: Vec<ReviewMappingRequest>,
) -> Result<Vec<MappedReviewThread>, ReviewAnchorError> {
    ac::map_review_threads(worktree, threads).await
}

#[tauri::command]
#[specta::specta]
pub async fn map_review_selection(
    worktree: String,
    from: ReviewAnchorLocation,
    range: ReviewLineRange,
    onto: ReviewAnchorLocation,
) -> Result<MappedReviewRange, ReviewAnchorError> {
    ac::map_review_selection(worktree, from, range, onto).await
}

#[tauri::command]
#[specta::specta]
pub async fn follow_discussion_edit(
    app: AppHandle,
    state: State<'_, AppState>,
    annotations: State<'_, LocalChatAnnotationStore>,
    request: DiscussionEditRequest,
) -> Result<bool, ReviewAnchorError> {
    let (moved, fx) = catalog_adapter::ctx(&state)
        .follow_edit(annotations.inner().clone(), request)
        .await?;
    catalog_adapter::emit(&app, fx);
    Ok(moved)
}

#[tauri::command]
#[specta::specta]
pub async fn read_review_anchor(
    worktree: String,
    thread_id: Uuid,
    range: ReviewLineRange,
) -> Result<String, ReviewAnchorError> {
    ac::read_review_anchor(worktree, thread_id, range).await
}
