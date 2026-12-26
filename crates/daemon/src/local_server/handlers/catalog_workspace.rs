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
