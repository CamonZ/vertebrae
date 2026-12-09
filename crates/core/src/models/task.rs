//! Tasks and their documentation: hierarchy level, priority, sections,
//! code references, filters and updates.

use super::run::TaskRunControls;
use super::step::StepType;
use super::wire;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Default workflow ID for new tasks
pub const DEFAULT_WORKFLOW_ID: &str = "default";

/// Task hierarchy level
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Epic,
    Ticket,
    Task,
}

impl Level {
    pub fn as_str(&self) -> &'static str {
        match self {
            Level::Epic => "epic",
            Level::Ticket => "ticket",
            Level::Task => "task",
        }
    }
}

impl std::fmt::Display for Level {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Task priority level
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Low,
    Medium,
    High,
    Critical,
}

impl Priority {
    pub fn as_str(&self) -> &'static str {
        match self {
            Priority::Low => "low",
            Priority::Medium => "medium",
            Priority::High => "high",
            Priority::Critical => "critical",
        }
    }
}

impl std::fmt::Display for Priority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Section type for task documentation
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum SectionType {
    Goal,
    Context,
    CurrentBehavior,
    DesiredBehavior,
    ChecklistItem,
    TestingCriterion,
    AntiPattern,
    FailureTest,
    Constraint,
}

impl SectionType {
    pub const ALL: [SectionType; 9] = [
        SectionType::Goal,
        SectionType::Context,
        SectionType::CurrentBehavior,
        SectionType::DesiredBehavior,
        SectionType::ChecklistItem,
        SectionType::TestingCriterion,
        SectionType::AntiPattern,
        SectionType::FailureTest,
        SectionType::Constraint,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            SectionType::Goal => "goal",
            SectionType::Context => "context",
            SectionType::CurrentBehavior => "current_behavior",
            SectionType::DesiredBehavior => "desired_behavior",
            SectionType::ChecklistItem => "checklist_item",
            SectionType::TestingCriterion => "testing_criterion",
            SectionType::AntiPattern => "anti_pattern",
            SectionType::FailureTest => "failure_test",
            SectionType::Constraint => "constraint",
        }
    }
}

impl std::fmt::Display for SectionType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl std::str::FromStr for SectionType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "goal" => Ok(SectionType::Goal),
            "context" => Ok(SectionType::Context),
            "current_behavior" => Ok(SectionType::CurrentBehavior),
            "desired_behavior" => Ok(SectionType::DesiredBehavior),
            "checklist_item" => Ok(SectionType::ChecklistItem),
            "testing_criterion" => Ok(SectionType::TestingCriterion),
            "anti_pattern" => Ok(SectionType::AntiPattern),
            "failure_test" => Ok(SectionType::FailureTest),
            "constraint" => Ok(SectionType::Constraint),
            _ => Err(format!(
                "invalid section type '{}'. Valid types: goal, context, current_behavior, \
                 desired_behavior, checklist_item, testing_criterion, anti_pattern, failure_test, constraint",
                s
            )),
        }
    }
}

impl SectionType {
    /// Whether this section type is single-instance (can only have one per task).
    ///
    /// Single-instance types: goal, context, current_behavior, desired_behavior
    /// Multi-instance types: checklist_item, testing_criterion, anti_pattern, failure_test, constraint
    pub fn is_single_instance(&self) -> bool {
        matches!(
            self,
            SectionType::Goal
                | SectionType::Context
                | SectionType::CurrentBehavior
                | SectionType::DesiredBehavior
        )
    }
}

/// A section of content within a task
// Sacrum names the type, order and references `section_type`,
// `section_order` and `code_refs`; both spellings decode.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Section {
    #[serde(rename = "type", alias = "section_type")]
    pub section_type: SectionType,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none", alias = "section_order")]
    pub order: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done_at: Option<DateTime<Utc>>,
    // `default` last: specta reads it after `skip_serializing_if`, typing the field optional.
    #[serde(skip_serializing_if = "Vec::is_empty", default, alias = "code_refs")]
    pub refs: Vec<CodeRef>,
}

impl Section {
    pub fn new(section_type: SectionType, content: impl Into<String>) -> Self {
        Self {
            section_type,
            content: content.into(),
            order: None,
            done: None,
            done_at: None,
            refs: Vec::new(),
        }
    }

