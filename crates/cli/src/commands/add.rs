//! Add command for creating new tasks.
//!
//! Implements `vtb add [OPTIONS] <TITLE>`. Clap validates the required title
//! and enum fields, the CLI validates and resolves ID-shaped arguments, and the
//! service layer enforces task relationships and workflow existence.

use clap::Args;
use vertebrae_core::{CreateTaskOptions, ServiceError};
use vertebrae_core::{Level, Priority};
use vertebrae_sacrum_client::GraphqlClient;

/// Create a new task
#[derive(Debug, Default, Args)]
pub struct AddCommand {
    /// Title of the task
    #[arg(required = true)]
    pub title: String,

    /// Task level (epic, ticket, task)
    #[arg(short, long, value_parser = parse_level)]
    pub level: Option<Level>,

    /// Detailed description
    #[arg(short, long)]
    pub description: Option<String>,

    /// Priority (low, medium, high, critical)
    #[arg(short, long, value_parser = parse_priority)]
    pub priority: Option<Priority>,

    /// Tags (can be specified multiple times)
    #[arg(short, long = "tag")]
    pub tags: Vec<String>,

    /// Parent task ID (creates child_of relationship).
    ///
    /// Accepts a full UUID, an 8-character short ID prefix, or a readable task key (e.g. VTB-12).
    #[arg(long, value_parser = crate::commands::parse_task_id("parent ID"))]
    pub parent: Option<String>,

    /// Dependency task ID (can be specified multiple times).
    ///
    /// Each value accepts a full UUID, an 8-character short ID prefix, or a readable task key (e.g. VTB-12).
    #[arg(long = "depends-on", value_parser = crate::commands::parse_task_id("dependency ID"))]
    pub depends_on: Vec<String>,

    /// Workflow ID to assign task to (omit to use the configured default workflow).
    ///
    /// Accepts a full UUID or an 8-character short ID prefix.
    #[arg(long, value_parser = crate::commands::parse_uuid("workflow ID"))]
    pub workflow: Option<String>,

    /// Worktree path to associate with the task.
    #[arg(long)]
    pub worktree: Option<String>,
}

/// Parse a level string into a Level enum
fn parse_level(s: &str) -> Result<Level, String> {
    match s.to_lowercase().as_str() {
        "epic" => Ok(Level::Epic),
        "ticket" => Ok(Level::Ticket),
        "task" => Ok(Level::Task),
        _ => Err(format!(
            "invalid level '{}'. Valid values: epic, ticket, task",
            s
        )),
    }
}

/// Parse a priority string into a Priority enum
fn parse_priority(s: &str) -> Result<Priority, String> {
    match s.to_lowercase().as_str() {
        "low" => Ok(Priority::Low),
        "medium" => Ok(Priority::Medium),
        "high" => Ok(Priority::High),
        "critical" => Ok(Priority::Critical),
        _ => Err(format!(
            "invalid priority '{}'. Valid values: low, medium, high, critical",
            s
        )),
    }
}

impl AddCommand {
    /// Execute the add command.
    ///
    /// Creates a new task with the specified options and stores it in the database.
    /// The service assigns the task to the default workflow unless `--workflow`
    /// selects another workflow.
    ///
    /// # Arguments
    ///
    /// * `service` - Reference to the task service
    ///
    /// # Errors
    ///
    /// Returns `ServiceError` if:
    /// - The title is empty
    /// - Parent task doesn't exist
    /// - Dependency tasks don't exist
    /// - Specified workflow doesn't exist
    /// - Service operations fail
    pub async fn execute(&self, services: &GraphqlClient) -> Result<String, ServiceError> {
        // Validate title is not empty
        if self.title.trim().is_empty() {
            return Err(ServiceError::ValidationFailed {
                message: "title required".to_string(),
            });
        }

        // Build create task options using service layer API
        let mut options = CreateTaskOptions::new(&self.title);

        // Set level (defaults to Task)
        if let Some(level) = &self.level {
            options = options.with_level(level.clone());
        }

        // Set description
        if let Some(description) = &self.description {
            options = options.with_description(description);
        }

        // Set priority
        if let Some(priority) = &self.priority {
            options = options.with_priority(priority.clone());
        }

        // Add tags
        for tag in &self.tags {
            options = options.with_tag(tag);
        }

        // Set parent
        if let Some(parent_id) = &self.parent {
            options = options.with_parent(crate::commands::id(parent_id)?);
        }

        // Add dependencies
        for dep_id in &self.depends_on {
            options = options.with_dependency(crate::commands::id(dep_id)?);
        }

        // Assign to custom workflow if specified — done in the same mutation
        // so the server seeds current_step_id from the target workflow's
        // initial step and emits a single task_created broadcast.
        if let Some(workflow_id) = &self.workflow {
            options = options.with_workflow(crate::commands::id(workflow_id)?);
        }

        if let Some(worktree) = &self.worktree {
            options = options.with_worktree(worktree);
        }

        let id = services.create_task(options).await?;

        Ok(id.to_string())
    }
}
