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

mod backend;
mod external_editor;
mod fonts;

pub use backend::*;
pub use external_editor::*;
pub use fonts::*;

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
