//! Catalog status and `PathAuthorizer`-guarded workspace handlers.

use std::fs;
use std::path::Path;

use vertebrae_chat_runtime::{ChatRuntimeClient, ChatRuntimeSnapshot, ChatRuntimeSnapshotQuery};

use crate::local_server::handlers::LocalServerState;
use crate::local_server::protocol::{
    ApiError, CatalogStatusPayload, LocalServerResult, WorkspaceEntry, WorkspaceFileContent,
};

pub(super) async fn catalog_status(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    let snapshot = state
        .local_host
        .client()
        .query_snapshot(ChatRuntimeSnapshotQuery::ActiveConversations)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let active_conversations = match snapshot {
        ChatRuntimeSnapshot::ActiveConversations(sessions) => sessions.len() as u32,
        ChatRuntimeSnapshot::Catalog(_)
        | ChatRuntimeSnapshot::Replay { .. }
        | ChatRuntimeSnapshot::Conversation(_)
        | ChatRuntimeSnapshot::PendingPermissions(_)
        | ChatRuntimeSnapshot::AcpTranscript(_) => 0,
    };
    Ok(LocalServerResult::CatalogStatus(CatalogStatusPayload {
        active_conversations,
        has_store: state.local_host.manager().has_store(),
        has_annotations: state.local_host.manager().has_annotation_store(),
        has_intelligence: state.local_host.intelligence().is_some(),
    }))
}

pub(super) fn list_directory(
    state: &LocalServerState,
    raw_path: &str,
) -> Result<LocalServerResult, ApiError> {
    let path = authorize_path(state, raw_path)?;
    let entries = fs::read_dir(&path)
        .map_err(|e| ApiError::internal(format!("Failed to list directory: {e}")))?;
    let mut items = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| ApiError::internal(e.to_string()))?;
        let file_type = entry
            .file_type()
            .map_err(|e| ApiError::internal(e.to_string()))?;
        items.push(WorkspaceEntry {
            name: entry.file_name().to_string_lossy().to_string(),
            path: entry.path().to_string_lossy().to_string(),
            is_dir: file_type.is_dir(),
        });
    }
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(LocalServerResult::WorkspaceEntries(items))
}

pub(super) fn read_file(
    state: &LocalServerState,
    raw_path: &str,
) -> Result<LocalServerResult, ApiError> {
    let path = authorize_path(state, raw_path)?;
    let content = fs::read_to_string(&path)
        .map_err(|e| ApiError::internal(format!("Failed to read file: {e}")))?;
    Ok(LocalServerResult::WorkspaceFile(WorkspaceFileContent {
        path: path.to_string_lossy().to_string(),
        content,
    }))
}

fn authorize_path(
    state: &LocalServerState,
    raw_path: &str,
) -> Result<std::path::PathBuf, ApiError> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("path must not be empty"));
    }
    let path = Path::new(trimmed);
    state
        .path_authorizer
        .authorize_path(path)
        .map_err(|e| ApiError::forbidden(format!("Path not authorized: {e}")))?;
    path.canonicalize()
        .map_err(|e| ApiError::not_found(format!("Path not accessible: {e}")))
}

fn map_code_intelligence_error(
    err: vertebrae_worktree_changes::intelligence::CodeIntelligenceError,
) -> ApiError {
    let message = serde_json::to_string(&err).unwrap_or_else(|_| format!("{err:?}"));
    ApiError::new("code_intelligence_error", message)
}

pub(super) fn get_local_file_roots(project_root: &str) -> Result<LocalServerResult, ApiError> {
    vertebrae_chat_runtime::worktree_delta::local_file_roots(project_root)
        .map(LocalServerResult::StringList)
        .map_err(ApiError::internal)
}

pub(super) async fn worktree_file_exists(
    worktree_path: String,
    path: String,
) -> Result<LocalServerResult, ApiError> {
    vertebrae_worktree_changes::service::file_exists(worktree_path, path)
        .await
        .map(LocalServerResult::Bool)
        .map_err(ApiError::internal)
}