    pub fn with_order(section_type: SectionType, content: impl Into<String>, order: u32) -> Self {
        Self {
            section_type,
            content: content.into(),
            order: Some(order),
            done: None,
            done_at: None,
            refs: Vec::new(),
        }
    }

    pub fn with_done(mut self, done: bool) -> Self {
        self.done = Some(done);
        if done {
            self.done_at = Some(Utc::now());
        } else {
            self.done_at = None;
        }
        self
    }

    pub fn mark_done(&mut self) {
        self.done = Some(true);
        self.done_at = Some(Utc::now());
    }

    pub fn with_ref(mut self, code_ref: CodeRef) -> Self {
        self.refs.push(code_ref);
        self
    }

    pub fn with_refs(mut self, code_refs: impl IntoIterator<Item = CodeRef>) -> Self {
        self.refs.extend(code_refs);
        self
    }
}

impl PartialEq for Section {
    fn eq(&self, other: &Self) -> bool {
        self.section_type == other.section_type
            && self.content == other.content
            && self.order == other.order
            && self.done == other.done
            && self.refs == other.refs
    }
}

impl Eq for Section {}

/// A code reference attached to a task
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct CodeRef {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_start: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_end: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl CodeRef {
    pub fn file(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            line_start: None,
            line_end: None,
            name: None,
            description: None,
        }
    }

    pub fn line(path: impl Into<String>, line: u32) -> Self {
        Self {
            path: path.into(),
            line_start: Some(line),
            line_end: None,
            name: None,
            description: None,
        }
    }

    pub fn range(path: impl Into<String>, start: u32, end: u32) -> Self {
        Self {
            path: path.into(),
            line_start: Some(start),
            line_end: Some(end),
            name: None,
            description: None,
        }
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

/// Blocker node in dependency tree
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlockerNode {
    pub id: String,
    pub title: String,
    pub level: String,
    pub step_name: Option<String>,
    pub children: Vec<BlockerNode>,
}

/// Task filter for queries
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TaskFilter {
    pub levels: Vec<Level>,
    pub step_names: Vec<String>,
    pub priorities: Vec<Priority>,
    pub tags: Vec<String>,
    pub root_only: bool,
    pub children_of: Option<String>,
    pub include_archived: bool,
    pub search: Option<String>,
    pub workflow_id: Option<String>,
    pub current_step: Option<String>,
    pub step_id: Option<String>,
}

impl TaskFilter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_level(mut self, level: Level) -> Self {
        self.levels.push(level);
        self
    }

    pub fn with_levels(mut self, levels: impl IntoIterator<Item = Level>) -> Self {
        self.levels.extend(levels);
        self
    }

    pub fn with_step_name(mut self, step_name: impl Into<String>) -> Self {
        self.step_names.push(step_name.into());
        self
    }

    pub fn with_step_names(
        mut self,
        step_names: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.step_names
            .extend(step_names.into_iter().map(|s| s.into()));
        self
    }

    pub fn with_priority(mut self, priority: Priority) -> Self {
        self.priorities.push(priority);
        self
    }

    pub fn with_priorities(mut self, priorities: impl IntoIterator<Item = Priority>) -> Self {
        self.priorities.extend(priorities);
        self
    }

    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.push(tag.into());
        self
    }

    pub fn with_tags(mut self, tags: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.tags.extend(tags.into_iter().map(|t| t.into()));
        self
    }

    pub fn root_only(mut self) -> Self {
        self.root_only = true;
        self
    }

    pub fn children_of(mut self, parent_id: impl Into<String>) -> Self {
        self.children_of = Some(parent_id.into());
        self
    }

    pub fn include_archived(mut self) -> Self {
        self.include_archived = true;
        self
    }

    pub fn with_search(mut self, search: impl Into<String>) -> Self {
        self.search = Some(search.into());
        self
    }

    pub fn with_workflow_id(mut self, workflow_id: impl Into<String>) -> Self {
        self.workflow_id = Some(workflow_id.into());
        self
    }

    pub fn with_current_step(mut self, step_name: impl Into<String>) -> Self {
        self.current_step = Some(step_name.into());
        self
    }

    pub fn with_step_id(mut self, step_id: impl Into<String>) -> Self {
        self.step_id = Some(step_id.into());
        self
    }
}

