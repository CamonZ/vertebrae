//! Workflow update command

use clap::Args;
use vertebrae_core::{ServiceError, UpdateWorkflowOptions};
use vertebrae_sacrum_client::GraphqlClient;

/// Update a workflow's properties.
#[derive(Debug, Default, Args)]
pub struct WorkflowUpdateCommand {
    /// Workflow ID to update (case-insensitive full UUID or 8-character short ID)
    #[arg(required = true, value_parser = crate::commands::parse_uuid("workflow ID"))]
    pub id: String,

    /// New name for the workflow
    #[arg(short, long)]
    pub name: Option<String>,

    /// New description for the workflow
    #[arg(short, long)]
    pub description: Option<String>,

    /// Clear the workflow description; conflicts with --description
    #[arg(long, conflicts_with = "description")]
    pub clear_description: bool,

    /// Kanban column for the workflow (use empty string "" to clear)
    #[arg(long = "kanban-column")]
    pub kanban_column: Option<String>,

    /// Factory name for the workflow; pass an empty string to clear it
    #[arg(long = "factory-name")]
    pub factory_name: Option<String>,

    /// Mark this workflow as the default for new tasks; conflicts with --no-default
    #[arg(long, conflicts_with = "no_default")]
    pub default: bool,

    /// Unmark this workflow as the default; conflicts with --default
    #[arg(long, conflicts_with = "default")]
    pub no_default: bool,
}

impl WorkflowUpdateCommand {
    /// Execute the update workflow command.
    ///
    /// Updates the workflow with the specified ID using the provided options.
    /// At least one update flag must be present. Empty `--kanban-column ""`
    /// clears the kanban column.
    ///
    /// # Arguments
    ///
    /// * `service` - Reference to the workflow service
    ///
    /// # Errors
    ///
    /// Returns `ServiceError::validation_failed` if no update flags are provided.
    /// Returns `ServiceError::WorkflowNotFound` if the workflow doesn't exist.
    /// Returns `ServiceError` if service operations fail.
    pub async fn execute(&self, service: &GraphqlClient) -> Result<String, ServiceError> {
        // Build the update options
        let mut options = UpdateWorkflowOptions::new();

        if let Some(name) = &self.name {
            options = options.with_name(name);
        }

        if let Some(description) = &self.description {
            options = options.with_description(description);
        } else if self.clear_description {
            options = options.clear_description();
        }

        if self.default {
            options = options.with_is_default(true);
        } else if self.no_default {
            options = options.with_is_default(false);
        }

        if let Some(kanban_column) = &self.kanban_column {
            if kanban_column.is_empty() {
                options = options.clear_kanban_column();
            } else {
                options = options.with_kanban_column(kanban_column);
            }
        }

        if let Some(factory_name) = &self.factory_name {
            if factory_name.is_empty() {
                options = options.clear_factory_name();
            } else {
                options = options.with_factory_name(factory_name);
            }
        }

        // Check if any updates were provided
        if !options.has_updates() {
            return Err(ServiceError::validation_failed(
                "no updates specified (use --name, --description, --clear-description, --default, --no-default, --kanban-column, or --factory-name options)",
            ));
        }

        // Apply the updates
        service
            .update_workflow(crate::commands::id(&self.id)?, options)
            .await?;

        Ok(format!("Updated workflow: {}", self.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_workflow_update_command_debug() {
        let cmd = WorkflowUpdateCommand {
            id: "wf1".to_string(),
            name: Some("New Name".to_string()),
            description: None,
            clear_description: false,
            default: false,
            no_default: false,
            kanban_column: None,
            factory_name: None,
        };
        let debug = format!("{:?}", cmd);
        assert!(debug.contains("WorkflowUpdateCommand"));
        assert!(debug.contains("wf1"));
        assert!(debug.contains("New Name"));
    }
}