pub(super) async fn load_worktree_changes(
    worktree_path: String,
    request: vertebrae_worktree_changes::comparison::ComparisonRequest,
) -> Result<LocalServerResult, ApiError> {
    vertebrae_worktree_changes::service::load_changes(worktree_path, request)
        .await
        .map(LocalServerResult::WorktreeChanges)
        .map_err(ApiError::internal)
}

pub(super) async fn load_change_sides(
    worktree_path: String,
    comparison: vertebrae_worktree_changes::comparison::ComparisonSnapshot,
    path: String,
    old_path: Option<String>,
    semantic: bool,
) -> Result<LocalServerResult, ApiError> {
    vertebrae_worktree_changes::service::load_change_sides(
        worktree_path,
        comparison,
        path,
        old_path,
        semantic,
    )
    .await
    .map(LocalServerResult::ChangeSides)
    .map_err(ApiError::internal)
}

pub(super) async fn walk_pieces(
    files: Vec<vertebrae_worktree_changes::service::NewFilePatch>,
) -> Result<LocalServerResult, ApiError> {
    vertebrae_worktree_changes::service::walk_pieces(files)
        .await
        .map(LocalServerResult::WalkPieces)
        .map_err(ApiError::internal)
}

pub(super) async fn compare_changed_symbols(
    worktree_path: String,
    comparison: vertebrae_worktree_changes::comparison::ComparisonSnapshot,
    paths: Vec<vertebrae_worktree_changes::sides::ChangedPath>,
) -> Result<LocalServerResult, ApiError> {
    vertebrae_worktree_changes::service::compare_changed_symbols(worktree_path, comparison, paths)
        .await
        .map(LocalServerResult::ChangedSymbols)
        .map_err(map_code_intelligence_error)
}

pub(super) async fn code_intelligence(
    worktree_path: String,
    snapshot: vertebrae_worktree_changes::intelligence::IntelligenceSnapshot,
    request: vertebrae_worktree_changes::intelligence::IntelligenceRequest,
) -> Result<LocalServerResult, ApiError> {
    vertebrae_worktree_changes::service::code_intelligence(worktree_path, snapshot, request)
        .await
        .map(LocalServerResult::IntelligenceAnswer)
        .map_err(map_code_intelligence_error)
}

pub(super) async fn list_comparison_choices(
    worktree_path: String,
) -> Result<LocalServerResult, ApiError> {
    vertebrae_worktree_changes::service::list_comparison_choices(worktree_path)
        .await
        .map(LocalServerResult::ComparisonChoices)
        .map_err(ApiError::internal)
}

pub(super) async fn list_worktree_directory(
    worktree_path: String,
    path: String,
) -> Result<LocalServerResult, ApiError> {
    vertebrae_worktree_changes::service::list_directory(worktree_path, path)
        .await
        .map(LocalServerResult::DirectoryListing)
        .map_err(ApiError::internal)
}

pub(super) async fn read_worktree_file(
    worktree_path: String,
    path: String,
) -> Result<LocalServerResult, ApiError> {
    vertebrae_worktree_changes::service::read_file(worktree_path, path)
        .await
        .map(LocalServerResult::FileBody)
        .map_err(ApiError::internal)
}

pub(super) async fn read_worktree_baseline_file(
    worktree_path: String,
    path: String,
    commit: String,
) -> Result<LocalServerResult, ApiError> {
    vertebrae_worktree_changes::service::read_baseline_file(worktree_path, path, commit)
        .await
        .map(LocalServerResult::FileBody)
        .map_err(ApiError::internal)
}

pub(super) async fn save_worktree_file(
    worktree_path: String,
    path: String,
    contents: String,
    expected_revision: String,
) -> Result<LocalServerResult, ApiError> {
    vertebrae_worktree_changes::service::save_file(worktree_path, path, contents, expected_revision)
        .await
        .map(LocalServerResult::SaveOutcome)
        .map_err(ApiError::internal)
}
