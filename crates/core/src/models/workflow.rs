//! Workflow definitions and transitions.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// A workflow definition (domain model)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Workflow {
    /// Unique identifier
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// Workflow name
    pub name: String,

    /// Optional description
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,

    /// Initial step ID
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial_step: Option<String>,

    /// Additional metadata
    #[serde(default)]
    pub metadata: std::collections::HashMap<String, String>,

    /// Display order
    #[serde(default)]
    pub order: i32,

    /// Whether this is the default workflow for new tasks
    #[serde(default)]
    pub is_default: bool,

    /// Optional kanban column for workflows
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kanban_column: Option<String>,

    /// Optional factory name used to group related workflows
    #[serde(skip_serializing_if = "Option::is_none")]
    pub factory_name: Option<String>,

    /// Transitions to other workflows
    // `default` last: specta reads it after `skip_serializing_if`, typing the field optional.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub transitions: Vec<WorkflowTransition>,

    /// Creation timestamp
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<DateTime<Utc>>,

    /// Last update timestamp
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
}

impl Workflow {
    /// Create a new workflow
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: None,
            name: name.into(),
            description: None,
            initial_step: None,
            metadata: std::collections::HashMap::new(),
            order: 0,
            is_default: false,
            kanban_column: None,
            factory_name: None,
            transitions: Vec::new(),
            created_at: None,
            updated_at: None,
        }
    }

    /// Set the display order
    pub fn with_order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    /// Set the description
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Add a metadata key-value pair
    pub fn with_metadata(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.metadata.insert(key.into(), value.into());
        self
    }

    /// Set the initial step
    pub fn with_initial_step(mut self, step_id: impl Into<String>) -> Self {
        self.initial_step = Some(step_id.into());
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
}

impl PartialEq for Workflow {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.description == other.description
            && self.initial_step == other.initial_step
            && self.metadata == other.metadata
    }
}

impl Eq for Workflow {}

/// A workflow transition edge (domain model)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct WorkflowTransition {
    /// Unique identifier
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// Source workflow ID
    pub from_workflow: String,

    /// Target workflow ID
    pub to_workflow: String,

    /// Human-readable label
    pub label: String,

    /// Optional target step ID in the target workflow
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_step: Option<String>,

    /// Creation timestamp
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<DateTime<Utc>>,
}

impl WorkflowTransition {
    /// Create a new transition
    pub fn new(
        from_workflow: impl Into<String>,
        to_workflow: impl Into<String>,
        label: impl Into<String>,
    ) -> Self {
        Self {
            id: None,
            from_workflow: from_workflow.into(),
            to_workflow: to_workflow.into(),
            label: label.into(),
            target_step: None,
            created_at: None,
        }
    }

    /// Set the target step
    pub fn with_target_step(mut self, step: impl Into<String>) -> Self {
        self.target_step = Some(step.into());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_new_and_builders() {
        let wf = Workflow::new("Dev")
            .with_description("Development workflow")
            .with_order(2)
            .with_metadata("key", "value")
            .with_initial_step("step1");

        assert_eq!(wf.name, "Dev");
        assert_eq!(wf.description.as_deref(), Some("Development workflow"));
        assert_eq!(wf.order, 2);
        assert_eq!(wf.metadata.get("key").unwrap(), "value");
        assert_eq!(wf.initial_step.as_deref(), Some("step1"));
    }

    #[test]
    fn workflow_partial_eq_ignores_timestamps() {
        let a = Workflow::new("A").with_description("d");
        let b = Workflow::new("A").with_description("d");
        assert_eq!(a, b);

        let c = Workflow::new("B");
        assert_ne!(a, c);
    }

    // ─── WorkflowTransition ─────────────────────────────────────────

    #[test]
    fn workflow_transition_new_and_builders() {
        let t = WorkflowTransition::new("wf1", "wf2", "on_done").with_target_step("step1");
        assert_eq!(t.from_workflow, "wf1");
        assert_eq!(t.to_workflow, "wf2");
        assert_eq!(t.label, "on_done");
        assert_eq!(t.target_step.as_deref(), Some("step1"));
    }

    // ─── Kanban column ───────────────────────────────────────────────

    #[test]
    fn workflow_kanban_column_defaults_to_none() {
        let wf = Workflow::new("W");
        assert!(wf.kanban_column.is_none());
    }

    #[test]
    fn workflow_with_kanban_column_builder() {
        let wf = Workflow::new("W").with_kanban_column("In Progress");
        assert_eq!(wf.kanban_column, Some("In Progress".to_string()));
    }

    #[test]
    fn workflow_serde_roundtrip_with_kanban_column() {
        let wf = Workflow::new("Test")
            .with_kanban_column("In Progress")
            .with_description("A workflow");
        let json_str = serde_json::to_string(&wf).unwrap();
        let deserialized: Workflow = serde_json::from_str(&json_str).unwrap();
        assert_eq!(deserialized.name, "Test");
        assert_eq!(deserialized.kanban_column, Some("In Progress".to_string()));
        assert_eq!(deserialized.description, Some("A workflow".to_string()));
    }

    #[test]
    fn workflow_serde_roundtrip_without_kanban_column() {
        let wf = Workflow::new("Test");
        let json_str = serde_json::to_string(&wf).unwrap();
        let deserialized: Workflow = serde_json::from_str(&json_str).unwrap();
        assert!(deserialized.kanban_column.is_none());
    }

    // ─── is_default ─────────────────────────────────────────────────

    #[test]
    fn workflow_is_default_defaults_to_false() {
        let wf = Workflow::new("W");
        assert!(!wf.is_default);
    }

    #[test]
    fn workflow_with_is_default_builder() {
        let wf = Workflow::new("W").with_is_default(true);
        assert!(wf.is_default);
    }

    #[test]
    fn workflow_serde_roundtrip_with_is_default() {
        let wf = Workflow::new("Test")
            .with_is_default(true)
            .with_description("A workflow");
        let json_str = serde_json::to_string(&wf).unwrap();
        let deserialized: Workflow = serde_json::from_str(&json_str).unwrap();
        assert_eq!(deserialized.name, "Test");
        assert!(deserialized.is_default);
        assert_eq!(deserialized.description, Some("A workflow".to_string()));
    }

    #[test]
    fn workflow_serde_roundtrip_without_is_default() {
        let wf = Workflow::new("Test");
        let json_str = serde_json::to_string(&wf).unwrap();
        let deserialized: Workflow = serde_json::from_str(&json_str).unwrap();
        assert!(!deserialized.is_default);
    }
}
