//! Workflow commands for managing workflow definitions
//!
//! Implements the `vtb workflow` subcommand group for creating and managing workflows.

mod add;
mod assign;
mod delete;
mod export;
mod import;
mod list;
mod show;
pub mod transition;
mod types;
mod unassign;
mod update;

// Tests disabled: Database tests not applicable with Sacrum HTTP backend
// #[cfg(test)]
// mod tests;

pub use add::{ParsedStep, WorkflowAddCommand, parse_step};
pub use assign::WorkflowAssignCommand;
pub use delete::WorkflowDeleteCommand;
pub use export::WorkflowExportCommand;
pub use import::WorkflowImportCommand;
pub use list::WorkflowListCommand;
pub use show::WorkflowShowCommand;
pub use transition::TransitionCommand;
pub use types::{StepDisplayInfo, WorkflowDetail, WorkflowSummary, format_timestamp};
pub use unassign::WorkflowUnassignCommand;
pub use update::WorkflowUpdateCommand;

use clap::Subcommand;
use vertebrae_core::ServiceError;
use vertebrae_sacrum_client::GraphqlClient;

/// Workflow management commands
#[derive(Debug, Subcommand)]
pub enum WorkflowCommand {
    /// Create a new workflow
    Add(WorkflowAddCommand),
    /// List all workflows
    List(WorkflowListCommand),
    /// Show details of a specific workflow
    Show(WorkflowShowCommand),
    /// Update a workflow's properties
    Update(WorkflowUpdateCommand),
    /// Delete a workflow
    Delete(WorkflowDeleteCommand),
    /// Export selected workflows or all workflows as a portable JSON bundle
    Export(WorkflowExportCommand),
    /// Import a Sacrum-format workflow bundle using create-only semantics
    Import(WorkflowImportCommand),
    /// Assign a task to a workflow
    Assign(WorkflowAssignCommand),
    /// Remove workflow assignment from a task
    Unassign(WorkflowUnassignCommand),
    /// Manage workflow transitions
    #[command(subcommand)]
    Transition(TransitionCommand),
}

impl WorkflowCommand {
    /// Execute the workflow subcommand.
    ///
    /// # Errors
    ///
    /// Returns `ServiceError` if the command execution fails.
    pub async fn execute(&self, services: &GraphqlClient) -> Result<String, ServiceError> {
        match self {
            WorkflowCommand::Add(cmd) => cmd.execute(services).await,
            WorkflowCommand::List(cmd) => cmd.execute(services).await,
            WorkflowCommand::Show(cmd) => cmd.execute(services).await,
            WorkflowCommand::Update(cmd) => cmd.execute(services).await,
            WorkflowCommand::Delete(cmd) => cmd.execute(services).await,
            WorkflowCommand::Export(cmd) => Ok(cmd.execute(services).await?.unwrap_or_default()),
            WorkflowCommand::Import(cmd) => cmd.execute(services).await,
            WorkflowCommand::Assign(cmd) => cmd.execute(services).await,
            WorkflowCommand::Unassign(cmd) => cmd.execute(services).await,
            WorkflowCommand::Transition(cmd) => cmd.execute(services).await,
        }
    }
}