/// A task in the Vertebrae task management system (domain model)
///
/// This is the canonical task type used throughout the system.
/// All IDs are plain strings rather than database-specific record types.
// Decodes Sacrum task payloads directly: `inserted_at` and `code_refs` are
// accepted for `created_at` and `refs`, a null or unknown level reads as a
// task, and an unknown priority reads as absent. `workflow_name`,
// `step_name` and `step_type` are not on the wire; services resolve them.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Task {
    /// Unique identifier (always populated for persisted tasks)
    pub id: String,

    /// Task title
    pub title: String,

    /// Optional description
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,

    /// Hierarchy level (epic, ticket, task)
    #[serde(deserialize_with = "wire::level")]
    pub level: Level,

    /// Owning project, when the backend reports it
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "wire::non_empty_string"
    )]
    pub project_id: Option<String>,

    /// Optional priority
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub priority: Option<Priority>,

    /// Tags for categorization
    #[serde(default)]
    pub tags: Vec<String>,

    /// Workflow ID (as string)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_id: Option<String>,

    /// Current step ID (as string)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_step_id: Option<String>,

    /// Workflow name (if task is assigned to a workflow)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_name: Option<String>,

    /// Current step name (if task has a current step in workflow)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_name: Option<String>,

    /// Current step type (if task has a current step in workflow)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_type: Option<StepType>,

    /// Server-derived TaskRun controls for Run/Stop surfaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_controls: Option<TaskRunControls>,

    /// Whether this task is archived
    #[serde(default)]
    pub archived: bool,

    /// Optional worktree path for this task
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,

    /// Rejection reason
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rejection_reason: Option<String>,

    /// Parent task ID (if any)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,

    /// IDs of tasks this task depends on
    #[serde(default)]
    pub dependency_ids: Vec<String>,

    /// Embedded sections
    #[serde(default)]
    pub sections: Vec<Section>,

    /// Embedded code references
    #[serde(default, rename = "refs", alias = "code_refs")]
    pub code_refs: Vec<CodeRef>,

    /// Blocker tasks (populated by get_task, empty by default)
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub blockers: Vec<Task>,

    /// Dependent tasks (populated by get_task, empty by default)
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub dependents: Vec<Task>,

    /// Child tasks (populated by get_task, empty by default)
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub children: Vec<Task>,

    /// Creation timestamp
    #[serde(skip_serializing_if = "Option::is_none", alias = "inserted_at")]
    pub created_at: Option<DateTime<Utc>>,

    /// Last update timestamp
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,

    /// When this task was started
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,

    /// When this task was completed
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
}

impl Task {
    /// Create a new task with required fields
    pub fn new(title: impl Into<String>, level: Level) -> Self {
        Self {
            id: String::new(),
            title: title.into(),
            description: None,
            level,
            project_id: None,
            priority: None,
            tags: Vec::new(),
            workflow_id: None,
            current_step_id: None,
            workflow_name: None,
            step_name: None,
            step_type: None,
            run_controls: None,
            archived: false,
            worktree: None,
            rejection_reason: None,
            parent_id: None,
            dependency_ids: Vec::new(),
            sections: Vec::new(),
            code_refs: Vec::new(),
            blockers: Vec::new(),
            dependents: Vec::new(),
            children: Vec::new(),
            created_at: None,
            updated_at: None,
            started_at: None,
            completed_at: None,
        }
    }

    /// Set the description
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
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

    /// Add multiple tags
    pub fn with_tags(mut self, tags: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.tags.extend(tags.into_iter().map(|t| t.into()));
        self
    }

    /// Add a section
    pub fn with_section(mut self, section: Section) -> Self {
        self.sections.push(section);
        self
    }

    /// Add a code reference
    pub fn with_code_ref(mut self, code_ref: CodeRef) -> Self {
        self.code_refs.push(code_ref);
        self
    }

    /// Assign to a workflow with a step
    pub fn with_workflow(mut self, workflow_id: String, step_id: String) -> Self {
        self.workflow_id = Some(workflow_id);
        self.current_step_id = Some(step_id);
        self
    }

    /// Clear workflow assignment
    pub fn without_workflow(mut self) -> Self {
        self.workflow_id = None;
        self.current_step_id = None;
        self
    }

    /// Set the current step ID
    pub fn with_current_step_id(mut self, step_id: String) -> Self {
        self.current_step_id = Some(step_id);
        self
    }
}

