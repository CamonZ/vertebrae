//! Chat association and checkout resolution RPC handlers for `local-server`.
//!
//! Delegates directly to the Tauri-free `vertebrae-chat-intelligence` crate.

use vertebrae_chat_intelligence::association::{self, AssociationInput};

use crate::local_server::handlers::LocalServerState;
use crate::local_server::protocol::{ApiError, LocalServerResult};

pub(super) async fn resolve_chat_checkout(
    project_root: Option<String>,
    worktree_path: Option<String>,
) -> LocalServerResult {
    LocalServerResult::ChatCheckoutStatus(
        association::resolve_chat_checkout(project_root, worktree_path).await,
    )
}

pub(super) async fn get_main_chat_worktree(
    state: &LocalServerState,
    project_root: String,
) -> Result<LocalServerResult, ApiError> {
    let projects = state.project_registry()?;
    Ok(LocalServerResult::MainChatWorktree(
        association::get_main_chat_worktree(projects, project_root).await,
    ))
}

pub(super) async fn resolve_chat_association(
    state: &LocalServerState,
    input: AssociationInput,
) -> Result<LocalServerResult, ApiError> {
    association::resolve_chat_association(&state.project_registry()?, input)
        .await
        .map(LocalServerResult::AssociationResult)
        .map_err(|e| ApiError::internal(e.message))
}

pub(super) async fn resolve_chat_association_entity(
    state: &LocalServerState,
    project_root: String,
    id: String,
) -> Result<LocalServerResult, ApiError> {
    association::resolve_chat_association_entity(&state.project_registry()?, project_root, id)
        .await
        .map(LocalServerResult::AssociationEntity)
        .map_err(|e| ApiError::internal(e.message))
}
