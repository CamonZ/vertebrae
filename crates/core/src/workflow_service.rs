use crate::id::{StepId, TaskId, WorkflowId};
use crate::models::{Task, Workflow};

use crate::workflow_bundle::{StepAddress, WorkflowBundleManifest, WorkflowRef};

use std::collections::BTreeMap;
use std::sync::Arc;

/// Event representing a workflow mutation for cache invalidation
#[derive(Debug, Clone)]
pub enum WorkflowMutationEvent {
    /// Workflow was created
    WorkflowCreated { id: WorkflowId },
    /// Workflow was updated
    WorkflowUpdated { id: WorkflowId },
    /// Workflow was deleted
    WorkflowDeleted { id: WorkflowId },
    /// Task was assigned to a workflow
    TaskAssignedToWorkflow {
        task_id: TaskId,
        workflow_id: WorkflowId,
    },
    /// Task was unassigned from a workflow
    TaskUnassignedFromWorkflow { task_id: TaskId },
}

/// Callback for workflow mutation events - fires after each mutation completes
pub type WorkflowMutationCallback = Arc<dyn Fn(WorkflowMutationEvent) + Send + Sync>;

/// Options for creating a new workflow
#[derive(Debug, Clone)]
pub struct CreateWorkflowOptions {
    /// Workflow name
    pub name: String,
    /// Optional description
    pub description: Option<String>,
    /// Workflow steps
    pub steps: Vec<WorkflowStepInput>,
    /// Display order for sorting workflows (lower values appear first)
    pub order: i32,
    /// Whether this is the default workflow for new tasks
    pub is_default: bool,
    /// Optional kanban column for board placement
    pub kanban_column: Option<String>,
    /// Optional factory name used to group related workflows
    pub factory_name: Option<String>,
}

impl CreateWorkflowOptions {
    /// Create new options with a name and steps
    pub fn new(name: impl Into<String>, steps: Vec<WorkflowStepInput>) -> Self {
        Self {
            name: name.into(),
            description: None,
            steps,
            order: 0,
            is_default: false,
            kanban_column: None,
            factory_name: None,
        }
    }

    /// Set the description
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Set the display order
    pub fn with_order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    /// Set whether this is the default workflow
    pub fn with_is_default(mut self, is_default: bool) -> Self {
        self.is_default = is_default;
        self
    }

    /// Set the kanban column
    pub fn with_kanban_column(mut self, kanban_column: impl Into<String>) -> Self {
        self.kanban_column = Some(kanban_column.into());
        self
    }

    /// Set the factory name
    pub fn with_factory_name(mut self, factory_name: impl Into<String>) -> Self {
        self.factory_name = Some(factory_name.into());
        self
    }
}

/// A step definition for workflow creation
#[derive(Debug, Clone)]
pub struct WorkflowStepInput {
    /// Step name
    pub name: String,
    /// Model to use for this step
    pub model: String,
}

impl WorkflowStepInput {
    /// Create a new step input
    pub fn new(name: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            model: model.into(),
        }
    }
}

/// Options for updating a workflow
#[derive(Debug, Default, Clone)]
pub struct UpdateWorkflowOptions {
    /// New name (if Some)
    pub name: Option<String>,
    /// New description (Some(Some(x)) to set, Some(None) to clear, None leaves unchanged)
    pub description: Option<Option<String>>,
    /// Display order for sorting workflows (Some(i32) to set, None leaves unchanged)
    pub order: Option<i32>,
    /// Whether this is the default workflow (Some(bool) to set, None leaves unchanged)
    pub is_default: Option<bool>,
    /// Kanban column (Some(Some(x)) to set, Some(None) to clear, None leaves unchanged)
    pub kanban_column: Option<Option<String>>,
    /// Factory name (Some(Some(x)) to set, Some(None) to clear, None leaves unchanged)
    pub factory_name: Option<Option<String>>,
}

impl UpdateWorkflowOptions {
    /// Create new empty update options
    pub fn new() -> Self {
        Self::default()
    }

    /// Set a new name
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Set a new description
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(Some(description.into()));
        self
    }

    /// Clear the description
    pub fn clear_description(mut self) -> Self {
        self.description = Some(None);
        self
    }

    /// Set the display order
    pub fn with_order(mut self, order: i32) -> Self {
        self.order = Some(order);
        self
    }

    /// Set whether this is the default workflow
    pub fn with_is_default(mut self, is_default: bool) -> Self {
        self.is_default = Some(is_default);
        self
    }

    /// Set the kanban column
    pub fn with_kanban_column(mut self, kanban_column: impl Into<String>) -> Self {
        self.kanban_column = Some(Some(kanban_column.into()));
        self
    }

    /// Clear the kanban column
    pub fn clear_kanban_column(mut self) -> Self {
        self.kanban_column = Some(None);
        self
    }

    /// Set the factory name
    pub fn with_factory_name(mut self, factory_name: impl Into<String>) -> Self {
        self.factory_name = Some(Some(factory_name.into()));
        self
    }

    /// Clear the factory name
    pub fn clear_factory_name(mut self) -> Self {
        self.factory_name = Some(None);
        self
    }

    /// Check if any updates are specified
    pub fn has_updates(&self) -> bool {
        self.name.is_some()
            || self.description.is_some()
            || self.order.is_some()
            || self.is_default.is_some()
            || self.kanban_column.is_some()
            || self.factory_name.is_some()
    }
}