impl PartialEq for Task {
    fn eq(&self, other: &Self) -> bool {
        self.title == other.title
            && self.description == other.description
            && self.level == other.level
            && self.priority == other.priority
            && self.tags == other.tags
            && self.sections == other.sections
            && self.code_refs == other.code_refs
            && self.workflow_id == other.workflow_id
            && self.current_step_id == other.current_step_id
            && self.run_controls == other.run_controls
    }
}

impl Eq for Task {}

/// Update options for a task (domain model, no Thing fields)
#[derive(Debug, Default)]
pub struct TaskUpdate {
    /// New title
    pub title: Option<String>,
    /// New description (Some(Some(x)) to set, Some(None) to clear)
    pub description: Option<Option<String>>,
    /// New priority
    pub priority: Option<Option<Priority>>,
    /// Tags to add
    pub add_tags: Vec<String>,
    /// Tags to remove
    pub remove_tags: Vec<String>,
    /// Code references to set (replaces all)
    pub refs: Option<Vec<CodeRef>>,
    /// Whether to clear refs
    pub clear_refs: bool,
    /// Whether to set started_at to now
    pub set_started_at: bool,
    /// Whether to set started_at only if null
    pub set_started_at_if_null: bool,
    /// Workflow ID to assign (Some(Some(x)) to set, Some(None) to clear)
    pub workflow_id: Option<Option<String>>,
    /// Current step ID (Some(Some(x)) to set, Some(None) to clear)
    pub current_step_id: Option<Option<String>>,
    /// New task level
    pub level: Option<String>,
    /// Whether to set completed_at to now
    pub set_completed_at: bool,
    /// Rejection reason (Some(Some(x)) to set, Some(None) to clear)
    pub rejection_reason: Option<Option<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire_task(extra: serde_json::Value) -> serde_json::Result<Task> {
        let mut task = serde_json::json!({
            "id": "task-1",
            "project_id": "project-1",
            "title": "Task",
            "level": "ticket",
        });
        if let (Some(task), Some(extra)) = (task.as_object_mut(), extra.as_object()) {
            task.extend(extra.clone());
        }
        serde_json::from_value(task)
    }

    #[test]
    fn task_wire_rejects_unknown_level_and_priority() {
        assert_eq!(
            wire_task(serde_json::json!({})).unwrap().level,
            Level::Ticket
        );
        assert_eq!(
            wire_task(serde_json::json!({"level": null})).unwrap().level,
            Level::Task
        );
        assert!(wire_task(serde_json::json!({"level": "saga"})).is_err());
        assert_eq!(
            wire_task(serde_json::json!({"priority": "high"}))
                .unwrap()
                .priority,
            Some(Priority::High)
        );
        assert_eq!(
            wire_task(serde_json::json!({"priority": null}))
                .unwrap()
                .priority,
            None
        );
        assert!(wire_task(serde_json::json!({"priority": "urgent"})).is_err());
    }

    #[test]
    fn task_new_sets_defaults() {
        let task = Task::new("My Task", Level::Task);
        assert_eq!(task.title, "My Task");
        assert_eq!(task.level, Level::Task);
        assert!(task.id.is_empty());
        assert!(task.description.is_none());
        assert!(task.priority.is_none());
        assert!(task.tags.is_empty());
        assert!(task.sections.is_empty());
        assert!(task.code_refs.is_empty());
        assert!(task.workflow_id.is_none());
        assert!(task.current_step_id.is_none());
        assert!(task.parent_id.is_none());
        assert!(task.dependency_ids.is_empty());
        assert!(task.workflow_name.is_none());
        assert!(task.step_name.is_none());
        assert!(!task.archived);
    }

    #[test]
    fn task_builder_methods() {
        let task = Task::new("T", Level::Epic)
            .with_description("desc")
            .with_priority(Priority::High)
            .with_tag("rust")
            .with_tags(vec!["cli", "core"])
            .with_workflow("wf1".into(), "s1".into())
            .with_current_step_id("s2".into());

        assert_eq!(task.description.as_deref(), Some("desc"));
        assert_eq!(task.priority, Some(Priority::High));
        assert_eq!(task.tags, vec!["rust", "cli", "core"]);
        assert_eq!(task.workflow_id.as_deref(), Some("wf1"));
        assert_eq!(task.current_step_id.as_deref(), Some("s2"));
    }

