//! What a TaskRun did and what each of its step executions ran with.
//!
//! Sacrum keeps this history when the workflow, checkout or artifacts change
//! later, so none of it may be completed from current definitions.

use crate::id::{ArtifactId, StepExecutionId, StepId, TaskId, TaskRunId, WorkflowId};
use crate::models::{ExecutionStatus, StepType, TaskRun};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Runs of one tree, newest first by creation. Later updates never move a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct RunTreePage {
    pub runs: Vec<TaskRun>,
    /// Where older runs continue; absent on the last page.
    pub next_cursor: Option<String>,
}

/// Step executions of one run, newest first by creation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct RunExecutionsPage {
    pub run: TaskRun,
    pub executions: Vec<RunExecution>,
    /// Where older executions continue; absent on the last page.
    pub next_cursor: Option<String>,
}

/// One visit to a step. Returning to the step later is another execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct RunExecution {
    pub id: StepExecutionId,
    pub task_id: TaskId,
    pub task_run_id: TaskRunId,
    /// Absent once the workflow was deleted.
    pub workflow_id: Option<WorkflowId>,
    /// Absent once the step was deleted.
    pub step_id: Option<StepId>,
    pub step_name: String,
    pub step_type: StepType,
    #[serde(deserialize_with = "crate::models::wire::execution_status")]
    pub status: ExecutionStatus,
    /// 1 for a new visit to the step, increasing with each retry of a failure.
    pub attempt: u32,
    /// The failed execution this one retries.
    pub retry_of_execution_id: Option<StepExecutionId>,
    pub model: Option<String>,
    pub model_provider: Option<String>,
    pub harness: Option<String>,
    #[cfg_attr(feature = "specta", specta(type = Option<f64>))]
    pub duration_ms: Option<u64>,
    pub inserted_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A value captured when a step ran, or why there is none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Evidence<T> {
    Recorded {
        value: T,
    },
    /// This type of step never has the value.
    NotApplicable,
    /// Nothing was captured, or not yet.
    NotRecorded,
}

/// What one step execution ran with and produced, with credentials masked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct StepEvidence {
    pub execution: RunExecution,
    /// True when a credential was masked in the config, prompt or routing.
    pub redacted: bool,
    /// The step config the execution used, with its templates rendered.
    pub config: Evidence<Value>,
    /// The instructions within that config: a prompt, question or script.
    pub prompt: Evidence<String>,
    pub session: Evidence<SessionEvidence>,
    pub native_session_id: Evidence<String>,
    pub routing: Evidence<RoutingEvidence>,
    /// The commit the location's checkout last reported before dispatch. It is
    /// not the HEAD of the task's worktree.
    pub source_revision: Evidence<String>,
    /// Artifact versions the execution wrote.
    pub artifacts: Evidence<Vec<ArtifactVersion>>,
}

/// How an execution entered its provider conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct SessionEvidence {
    /// The provider conversation resumed or forked; absent for a new one.
    pub resume_session_id: Option<String>,
    /// The execution that started the conversation.
    pub conversation_root_execution_id: StepExecutionId,
    pub forked_from_execution_id: Option<StepExecutionId>,
}

/// The decision of a route step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct RoutingEvidence {
    pub mode: String,
    pub config_version: Option<i32>,
    pub matched_rule_id: Option<String>,
    pub used_default: Option<bool>,
    pub source_execution_id: StepExecutionId,
    pub destination: Option<RouteDestination>,
    /// The input values the rules read.
    pub context: Option<Value>,
    pub session: Option<Value>,
    pub handoff: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RouteDestination {
    Step { step_id: StepId },
    Workflow { workflow_id: WorkflowId },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ArtifactVersion {
    pub artifact_id: ArtifactId,
    pub revision: i32,
    pub filename: String,
    pub written_at: DateTime<Utc>,
}

/// The stored content of one artifact version. Later writes never change it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ArtifactRevision {
    pub artifact_id: ArtifactId,
    pub revision: i32,
    pub filename: String,
    pub body: String,
    pub written_at: DateTime<Utc>,
    /// Absent when no execution is known to have written the version.
    pub producing_execution_id: Option<StepExecutionId>,
}

impl Evidence<String> {
    /// The instructions within a recorded config of `step_type`.
    pub fn prompt_of(step_type: &StepType, config: &Evidence<Value>) -> Self {
        let field = match step_type {
            StepType::LlmInference => "prompt",
            StepType::HumanInput => "question",
            StepType::Execute => "script",
            StepType::StructuredInference
            | StepType::Route
            | StepType::WaitChildren
            | StepType::Stop
            | StepType::Finish => return Evidence::NotApplicable,
            StepType::Unsupported(_) => return Evidence::NotRecorded,
        };

        match config {
            Evidence::Recorded { value } => match value.get(field).and_then(Value::as_str) {
                Some(prompt) => Evidence::Recorded {
                    value: prompt.to_string(),
                },
                None => Evidence::NotRecorded,
            },
            Evidence::NotApplicable => Evidence::NotApplicable,
            Evidence::NotRecorded => Evidence::NotRecorded,
        }
    }
}
