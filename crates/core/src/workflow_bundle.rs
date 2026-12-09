use std::collections::HashMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::StepHarness;
use crate::id::WorkflowId;
use crate::models::{SessionMode, StepType, Workflow};

mod route;
#[cfg(test)]
mod tests;
mod validation;

pub use route::{RouteTargetRefs, symbolize_route_config, symbolize_wait_children_config};
pub use validation::ManifestValidationError;

pub type WorkflowRef = String;

pub type StepRef = String;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepAddress {
    pub workflow_ref: WorkflowRef,
    pub step_ref: StepRef,
}

impl StepAddress {
    pub fn new(workflow_ref: impl Into<String>, step_ref: impl Into<String>) -> Self {
        Self {
            workflow_ref: workflow_ref.into(),
            step_ref: step_ref.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowManifest {
    pub workflow_ref: WorkflowRef,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub display_order: i32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_default: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kanban_column: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub factory_name: Option<String>,
    // Opaque Sacrum metadata: only the top-level value must be an object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_step: Option<StepAddress>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<StepManifest>,
}

impl WorkflowManifest {
    pub fn new(workflow_ref: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            workflow_ref: workflow_ref.into(),
            name: name.into(),
            description: None,
            display_order: 0,
            is_default: false,
            kanban_column: None,
            factory_name: None,
            metadata: None,
            initial_step: None,
            steps: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepManifest {
    pub step_ref: StepRef,
    pub name: String,
    pub goal: Option<String>,
    pub step_type: StepType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<StepHarness>,
    pub step_order: i32,
    pub persistence_options: Option<Value>,
    pub config: Option<Value>,
}

impl StepManifest {
    pub fn new(step_ref: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            step_ref: step_ref.into(),
            name: name.into(),
            goal: None,
            step_type: StepType::default(),
            harness: None,
            step_order: 0,
            persistence_options: None,
            config: Some(serde_json::json!({"version": crate::models::STEP_CONFIG_VERSION})),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepEdge {
    pub from: StepAddress,
    pub to: StepAddress,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<StepEdgeSession>,
}

/// A step edge's session directive. The conversation step is named by
/// `step_ref` within the edge's workflow; a persisted `step_id` is not
/// portable and is rejected as an unknown field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepEdgeSession {
    pub mode: SessionMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_ref: Option<StepRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowEdge {
    pub from_workflow_ref: WorkflowRef,
    pub to_workflow_ref: WorkflowRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_step: Option<StepAddress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowBundleManifest {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workflows: Vec<WorkflowManifest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub step_edges: Vec<StepEdge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workflow_edges: Vec<WorkflowEdge>,
}

/// A destination workflow name that violates create-only import semantics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkflowBundleNameConflict {
    pub workflow_ref: WorkflowRef,
    pub name: String,
    pub reason: String,
    pub existing_workflow_id: Option<WorkflowId>,
}

pub type WorkflowBundle = WorkflowBundleManifest;

impl WorkflowBundleManifest {
    pub fn empty() -> Self {
        Self {
            workflows: Vec::new(),
            step_edges: Vec::new(),
            workflow_edges: Vec::new(),
        }
    }

    pub fn validate(&self) -> Result<(), ManifestValidationError> {
        validation::validate_bundle(self)
    }

    /// Find case-insensitive name conflicts for a create-only import.
    pub fn name_conflicts(
        &self,
        existing_workflows: &[Workflow],
    ) -> Vec<WorkflowBundleNameConflict> {
        let mut seen_names = HashMap::new();
        let mut conflicts = Vec::new();

        for workflow in &self.workflows {
            let normalized_name = workflow.name.to_lowercase();
            if let Some(previous_ref) =
                seen_names.insert(normalized_name.clone(), workflow.workflow_ref.clone())
            {
                conflicts.push(WorkflowBundleNameConflict {
                    workflow_ref: workflow.workflow_ref.clone(),
                    name: workflow.name.clone(),
                    reason: format!(
                        "duplicate workflow name in bundle (already requested by ref {:?})",
                        previous_ref
                    ),
                    existing_workflow_id: None,
                });
            }

            if let Some(existing) = existing_workflows
                .iter()
                .find(|existing| existing.name.to_lowercase() == normalized_name)
            {
                conflicts.push(WorkflowBundleNameConflict {
                    workflow_ref: workflow.workflow_ref.clone(),
                    name: workflow.name.clone(),
                    reason: "workflow name already exists in destination".to_string(),
                    existing_workflow_id: existing.id,
                });
            }
        }

        conflicts
    }

    pub fn canonicalize(&self) -> Self {
        let mut canonical = self.clone();
        for workflow in &mut canonical.workflows {
            workflow.steps.sort_by(|left, right| {
                (left.step_order, &left.step_ref).cmp(&(right.step_order, &right.step_ref))
            });
        }
        canonical.workflows.sort_by(|left, right| {
            (left.display_order, &left.workflow_ref)
                .cmp(&(right.display_order, &right.workflow_ref))
        });
        canonical.step_edges.sort_by(|left, right| {
            (&left.from, &left.to, &left.label).cmp(&(&right.from, &right.to, &right.label))
        });
        canonical.workflow_edges.sort_by(|left, right| {
            (
                &left.from_workflow_ref,
                &left.to_workflow_ref,
                &left.destination_step,
                &left.label,
            )
                .cmp(&(
                    &right.from_workflow_ref,
                    &right.to_workflow_ref,
                    &right.destination_step,
                    &right.label,
                ))
        });
        canonical
    }

    pub fn canonical_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(&self.canonicalize())
    }
}

#[derive(Debug)]
pub enum ManifestError {
    Json(serde_json::Error),
    InvalidField(ManifestValidationError),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => write!(formatter, "invalid workflow bundle JSON: {error}"),
            Self::InvalidField(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ManifestError {}

pub fn parse_manifest(input: &str) -> Result<WorkflowBundleManifest, ManifestError> {
    let value: Value = serde_json::from_str(input).map_err(ManifestError::Json)?;
    if let Some(workflows) = value.get("workflows").and_then(Value::as_array) {
        for (workflow_index, workflow) in workflows.iter().enumerate() {
            if let Some(steps) = workflow.get("steps").and_then(Value::as_array) {
                for (step_index, step) in steps.iter().enumerate() {
                    for field in ["goal", "persistence_options", "config"] {
                        if step.get(field).is_none() {
                            return Err(ManifestError::InvalidField(ManifestValidationError::new(
                                format!("workflows[{workflow_index}].steps[{step_index}].{field}"),
                                "field is required",
                            )));
                        }
                    }
                }
            }
        }
    }
    let manifest: WorkflowBundleManifest =
        serde_path_to_error::deserialize(value).map_err(|error| {
            let path = error.path().to_string();
            let path = if path.is_empty() { "$" } else { &path };
            ManifestError::InvalidField(ManifestValidationError::new(
                path,
                error.inner().to_string(),
            ))
        })?;
    manifest.validate().map_err(ManifestError::InvalidField)?;
    Ok(manifest)
}

fn is_zero(value: &i32) -> bool {
    *value == 0
}

fn is_false(value: &bool) -> bool {
    !*value
}