    #[test]
    fn task_without_workflow() {
        let task = Task::new("T", Level::Task)
            .with_workflow("wf".into(), "s".into())
            .without_workflow();
        assert!(task.workflow_id.is_none());
        assert!(task.current_step_id.is_none());
    }

    #[test]
    fn task_with_section_and_code_ref() {
        let section = Section {
            section_type: SectionType::ChecklistItem,
            content: "Do something".into(),
            order: Some(1),
            done: Some(false),
            done_at: None,
            refs: vec![],
        };
        let code_ref = CodeRef {
            path: "src/main.rs".into(),
            name: None,
            line_start: None,
            line_end: None,
            description: None,
        };
        let task = Task::new("T", Level::Task)
            .with_section(section.clone())
            .with_code_ref(code_ref.clone());
        assert_eq!(task.sections.len(), 1);
        assert_eq!(task.code_refs.len(), 1);
    }

    #[test]
    fn task_partial_eq_ignores_timestamps() {
        let mut a = Task::new("Same", Level::Task);
        let mut b = Task::new("Same", Level::Task);
        assert_eq!(a, b);

        a.created_at = Some(Utc::now());
        // b has no created_at but they should still be equal
        assert_eq!(a, b);

        b.title = "Different".into();
        assert_ne!(a, b);
    }

    // ─── Level Enum Tests ───────────────────────────────────────────

    #[test]
    fn level_as_str() {
        assert_eq!(Level::Epic.as_str(), "epic");
        assert_eq!(Level::Ticket.as_str(), "ticket");
        assert_eq!(Level::Task.as_str(), "task");
    }

    #[test]
    fn level_display() {
        assert_eq!(Level::Epic.to_string(), "epic");
        assert_eq!(Level::Ticket.to_string(), "ticket");
        assert_eq!(Level::Task.to_string(), "task");
    }

    // ─── Priority Enum Tests ────────────────────────────────────────

    #[test]
    fn priority_as_str() {
        assert_eq!(Priority::Low.as_str(), "low");
        assert_eq!(Priority::Medium.as_str(), "medium");
        assert_eq!(Priority::High.as_str(), "high");
        assert_eq!(Priority::Critical.as_str(), "critical");
    }

    #[test]
    fn priority_display() {
        assert_eq!(Priority::Low.to_string(), "low");
        assert_eq!(Priority::Medium.to_string(), "medium");
        assert_eq!(Priority::High.to_string(), "high");
        assert_eq!(Priority::Critical.to_string(), "critical");
    }

    // ─── SectionType Enum Tests ─────────────────────────────────────

    #[test]
    fn section_type_as_str() {
        assert_eq!(SectionType::Goal.as_str(), "goal");
        assert_eq!(SectionType::Context.as_str(), "context");
        assert_eq!(SectionType::CurrentBehavior.as_str(), "current_behavior");
        assert_eq!(SectionType::DesiredBehavior.as_str(), "desired_behavior");
        assert_eq!(SectionType::ChecklistItem.as_str(), "checklist_item");
        assert_eq!(SectionType::TestingCriterion.as_str(), "testing_criterion");
        assert_eq!(SectionType::AntiPattern.as_str(), "anti_pattern");
        assert_eq!(SectionType::FailureTest.as_str(), "failure_test");
        assert_eq!(SectionType::Constraint.as_str(), "constraint");
    }

    #[test]
    fn section_type_display() {
        assert_eq!(SectionType::Goal.to_string(), "goal");
        assert_eq!(SectionType::Context.to_string(), "context");
        assert_eq!(SectionType::CurrentBehavior.to_string(), "current_behavior");
        assert_eq!(SectionType::DesiredBehavior.to_string(), "desired_behavior");
        assert_eq!(SectionType::ChecklistItem.to_string(), "checklist_item");
        assert_eq!(
            SectionType::TestingCriterion.to_string(),
            "testing_criterion"
        );
        assert_eq!(SectionType::AntiPattern.to_string(), "anti_pattern");
        assert_eq!(SectionType::FailureTest.to_string(), "failure_test");
        assert_eq!(SectionType::Constraint.to_string(), "constraint");
    }

    // ─── Section Builder Tests ──────────────────────────────────────

    #[test]
    fn section_new() {
        let section = Section::new(SectionType::Goal, "Goal content");
        assert_eq!(section.section_type, SectionType::Goal);
        assert_eq!(section.content, "Goal content");
        assert!(section.order.is_none());
        assert!(section.done.is_none());
        assert!(section.done_at.is_none());
        assert!(section.refs.is_empty());
    }

