use serde::{Deserialize, Serialize};
use vertebrae_core::{SessionDirective, StepHarness};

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowExportStep {
    pub id: String,
    pub name: String,
    pub goal: Option<String>,
    pub step_type: Option<String>,
    #[serde(default)]
    pub harness: Option<StepHarness>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowExportStepTransition {
    pub id: String,
    pub to_step_id: String,
    pub label: Option<String>,
    #[serde(default)]
    pub session: Option<SessionDirective>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowExportTransition {
    pub id: String,
    pub to_workflow_id: String,
    pub target_step_id: Option<String>,
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowExportSnapshot {
    pub project_id: String,
    pub workflows: Vec<WorkflowExport>,
}
