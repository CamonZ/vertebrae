//! Workflow definitions and transitions.

use super::wire;
use crate::id::{StepId, WorkflowId, WorkflowTransitionId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A workflow definition (domain model)
// Deserialization goes through `WorkflowFields`, which also reads Sacrum's
// workflow payload.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Workflow {
    /// Unique identifier
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<WorkflowId>,

    /// Workflow name
    pub name: String,

    /// Optional description
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,

    /// Initial step ID
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial_step: Option<StepId>,

    /// Additional metadata
    #[serde(default)]
    pub metadata: HashMap<String, String>,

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
            metadata: HashMap::new(),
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
    pub fn with_initial_step(mut self, step_id: StepId) -> Self {
        self.initial_step = Some(step_id);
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

/// Field decoder for [`Workflow`]. Reads both the serialized core shape and
/// Sacrum's workflow payload: `initial_step_id`, `display_order` and
/// `inserted_at` name the initial step, order and creation time, scalars may
/// be null, `metadata` is a JSON object whose string values are kept, and
/// transitions omit their source workflow, which is this workflow.
#[derive(Deserialize)]
struct WorkflowFields {
    #[serde(default)]
    id: Option<WorkflowId>,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, alias = "initial_step_id")]
    initial_step: Option<StepId>,
    #[serde(default, deserialize_with = "wire::string_map")]
    metadata: HashMap<String, String>,
    #[serde(
        default,
        alias = "display_order",
        deserialize_with = "wire::null_as_default"
    )]
    order: i32,
    #[serde(default, deserialize_with = "wire::null_as_default")]
    is_default: bool,
    #[serde(default)]
    kanban_column: Option<String>,
    #[serde(default)]
    factory_name: Option<String>,
    #[serde(default, deserialize_with = "wire::null_as_default")]
    transitions: Vec<WorkflowTransitionFields>,
    #[serde(default, alias = "inserted_at")]
    created_at: Option<DateTime<Utc>>,
    #[serde(default)]
    updated_at: Option<DateTime<Utc>>,
}

impl<'de> Deserialize<'de> for Workflow {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let fields = WorkflowFields::deserialize(deserializer)?;
        let transitions = fields
            .transitions
            .into_iter()
            .map(|transition| transition.resolve(fields.id))
            .collect::<Result<_, _>>()?;

        Ok(Workflow {
            id: fields.id,
            name: fields.name,
            description: fields.description,
            initial_step: fields.initial_step,
            metadata: fields.metadata,
            order: fields.order,
            is_default: fields.is_default,
            kanban_column: fields.kanban_column,
            factory_name: fields.factory_name,
            transitions,
            created_at: fields.created_at,
            updated_at: fields.updated_at,
        })
    }
}

/// A workflow transition edge (domain model)
// Deserialization goes through `WorkflowTransitionFields`, which also reads
// Sacrum's transition payload.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct WorkflowTransition {
    /// Unique identifier
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<WorkflowTransitionId>,

    /// Source workflow ID
    pub from_workflow: WorkflowId,

    /// Target workflow ID
    pub to_workflow: WorkflowId,

    /// Human-readable label
    pub label: String,

    /// Optional target step ID in the target workflow
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_step: Option<StepId>,

    /// Creation timestamp
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<DateTime<Utc>>,
}

/// Field decoder for [`WorkflowTransition`]. Sacrum names the endpoints
/// `from_workflow_id`/`to_workflow_id`/`target_step_id`, omits the source
/// when the transition is nested in its workflow and may send a null label.
#[derive(Deserialize)]
struct WorkflowTransitionFields {
    #[serde(default)]
    id: Option<WorkflowTransitionId>,
    #[serde(default, alias = "from_workflow_id")]
    from_workflow: Option<WorkflowId>,
    #[serde(alias = "to_workflow_id")]
    to_workflow: WorkflowId,
    #[serde(default, deserialize_with = "wire::null_as_default")]
    label: String,
    #[serde(default, alias = "target_step_id")]
    target_step: Option<StepId>,
    #[serde(default, alias = "inserted_at")]
    created_at: Option<DateTime<Utc>>,
}

impl<'de> Deserialize<'de> for WorkflowTransition {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        WorkflowTransitionFields::deserialize(deserializer)?.resolve(None)
    }
}

impl WorkflowTransitionFields {
    fn resolve<E: serde::de::Error>(
        self,
        enclosing_workflow: Option<WorkflowId>,
    ) -> Result<WorkflowTransition, E> {
        let from_workflow = self
            .from_workflow
            .or(enclosing_workflow)
            .ok_or_else(|| E::missing_field("from_workflow"))?;
        Ok(WorkflowTransition {
            id: self.id,
            from_workflow,
            to_workflow: self.to_workflow,
            label: self.label,
            target_step: self.target_step,
            created_at: self.created_at,
        })
    }
}

impl WorkflowTransition {
    /// Create a new transition
    pub fn new(
        from_workflow: WorkflowId,
        to_workflow: WorkflowId,
        label: impl Into<String>,
    ) -> Self {
        Self {
            id: None,
            from_workflow,
            to_workflow,
            label: label.into(),
            target_step: None,
            created_at: None,
        }
    }

    /// Set the target step
    pub fn with_target_step(mut self, step: StepId) -> Self {
        self.target_step = Some(step);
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
            .with_initial_step(crate::Id::fixture("step1"));

        assert_eq!(wf.name, "Dev");
        assert_eq!(wf.description.as_deref(), Some("Development workflow"));
        assert_eq!(wf.order, 2);
        assert_eq!(wf.metadata.get("key").unwrap(), "value");
        assert_eq!(wf.initial_step, Some(crate::Id::fixture("step1")));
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
        let t = WorkflowTransition::new(
            crate::Id::fixture("wf1"),
            crate::Id::fixture("wf2"),
            "on_done",
        )
        .with_target_step(crate::Id::fixture("step1"));
        assert_eq!(t.from_workflow, crate::Id::fixture("wf1"));
        assert_eq!(t.to_workflow, crate::Id::fixture("wf2"));
        assert_eq!(t.label, "on_done");
        assert_eq!(t.target_step, Some(crate::Id::fixture("step1")));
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