/// Summary of a workflow
#[derive(Debug, Clone, serde::Serialize)]
pub struct WorkflowSummary {
    /// Workflow ID
    pub id: WorkflowId,
    /// Workflow name
    pub name: String,
    /// Optional description
    pub description: Option<String>,
    /// Number of steps in the workflow
    pub step_count: usize,
    /// Whether this is the default workflow for new tasks
    pub is_default: bool,
}

/// Result of assigning a workflow to a task
#[derive(Debug, Clone)]
pub struct AssignResult {
    /// The task ID
    pub task_id: TaskId,
    /// The workflow ID assigned
    pub workflow_id: WorkflowId,
    /// The name of the first step
    pub first_step_name: String,
}

/// Information about a workflow at a specific step
#[derive(Debug, Clone, serde::Serialize)]
pub struct WorkflowInfo {
    /// Workflow ID
    pub id: WorkflowId,
    /// Workflow name
    pub name: String,
    /// Current step ID
    pub current_step_id: Option<StepId>,
    /// Name of the current step
    pub current_step_name: String,
    /// Current step index
    pub current_step_index: usize,
    /// Total number of steps
    pub total_steps: usize,
    /// Name of the previous step (if any)
    pub prev_step_name: Option<String>,
    /// Name of the next step (if any)
    pub next_step_name: Option<String>,
}

/// Workflow and associated tasks loaded for board-style GUI views.
#[derive(Debug, Clone)]
pub struct WorkflowTasksBundle {
    pub workflow: Workflow,
    pub tasks: Vec<Task>,
}

/// The alias keeps the service boundary on the validated portable manifest
/// rather than exposing Sacrum's GraphQL input types.
pub type WorkflowBundleImportInput = WorkflowBundleManifest;

/// Step mappings use fully-qualified [`StepAddress`] keys so identical local
/// step references in different workflows remain unambiguous.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowBundleImportResult {
    pub workflow_mappings: BTreeMap<WorkflowRef, WorkflowId>,
    pub step_mappings: BTreeMap<StepAddress, StepId>,
    pub warnings: Vec<String>,
}

impl WorkflowBundleImportResult {
    pub fn workflow_ids(&self) -> &BTreeMap<WorkflowRef, WorkflowId> {
        &self.workflow_mappings
    }

    pub fn step_ids(&self) -> &BTreeMap<StepAddress, StepId> {
        &self.step_mappings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ==================== CreateWorkflowOptions tests ====================

    #[test]
    fn create_workflow_options_defaults_kanban_to_none() {
        let opts = CreateWorkflowOptions::new("test", vec![]);
        assert!(opts.kanban_column.is_none());
    }

    #[test]
    fn create_workflow_options_defaults_is_default_to_false() {
        let opts = CreateWorkflowOptions::new("test", vec![]);
        assert!(!opts.is_default);
    }

    #[test]
    fn create_workflow_options_with_kanban_column() {
        let opts = CreateWorkflowOptions::new("test", vec![]).with_kanban_column("In Progress");
        assert_eq!(opts.kanban_column, Some("In Progress".to_string()));
    }

    #[test]
    fn create_workflow_options_with_factory_name() {
        let opts = CreateWorkflowOptions::new("test", vec![]).with_factory_name("Factory");
        assert_eq!(opts.factory_name, Some("Factory".to_string()));
    }

    #[test]
    fn create_workflow_options_with_is_default() {
        let opts = CreateWorkflowOptions::new("test", vec![]).with_is_default(true);
        assert!(opts.is_default);
    }

    #[test]
    fn create_workflow_options_builder_chain() {
        let opts = CreateWorkflowOptions::new("test", vec![])
            .with_description("desc")
            .with_order(5)
            .with_is_default(true)
            .with_kanban_column("Review");
        assert_eq!(opts.name, "test");
        assert_eq!(opts.description, Some("desc".to_string()));
        assert_eq!(opts.order, 5);
        assert!(opts.is_default);
        assert_eq!(opts.kanban_column, Some("Review".to_string()));
    }

    // ==================== UpdateWorkflowOptions tests ====================

    #[test]
    fn update_workflow_options_with_kanban_column() {
        let opts = UpdateWorkflowOptions::new().with_kanban_column("In Progress");
        assert_eq!(opts.kanban_column, Some(Some("In Progress".to_string())));
        assert!(opts.has_updates());
    }

    #[test]
    fn update_workflow_options_clear_kanban_column() {
        let opts = UpdateWorkflowOptions::new().clear_kanban_column();
        assert_eq!(opts.kanban_column, Some(None));
        assert!(opts.has_updates());
    }

    #[test]
    fn update_workflow_options_with_factory_name() {
        let opts = UpdateWorkflowOptions::new().with_factory_name("Factory");
        assert_eq!(opts.factory_name, Some(Some("Factory".to_string())));
        assert!(opts.has_updates());
    }

    #[test]
    fn update_workflow_options_clear_factory_name() {
        let opts = UpdateWorkflowOptions::new().clear_factory_name();
        assert_eq!(opts.factory_name, Some(None));
        assert!(opts.has_updates());
    }

    #[test]
    fn update_workflow_options_with_is_default() {
        let opts = UpdateWorkflowOptions::new().with_is_default(true);
        assert_eq!(opts.is_default, Some(true));
        assert!(opts.has_updates());
    }

    #[test]
    fn update_workflow_options_defaults() {
        let opts = UpdateWorkflowOptions::new();
        assert!(opts.kanban_column.is_none());
        assert!(opts.factory_name.is_none());
        assert!(opts.is_default.is_none());
        assert!(!opts.has_updates());
    }
}
