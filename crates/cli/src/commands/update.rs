//! Update command for modifying existing tasks
//!
//! Implements the `vtb update` command to modify task fields including
//! title, description, priority, tags, parent relationship, and sections.

use clap::Args;
use vertebrae_core::{Priority, SectionType};
use vertebrae_core::{ServiceError, UpdateTaskOptions};
use vertebrae_sacrum_client::GraphqlClient;

use std::str::FromStr;

/// Update an existing task
#[derive(Debug, Default, Args)]
pub struct UpdateCommand {
    /// Task ID to update (full UUID, 8-character short ID, or task key like VTB-12; case-insensitive)
    #[arg(required = true, value_parser = crate::commands::parse_task_id("task ID"))]
    pub id: String,

    /// New title for the task
    #[arg(long)]
    pub title: Option<String>,

    /// New description for the task (use empty string "" to clear)
    #[arg(short, long)]
    pub description: Option<String>,

    /// New priority (low, medium, high, critical)
    #[arg(short, long, value_parser = parse_priority)]
    pub priority: Option<Priority>,

    /// Tag to add (can be specified multiple times)
    #[arg(long = "add-tag")]
    pub add_tags: Vec<String>,

    /// Tag to remove (can be specified multiple times)
    #[arg(long = "remove-tag")]
    pub remove_tags: Vec<String>,

    /// Parent task ID, short ID, or task key (use empty string "" to remove parent)
    #[arg(long, value_parser = crate::commands::parse_task_id_or_empty("parent ID"))]
    pub parent: Option<String>,

    /// Worktree path for this task (use empty string "" to clear)
    #[arg(long)]
    pub worktree: Option<String>,

    /// Edit a section: <type> <ordinal> <new-content>
    /// Example: --edit-section checklist_item 0 "New checklist item content"
    #[arg(long = "edit-section", num_args = 3, value_names = ["TYPE", "ORDINAL", "CONTENT"])]
    pub edit_section: Option<Vec<String>>,

    /// Remove a section: <type> <ordinal>
    /// Example: --remove-section checklist_item 0
    #[arg(long = "remove-section", num_args = 2, value_names = ["TYPE", "ORDINAL"])]
    pub remove_section: Option<Vec<String>>,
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

impl UpdateCommand {
    /// Execute the update command.
    ///
    /// Builds an UpdateTaskOptions from CLI arguments and uses the service
    /// layer to apply updates. Section edits and removals are also performed
    /// via the service layer.
    ///
    /// # Arguments
    ///
    /// * `services` - Reference to the task service
    ///
    /// # Errors
    ///
    /// Returns `ServiceError` if:
    /// - The task with the given ID does not exist
    /// - The parent task doesn't exist (if specified)
    /// - Attempting to set self as parent
    async fn validate_parent(
        &self,
        id: &str,
        services: &GraphqlClient,
    ) -> Result<(), ServiceError> {
        let Some(parent_id) = &self.parent else {
            return Ok(());
        };
        if parent_id.is_empty() {
            return Ok(());
        }

        let parent_id_lower = parent_id.to_lowercase();
        if parent_id_lower == id {
            return Err(ServiceError::validation_failed(
                "Cannot set task as its own parent",
            ));
        }

        if !services
            .task_exists(crate::commands::id(&parent_id_lower)?)
            .await?
        {
            return Err(ServiceError::parent_not_found(&parent_id_lower));
        }

        Ok(())
    }

    fn build_update_options(&self) -> Result<UpdateTaskOptions, ServiceError> {
        let mut options = UpdateTaskOptions::new();

        if let Some(title) = &self.title {
            options = options.with_title(title.clone());
        }
        if let Some(description) = &self.description {
            options = if description.is_empty() {
                options.clear_description()
            } else {
                options.with_description(description.clone())
            };
        }
        if let Some(priority) = &self.priority {
            options = options.with_priority(priority.clone());
        }

        for tag in &self.add_tags {
            options = options.add_tag(tag.clone());
        }
        for tag in &self.remove_tags {
            options = options.remove_tag(tag.clone());
        }

        if let Some(worktree) = &self.worktree {
            options = if worktree.is_empty() {
                options.clear_worktree()
            } else {
                options.with_worktree(worktree.clone())
            };
        }
        if let Some(parent_id) = &self.parent {
            options = if parent_id.is_empty() {
                options.clear_parent()
            } else {
                options.with_parent(crate::commands::id(&parent_id.to_lowercase())?)
            };
        }

        Ok(options)
    }

    async fn apply_section_mutations(
        &self,
        id: &str,
        services: &GraphqlClient,
    ) -> Result<(), ServiceError> {
        if let Some(args) = &self.edit_section {
            if args.len() != 3 {
                return Err(ServiceError::validation_failed(
                    "edit-section requires: <type> <ordinal> <content>",
                ));
            }
            let (section_type, ordinal) = parse_section_locator(&args[0], &args[1])?;
            services
                .edit_section_by_ordinal(crate::commands::id(id)?, section_type, ordinal, &args[2])
                .await?;
        }

        if let Some(args) = &self.remove_section {
            if args.len() != 2 {
                return Err(ServiceError::validation_failed(
                    "remove-section requires: <type> <ordinal>",
                ));
            }
            let (section_type, ordinal) = parse_section_locator(&args[0], &args[1])?;
            services
                .remove_section_by_ordinal(crate::commands::id(id)?, section_type, ordinal)
                .await?;
        }

        Ok(())
    }

    pub async fn execute(&self, services: &GraphqlClient) -> Result<String, ServiceError> {
        let id = self.id.to_lowercase();

        if !services.task_exists(crate::commands::id(&id)?).await? {
            return Err(ServiceError::task_not_found(&id));
        }

        if !self.has_updates() {
            return Ok(id);
        }

        self.validate_parent(&id, services).await?;

        if self.has_task_updates() {
            let options = self.build_update_options()?;
            services
                .update_task(crate::commands::id(&id)?, options)
                .await?;
        }

        self.apply_section_mutations(&id, services).await?;
        Ok(id)
    }

    /// Check if any updates were specified.
    fn has_updates(&self) -> bool {
        self.has_task_updates() || self.edit_section.is_some() || self.remove_section.is_some()
    }

    fn has_task_updates(&self) -> bool {
        self.title.is_some()
            || self.description.is_some()
            || self.priority.is_some()
            || !self.add_tags.is_empty()
            || !self.remove_tags.is_empty()
            || self.parent.is_some()
            || self.worktree.is_some()
    }
}

fn parse_section_locator(
    type_arg: &str,
    ordinal_arg: &str,
) -> Result<(SectionType, u32), ServiceError> {
    let section_type = SectionType::from_str(type_arg).map_err(ServiceError::validation_failed)?;
    let ordinal = ordinal_arg.parse().map_err(|_| {
        ServiceError::validation_failed(format!(
            "invalid ordinal '{}': expected a number",
            ordinal_arg
        ))
    })?;
    Ok((section_type, ordinal))
}
