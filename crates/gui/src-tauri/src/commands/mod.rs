//! Tauri command gateway for the thin desktop shell.
//!
//! All Sacrum CRUD, project, settings, workflow, execution, daemon-fleet,
//! local-chat, catalog, review-catalog, notification, tool-activity, and
//! chat-attention operations live in `vtb-daemon`'s `local-server` API.

use serde::{Deserialize, Serialize};

/// Error response type for desktop-shell commands.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct CommandError {
    pub message: String,
}

impl From<vertebrae_core::ServiceError> for CommandError {
    fn from(err: vertebrae_core::ServiceError) -> Self {
        CommandError {
            message: err.to_string(),
        }
    }
}

impl From<vertebrae_core::InvalidId> for CommandError {
    fn from(err: vertebrae_core::InvalidId) -> Self {
        vertebrae_core::ServiceError::from(err).into()
    }
}

impl CommandError {
    pub fn no_project_selected() -> Self {
        CommandError {
            message: "No project selected. Please select a project first.".to_string(),
        }
    }
}

pub(crate) fn current_sacrum_client() -> Option<vertebrae_sacrum_client::GraphqlClient> {
    let config = crate::project_config::ProjectConfig::new().ok()?;
    let slug = config.get_current_project()?;
    let sacrum = vertebrae_sacrum_client::SacrumConfig::load_for_project(&slug).ok()?;
    Some(vertebrae_sacrum_client::GraphqlClient::new(sacrum))
}

pub(crate) async fn require_active_task(
    client: &vertebrae_sacrum_client::GraphqlClient,
    ticket_id: &str,
    subject: &str,
) -> Result<vertebrae_core::Task, CommandError> {
    let task_id = ticket_id
        .parse()
        .map_err(|e: vertebrae_core::InvalidId| CommandError::from(e))?;
    let task = client
        .get_task_without_lookups(task_id)
        .await
        .map_err(CommandError::from)?;
    if task.project_id.as_ref().map(ToString::to_string).as_deref() != Some(client.project_id()) {
        return Err(CommandError {
            message: format!("{subject} require a ticket in the current project."),
        });
    }
    Ok(task)
}

mod backend;
mod chat_association;
mod external_editor;
mod fonts;
mod github;

pub use backend::*;
pub use chat_association::*;
pub use external_editor::*;
pub use fonts::*;
pub use github::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_error_from_service_error() {
        let err = vertebrae_core::ServiceError::task_not_found("abc");
        let cmd_err: CommandError = err.into();
        assert!(cmd_err.message.contains("abc"));
    }

    #[test]
    fn command_error_helpers() {
        let err = CommandError::no_project_selected();
        assert!(err.message.contains("No project selected"));
    }
}