    #[test]
    fn section_with_order() {
        let section = Section::with_order(SectionType::ChecklistItem, "Checklist item", 5);
        assert_eq!(section.section_type, SectionType::ChecklistItem);
        assert_eq!(section.content, "Checklist item");
        assert_eq!(section.order, Some(5));
        assert!(section.done.is_none());
    }

    #[test]
    fn section_with_done() {
        let section = Section::new(SectionType::Goal, "Goal").with_done(true);
        assert_eq!(section.done, Some(true));
        assert!(section.done_at.is_some());

        let section2 = Section::new(SectionType::Goal, "Goal").with_done(false);
        assert_eq!(section2.done, Some(false));
        assert!(section2.done_at.is_none());
    }

    #[test]
    fn section_mark_done() {
        let mut section = Section::new(SectionType::Goal, "Goal");
        assert!(section.done_at.is_none());
        section.mark_done();
        assert_eq!(section.done, Some(true));
        assert!(section.done_at.is_some());
    }

    #[test]
    fn section_with_ref() {
        let code_ref = CodeRef::file("test.rs");
        let section = Section::new(SectionType::Goal, "Goal").with_ref(code_ref.clone());
        assert_eq!(section.refs.len(), 1);
        assert_eq!(section.refs[0], code_ref);
    }

    #[test]
    fn section_with_refs() {
        let ref1 = CodeRef::file("test1.rs");
        let ref2 = CodeRef::file("test2.rs");
        let section =
            Section::new(SectionType::Goal, "Goal").with_refs(vec![ref1.clone(), ref2.clone()]);
        assert_eq!(section.refs.len(), 2);
        assert_eq!(section.refs[0], ref1);
        assert_eq!(section.refs[1], ref2);
    }

    // ─── CodeRef Builder Tests ──────────────────────────────────────

    #[test]
    fn code_ref_file() {
        let code_ref = CodeRef::file("src/main.rs");
        assert_eq!(code_ref.path, "src/main.rs");
        assert!(code_ref.line_start.is_none());
        assert!(code_ref.line_end.is_none());
        assert!(code_ref.name.is_none());
        assert!(code_ref.description.is_none());
    }

    #[test]
    fn code_ref_line() {
        let code_ref = CodeRef::line("src/main.rs", 42);
        assert_eq!(code_ref.path, "src/main.rs");
        assert_eq!(code_ref.line_start, Some(42));
        assert!(code_ref.line_end.is_none());
        assert!(code_ref.name.is_none());
    }

    #[test]
    fn code_ref_range() {
        let code_ref = CodeRef::range("src/main.rs", 10, 20);
        assert_eq!(code_ref.path, "src/main.rs");
        assert_eq!(code_ref.line_start, Some(10));
        assert_eq!(code_ref.line_end, Some(20));
        assert!(code_ref.name.is_none());
    }

    #[test]
    fn code_ref_with_name() {
        let code_ref = CodeRef::file("src/main.rs").with_name("main_function");
        assert_eq!(code_ref.name, Some("main_function".to_string()));
    }

    #[test]
    fn code_ref_with_description() {
        let code_ref = CodeRef::file("src/main.rs").with_description("Entry point");
        assert_eq!(code_ref.description, Some("Entry point".to_string()));
    }

    #[test]
    fn code_ref_full_chain() {
        let code_ref = CodeRef::range("src/main.rs", 10, 20)
            .with_name("foo")
            .with_description("The foo function");
        assert_eq!(code_ref.path, "src/main.rs");
        assert_eq!(code_ref.line_start, Some(10));
        assert_eq!(code_ref.line_end, Some(20));
        assert_eq!(code_ref.name, Some("foo".to_string()));
        assert_eq!(code_ref.description, Some("The foo function".to_string()));
    }

    // ─── TaskFilter Tests ───────────────────────────────────────────

    #[test]
    fn task_filter_new() {
        let filter = TaskFilter::new();
        assert!(filter.levels.is_empty());
        assert!(filter.step_names.is_empty());
        assert!(filter.priorities.is_empty());
        assert!(filter.tags.is_empty());
        assert!(!filter.root_only);
        assert!(filter.children_of.is_none());
        assert!(!filter.include_archived);
        assert!(filter.search.is_none());
        assert!(filter.workflow_id.is_none());
        assert!(filter.current_step.is_none());
    }

