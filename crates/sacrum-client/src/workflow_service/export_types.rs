//! Sacrum wire types for workflow export queries.

use serde::{Deserialize, Serialize};
use vertebrae_core::{SessionDirective, StepHarness};

/// A complete workflow graph returned by the workflow export queries.
///
/// This is intentionally separate from the core
/// [`Workflow`](vertebrae_core::Workflow) model, which keeps only string
/// metadata and omits steps. Export data must retain the Sacrum wire
/// representation, including arbitrary JSON and nullable fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowExport {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub is_default: Option<bool>,
    pub display_order: Option<i32>,
    pub metadata: Option<serde_json::Value>,
    pub initial_step_id: Option<String>,
    pub kanban_column: Option<String>,
    pub factory_name: Option<String>,
    pub project_id: String,
    pub workflow_steps: Vec<WorkflowExportStep>,
    pub transitions: Vec<WorkflowExportTransition>,
    pub inserted_at: Option<String>,
    pub updated_at: Option<String>,
}

/// A full workflow step returned by a workflow export query.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowExportStep {
    pub id: String,
    pub name: String,
    pub goal: Option<String>,
    pub step_type: Option<String>,
    #[serde(default)]
    pub harness: Option<StepHarness>,
    /// `step_type`-specific config object; null for config-less types.
    pub config: Option<serde_json::Value>,
    pub persistence_options: Option<serde_json::Value>,
    pub step_order: i32,
    pub workflow_id: String,
    pub project_id: String,
    pub transitions: Vec<WorkflowExportStepTransition>,
    pub inserted_at: Option<String>,
    pub updated_at: Option<String>,
}

impl WorkflowExportStep {
    /// A non-null field of the step's config object.
    pub fn config_field(&self, key: &str) -> Option<&serde_json::Value> {
        self.config
            .as_ref()
            .and_then(|config| config.get(key))
            .filter(|value| !value.is_null())
    }

    pub fn prompt(&self) -> Option<&str> {
        self.config_field("prompt")
            .and_then(serde_json::Value::as_str)
    }
}

/// An intra-workflow edge in an exported workflow graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowExportStepTransition {
    pub id: String,
    pub to_step_id: String,
    pub label: Option<String>,
    #[serde(default)]
    pub session: Option<SessionDirective>,
}

/// An inter-workflow edge in an exported workflow graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowExportTransition {
    pub id: String,
    pub to_workflow_id: String,
    pub target_step_id: Option<String>,
    pub label: Option<String>,
}

/// A lossless workflow graph snapshot for one workflow or an entire project.
///
/// The server's workflow/step order is retained as received. Canonical
/// ordering and portable reference assignment belong to the bundle boundary,
/// not this Sacrum wire snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowExportSnapshot {
    pub project_id: String,
    pub workflows: Vec<WorkflowExport>,
}
