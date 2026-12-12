use crate::id::{TaskId, WorkflowId};
use crate::models::{Level, Priority, Task, TaskRun};
use crate::workflow_service::WorkflowInfo;

use std::sync::Arc;

// Re-export commonly used types
pub use crate::models::{Level as TaskLevel, Priority as TaskPriority};

/// Event representing a task mutation for cache invalidation
#[derive(Debug, Clone)]
pub enum MutationEvent {
    /// Task was created
    TaskCreated { id: TaskId },
    /// Task was updated (any field change)
    TaskUpdated { id: TaskId },
    /// Task was deleted
    TaskDeleted { id: TaskId },
}

/// Callback for mutation events - fires after each mutation completes
/// Used by consumers (CLI, GUI) to invalidate caches
pub type MutationCallback = Arc<dyn Fn(MutationEvent) + Send + Sync>;

/// Options for creating a new task
#[derive(Debug, Default)]
pub struct CreateTaskOptions {
    /// Title of the task (required)
    pub title: String,
    /// Optional description
    pub description: Option<String>,
    /// Task level (defaults to Task)
    pub level: Option<Level>,
    /// Task priority
    pub priority: Option<Priority>,
    /// Tags for categorization
    pub tags: Vec<String>,
    /// Parent task ID
    pub parent_id: Option<TaskId>,
    /// Workflow ID to assign at creation time (skips the project default)
    pub workflow_id: Option<WorkflowId>,
    /// Worktree path to associate with the task
    pub worktree: Option<String>,
    /// IDs of tasks this task depends on
    pub depends_on: Vec<TaskId>,
    pub id: Option<TaskId>,
}

impl CreateTaskOptions {
    /// Create new options with a title
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Default::default()
        }
    }

    /// Set the description
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Set the level
    pub fn with_level(mut self, level: Level) -> Self {
        self.level = Some(level);
        self
    }

    /// Set the priority
    pub fn with_priority(mut self, priority: Priority) -> Self {
        self.priority = Some(priority);
        self
    }

    /// Add a tag
    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.push(tag.into());
        self
    }

    /// Set the parent task ID
    pub fn with_parent(mut self, parent_id: TaskId) -> Self {
        self.parent_id = Some(parent_id);
        self
    }

    /// Set the workflow ID to assign at creation time
    pub fn with_workflow(mut self, workflow_id: WorkflowId) -> Self {
        self.workflow_id = Some(workflow_id);
        self
    }

    /// Set the worktree path
    pub fn with_worktree(mut self, worktree: impl Into<String>) -> Self {
        self.worktree = Some(worktree.into());
        self
    }

    /// Add a dependency
    pub fn with_dependency(mut self, dep_id: TaskId) -> Self {
        self.depends_on.push(dep_id);
        self
    }

    /// Set a custom ID (primarily for testing)
    pub fn with_id(mut self, id: TaskId) -> Self {
        self.id = Some(id);
        self
    }
}

/// Options for updating a task
#[derive(Debug, Default)]
pub struct UpdateTaskOptions {
    /// New title (if Some)
    pub title: Option<String>,
    /// New description (Some(Some(x)) to set, Some(None) to clear)
    pub description: Option<Option<String>>,
    /// New priority (Some(Some(x)) to set, Some(None) to clear)
    pub priority: Option<Option<Priority>>,
    /// Tags to add
    pub add_tags: Vec<String>,
    /// Tags to remove
    pub remove_tags: Vec<String>,
    /// New parent ID (Some(Some(x)) to set, Some(None) to remove)
    pub parent_id: Option<Option<TaskId>>,
    /// Whether the task is archived
    pub archived: Option<bool>,
    /// New task level (epic, ticket, task)
    pub level: Option<String>,
    /// Worktree path (Some(Some(x)) to set, Some(None) to clear)
    pub worktree: Option<Option<String>>,
}

/// Optimized payload for `vtb show` implementations that can batch the
/// task's related reads.
#[derive(Debug, Clone)]
pub struct TaskShowBundle {
    pub task: Task,
    pub parent: Option<Task>,
    pub workflow: Option<WorkflowInfo>,
    pub run_history: Vec<TaskRun>,
}

impl UpdateTaskOptions {
    /// Create new empty update options
    pub fn new() -> Self {
        Self::default()
    }

