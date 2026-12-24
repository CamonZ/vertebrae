use crate::id::{SessionLogId, StepExecutionId, TaskId, TaskRunId, WorkflowId};
use crate::models::{ExecutionStatus, Level, TaskRun};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct RunLogPage {
    pub task_run: TaskRun,
    pub entries: Vec<RunLogEntry>,
    pub has_more: bool,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct RunLogEntry {
    #[serde(deserialize_with = "crate::models::StepExecution::deserialize_history")]
    pub step_execution: crate::models::StepExecution,
    pub session_log: RunHistoryLog,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct RunHistoryLog {
    pub id: SessionLogId,
    pub step_execution_id: StepExecutionId,
    pub content: Option<String>,
    pub content_bytes: i32,
    pub oversized: bool,
    pub format: String,
    pub logical_key: Option<String>,
    pub item_started_at: Option<DateTime<Utc>>,
    pub inserted_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Largest run-history page Sacrum serves.
pub const TASK_RUN_HISTORY_PAGE_MAX: usize = 200;

/// Position in a project's run history, ordered by `updated_at` and then
/// `id`, both descending. A page starts strictly after it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct TaskRunHistoryCursor {
    pub updated_at: DateTime<Utc>,
    pub id: TaskRunId,
}

/// One run-history request for the active project. `limit` defaults to
/// Sacrum's 50.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskRunHistoryQuery {
    pub after: Option<TaskRunHistoryCursor>,
    pub limit: Option<usize>,
    /// Include runs of completed tasks and runs that finished `completed` or
    /// `stopped`.
    pub include_completed: bool,
    /// Run or task id prefix, or task title substring; case-insensitive.
    pub search: Option<String>,
}

/// The task fields needed to label and group a history run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct TaskRunHistoryTask {
    pub id: TaskId,
    pub title: String,
    #[serde(deserialize_with = "crate::models::wire::level")]
    pub level: Level,
    pub parent_id: Option<TaskId>,
    pub workflow_id: Option<WorkflowId>,
    pub workflow_name: Option<String>,
    pub completed_at: Option<DateTime<Utc>>,
}

/// A history run with its task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct TaskRunHistoryEntry {
    pub task_run: TaskRun,
    pub task: TaskRunHistoryTask,
}

/// A page of project run history, most recently updated first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct TaskRunHistoryPage {
    pub entries: Vec<TaskRunHistoryEntry>,
    /// True when more entries follow the last one returned.
    pub has_more: bool,
    /// Matching entries hidden only by the completed filter; zero when
    /// completed history is included.
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub hidden_completed_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct TaskSubtreeRunTarget {
    pub task_id: TaskId,
    pub task_run_id: TaskRunId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct TaskSubtreeExecutionSummary {
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub total_runs: u64,
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub total_executions: u64,
    pub latest_run: Option<TaskSubtreeRunTarget>,
}

/// Event representing an execution mutation for cache invalidation
#[derive(Debug, Clone)]
pub enum ExecutionMutationEvent {
    /// Step execution was created
    ExecutionCreated {
        id: StepExecutionId,
        task_id: TaskId,
    },
    /// Step execution was updated
    ExecutionUpdated {
        id: StepExecutionId,
        task_id: TaskId,
    },
    /// Session log was added
    LogAdded {
        id: SessionLogId,
        execution_id: StepExecutionId,
    },
}

/// Callback for execution mutation events - fires after each mutation completes
pub type ExecutionMutationCallback = Arc<dyn Fn(ExecutionMutationEvent) + Send + Sync>;

/// Parameters for updating execution status with optional metrics.
///
/// Used by `update_execution_status` to report
/// status transitions along with optional output and usage data.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct UpdateExecutionStatusParams {
    /// The new execution status (required).
    pub status: ExecutionStatus,
    /// Optional output text.
    pub output: Option<String>,
    /// Optional input token count.
    pub input_tokens: Option<i64>,
    /// Optional output token count.
    pub output_tokens: Option<i64>,
    /// Optional cost in USD (as decimal string for precision).
    pub cost: Option<String>,
    /// Optional duration in milliseconds.
    pub duration_ms: Option<i64>,
    /// Optional resolved model name (e.g., `claude-sonnet-4-5`, `gpt-5`).
    pub model: Option<String>,
    /// Optional resolved provider ID (built-in such as `anthropic`, or a
    /// custom `[providers.<id>]` entry).
    pub model_provider: Option<String>,
    /// Optional harness that ran the execution (`claude`, `codex`, `typesafe`).
    pub harness: Option<String>,
    /// Optional provider conversation id the execution started or resumed.
    pub native_session_id: Option<String>,
}

/// Target used when requesting a durable TaskRun stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopRunTarget {
    /// Stop the active run for this task, if any.
    TaskId(TaskId),
    /// Stop this explicit TaskRun.
    TaskRunId(TaskRunId),
}

