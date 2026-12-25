//! Thin Tauri command wrappers delegating chat association inference and
//! worktree inventory to the Tauri-free `vertebrae-chat-intelligence` crate.

use super::CommandError;
pub use vertebrae_chat_intelligence::association::{
    AssociationEntity, AssociationEventKind, AssociationInput, AssociationResult,
    AssociationSelection, AssociationWorktree, CheckoutInventory,
};

impl From<vertebrae_chat_intelligence::IntelligenceError> for CommandError {
    fn from(error: vertebrae_chat_intelligence::IntelligenceError) -> Self {
        Self {
            message: error.message,
        }
    }
}

#[tauri::command]
#[specta::specta]
pub async fn chat_worktree_choices(
    project_root: String,
    anchor: Option<String>,
    execution: Option<String>,
    recording: Option<String>,
) -> Option<CheckoutInventory> {
    vertebrae_chat_intelligence::association::chat_worktree_choices(
        project_root,
        anchor,
        execution,
        recording,
    )
    .await
}

/// Resolve a new conversation's default checkout from its captured project path.
#[tauri::command]
#[specta::specta]
pub async fn get_main_chat_worktree(project_root: String) -> Option<AssociationWorktree> {
    vertebrae_chat_intelligence::association::get_main_chat_worktree(project_root).await
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_chat_association(
    input: AssociationInput,
) -> Result<AssociationResult, CommandError> {
    vertebrae_chat_intelligence::association::resolve_chat_association(input)
        .await
        .map_err(Into::into)
}

/// Manual correction uses the same project-scoped eligible-entity lookup,
/// without asking the decision model to reinterpret the user's exact ID.
#[tauri::command]
#[specta::specta]
pub async fn resolve_chat_association_entity(
    project_root: String,
    id: String,
) -> Result<AssociationEntity, CommandError> {
    vertebrae_chat_intelligence::association::resolve_chat_association_entity(project_root, id)
        .await
        .map_err(Into::into)
}