    #[test]
    fn task_filter_with_level() {
        let filter = TaskFilter::new().with_level(Level::Epic);
        assert_eq!(filter.levels, vec![Level::Epic]);
    }

    #[test]
    fn task_filter_with_levels() {
        let filter = TaskFilter::new().with_levels(vec![Level::Epic, Level::Ticket]);
        assert_eq!(filter.levels, vec![Level::Epic, Level::Ticket]);
    }

    #[test]
    fn task_filter_with_step_name() {
        let filter = TaskFilter::new().with_step_name("in_progress");
        assert_eq!(filter.step_names, vec!["in_progress"]);
    }

    #[test]
    fn task_filter_with_step_names() {
        let filter = TaskFilter::new().with_step_names(vec!["in_progress", "done"]);
        assert_eq!(filter.step_names, vec!["in_progress", "done"]);
    }

    #[test]
    fn task_filter_with_priority() {
        let filter = TaskFilter::new().with_priority(Priority::High);
        assert_eq!(filter.priorities, vec![Priority::High]);
    }

    #[test]
    fn task_filter_with_priorities() {
        let filter = TaskFilter::new().with_priorities(vec![Priority::High, Priority::Critical]);
        assert_eq!(filter.priorities, vec![Priority::High, Priority::Critical]);
    }

    #[test]
    fn task_filter_with_tag() {
        let filter = TaskFilter::new().with_tag("rust");
        assert_eq!(filter.tags, vec!["rust"]);
    }

    #[test]
    fn task_filter_with_tags() {
        let filter = TaskFilter::new().with_tags(vec!["rust", "cli"]);
        assert_eq!(filter.tags, vec!["rust", "cli"]);
    }

    #[test]
    fn task_filter_root_only() {
        let filter = TaskFilter::new().root_only();
        assert!(filter.root_only);
    }

    #[test]
    fn task_filter_children_of() {
        let filter = TaskFilter::new().children_of("parent123");
        assert_eq!(filter.children_of, Some("parent123".to_string()));
    }

    #[test]
    fn task_filter_with_search() {
        let filter = TaskFilter::new().with_search("authentication");
        assert_eq!(filter.search, Some("authentication".to_string()));
    }

    #[test]
    fn task_filter_with_workflow_id() {
        let filter = TaskFilter::new().with_workflow_id("wf123");
        assert_eq!(filter.workflow_id, Some("wf123".to_string()));
    }

    #[test]
    fn task_filter_with_current_step() {
        let filter = TaskFilter::new().with_current_step("review");
        assert_eq!(filter.current_step, Some("review".to_string()));
    }

    #[test]
    fn task_filter_step_id_defaults_to_none() {
        let filter = TaskFilter::new();
        assert!(filter.step_id.is_none());
    }

    #[test]
    fn task_filter_with_step_id() {
        let uuid = "11111111-2222-3333-4444-555555555555";
        let filter = TaskFilter::new().with_step_id(uuid);
        assert_eq!(filter.step_id.as_deref(), Some(uuid));
    }

    #[test]
    fn task_filter_include_archived() {
        let filter = TaskFilter::new().include_archived();
        assert!(filter.include_archived);
    }

    #[test]
    fn task_filter_chain_multiple() {
        let filter = TaskFilter::new()
            .root_only()
            .with_level(Level::Epic)
            .with_priority(Priority::High)
            .with_search("test")
            .include_archived();
        assert!(filter.root_only);
        assert_eq!(filter.levels, vec![Level::Epic]);
        assert_eq!(filter.priorities, vec![Priority::High]);
        assert_eq!(filter.search, Some("test".to_string()));
        assert!(filter.include_archived);
    }

    #[test]
    fn task_archived_serde_default() {
        let json = r#"{"id":"1","title":"T","level":"task","tags":[]}"#;
        let task: Task = serde_json::from_str(json).unwrap();
        assert!(!task.archived);
    }

    #[test]
    fn task_archived_serde_roundtrip() {
        let mut task = Task::new("T", Level::Task);
        task.archived = true;
        let json = serde_json::to_string(&task).unwrap();
        let parsed: Task = serde_json::from_str(&json).unwrap();
        assert!(parsed.archived);
    }
}