impl UpdateExecutionStatusParams {
    /// Create params with just a status.
    pub fn new(status: ExecutionStatus) -> Self {
        Self {
            status,
            output: None,
            input_tokens: None,
            output_tokens: None,
            cost: None,
            duration_ms: None,
            model: None,
            model_provider: None,
            harness: None,
            native_session_id: None,
        }
    }

    /// Set the output text.
    pub fn with_output(mut self, output: impl Into<String>) -> Self {
        self.output = Some(output.into());
        self
    }

    /// Set the input token count.
    pub fn with_input_tokens(mut self, tokens: i64) -> Self {
        self.input_tokens = Some(tokens);
        self
    }

    /// Set the output token count.
    pub fn with_output_tokens(mut self, tokens: i64) -> Self {
        self.output_tokens = Some(tokens);
        self
    }

    /// Set the cost in USD (as decimal string for precision).
    pub fn with_cost(mut self, cost: impl Into<String>) -> Self {
        self.cost = Some(cost.into());
        self
    }

    /// Set the duration in milliseconds.
    pub fn with_duration_ms(mut self, duration_ms: i64) -> Self {
        self.duration_ms = Some(duration_ms);
        self
    }

    /// Set the resolved model name. Blank/whitespace input is treated as unset.
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = non_blank(model.into());
        self
    }

    /// Set the resolved model provider (e.g., `anthropic`, `openai`).
    /// Blank/whitespace input is treated as unset.
    pub fn with_model_provider(mut self, provider: impl Into<String>) -> Self {
        self.model_provider = non_blank(provider.into());
        self
    }

    pub fn with_harness(mut self, harness: impl Into<String>) -> Self {
        self.harness = non_blank(harness.into());
        self
    }

    /// Set the provider conversation id. Blank input is treated as unset.
    pub fn with_native_session_id(mut self, id: impl Into<String>) -> Self {
        self.native_session_id = non_blank(id.into());
        self
    }
}

fn non_blank(value: String) -> Option<String> {
    if value.trim().is_empty() {
        None
    } else {
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_params_has_all_none_optional_fields() {
        let params = UpdateExecutionStatusParams::new(ExecutionStatus::InProgress);
        assert_eq!(params.status, ExecutionStatus::InProgress);
        assert!(params.output.is_none());
        assert!(params.input_tokens.is_none());
        assert!(params.output_tokens.is_none());
        assert!(params.cost.is_none());
        assert!(params.duration_ms.is_none());
        assert!(params.model.is_none());
        assert!(params.model_provider.is_none());
    }

    #[test]
    fn with_output_sets_output_field() {
        let params =
            UpdateExecutionStatusParams::new(ExecutionStatus::Completed).with_output("some output");
        assert_eq!(params.output.as_deref(), Some("some output"));
    }

    #[test]
    fn with_input_tokens_sets_field() {
        let params =
            UpdateExecutionStatusParams::new(ExecutionStatus::Completed).with_input_tokens(1500);
        assert_eq!(params.input_tokens, Some(1500));
    }

    #[test]
    fn with_output_tokens_sets_field() {
        let params =
            UpdateExecutionStatusParams::new(ExecutionStatus::Completed).with_output_tokens(800);
        assert_eq!(params.output_tokens, Some(800));
    }

    #[test]
    fn with_cost_sets_field() {
        let params =
            UpdateExecutionStatusParams::new(ExecutionStatus::Completed).with_cost("0.003");
        assert_eq!(params.cost.as_deref(), Some("0.003"));
    }

    #[test]
    fn with_duration_ms_sets_field() {
        let params =
            UpdateExecutionStatusParams::new(ExecutionStatus::Completed).with_duration_ms(5432);
        assert_eq!(params.duration_ms, Some(5432));
    }

    #[test]
    fn chaining_all_builders() {
        let params = UpdateExecutionStatusParams::new(ExecutionStatus::Completed)
            .with_output("done")
            .with_input_tokens(2000)
            .with_output_tokens(1000)
            .with_cost("0.05")
            .with_duration_ms(10000)
            .with_model("claude-sonnet-4-5")
            .with_model_provider("anthropic");

        assert_eq!(params.status, ExecutionStatus::Completed);
        assert_eq!(params.output.as_deref(), Some("done"));
        assert_eq!(params.input_tokens, Some(2000));
        assert_eq!(params.output_tokens, Some(1000));
        assert_eq!(params.cost.as_deref(), Some("0.05"));
        assert_eq!(params.duration_ms, Some(10000));
        assert_eq!(params.model.as_deref(), Some("claude-sonnet-4-5"));
        assert_eq!(params.model_provider.as_deref(), Some("anthropic"));
    }

    #[test]
    fn with_model_treats_blank_as_unset() {
        let params = UpdateExecutionStatusParams::new(ExecutionStatus::InProgress)
            .with_model("   ")
            .with_model_provider("");
        assert!(params.model.is_none());
        assert!(params.model_provider.is_none());
    }
}