    /// Set a new title
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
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

    /// Set a new priority
    pub fn with_priority(mut self, priority: Priority) -> Self {
        self.priority = Some(Some(priority));
        self
    }

    /// Clear the priority
    pub fn clear_priority(mut self) -> Self {
        self.priority = Some(None);
        self
    }

    /// Add a tag
    pub fn add_tag(mut self, tag: impl Into<String>) -> Self {
        self.add_tags.push(tag.into());
        self
    }

    /// Remove a tag
    pub fn remove_tag(mut self, tag: impl Into<String>) -> Self {
        self.remove_tags.push(tag.into());
        self
    }

    /// Set a new parent
    pub fn with_parent(mut self, parent_id: TaskId) -> Self {
        self.parent_id = Some(Some(parent_id));
        self
    }

    /// Remove the parent
    pub fn clear_parent(mut self) -> Self {
        self.parent_id = Some(None);
        self
    }

    /// Set the archived flag
    pub fn with_archived(mut self, value: bool) -> Self {
        self.archived = Some(value);
        self
    }

    /// Set a new worktree path
    pub fn with_worktree(mut self, worktree: impl Into<String>) -> Self {
        self.worktree = Some(Some(worktree.into()));
        self
    }

    /// Clear the worktree path
    pub fn clear_worktree(mut self) -> Self {
        self.worktree = Some(None);
        self
    }

    /// Check if any updates are specified
    pub fn has_updates(&self) -> bool {
        self.title.is_some()
            || self.description.is_some()
            || self.priority.is_some()
            || !self.add_tags.is_empty()
            || !self.remove_tags.is_empty()
            || self.parent_id.is_some()
            || self.archived.is_some()
            || self.level.is_some()
            || self.worktree.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_task_options_with_archived() {
        let opts = UpdateTaskOptions::new().with_archived(true);
        assert_eq!(opts.archived, Some(true));
    }

    #[test]
    fn update_task_options_with_archived_false() {
        let opts = UpdateTaskOptions::new().with_archived(false);
        assert_eq!(opts.archived, Some(false));
    }

    #[test]
    fn update_task_options_archived_default_is_none() {
        let opts = UpdateTaskOptions::new();
        assert!(opts.archived.is_none());
    }

    #[test]
    fn update_task_options_has_updates_includes_archived() {
        let opts = UpdateTaskOptions::new().with_archived(true);
        assert!(opts.has_updates());
    }

    #[test]
    fn update_task_options_has_updates_empty() {
        let opts = UpdateTaskOptions::new();
        assert!(!opts.has_updates());
    }

    #[test]
    fn update_task_options_has_updates_includes_level_and_parent() {
        let level = UpdateTaskOptions {
            level: Some("ticket".into()),
            ..UpdateTaskOptions::default()
        };
        let parent = UpdateTaskOptions {
            parent_id: Some(None),
            ..UpdateTaskOptions::default()
        };
        assert!(level.has_updates());
        assert!(parent.has_updates());
    }

    #[test]
    fn update_task_options_with_worktree() {
        let opts = UpdateTaskOptions::new().with_worktree("/path/to/worktree");
        assert_eq!(opts.worktree, Some(Some("/path/to/worktree".to_string())));
    }

    #[test]
    fn update_task_options_clear_worktree() {
        let opts = UpdateTaskOptions::new().clear_worktree();
        assert_eq!(opts.worktree, Some(None));
    }

    #[test]
    fn update_task_options_worktree_default_is_none() {
        let opts = UpdateTaskOptions::new();
        assert!(opts.worktree.is_none());
    }

    #[test]
    fn update_task_options_has_updates_includes_worktree() {
        let opts = UpdateTaskOptions::new().with_worktree("/path");
        assert!(opts.has_updates());
    }

    #[test]
    fn create_task_options_with_worktree() {
        let opts = CreateTaskOptions::new("Task").with_worktree("/path/to/worktree");
        assert_eq!(opts.worktree.as_deref(), Some("/path/to/worktree"));
    }

    #[test]
    fn create_task_options_worktree_defaults_to_none() {
        let opts = CreateTaskOptions::new("Task");
        assert!(opts.worktree.is_none());
    }
}
