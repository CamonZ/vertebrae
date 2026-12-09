//! Durable TaskRuns and their summaries, controls and traces.

use super::execution::{SessionLog, StepExecution};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Durable lifecycle status for a task workflow run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum TaskRunStatus {
    Queued,
    Executing,
    Waiting,
    Stopping,
    Stopped,
    Completed,
    Failed,
}

impl TaskRunStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskRunStatus::Queued => "queued",
            TaskRunStatus::Executing => "executing",
            TaskRunStatus::Waiting => "waiting",
            TaskRunStatus::Stopping => "stopping",
            TaskRunStatus::Stopped => "stopped",
            TaskRunStatus::Completed => "completed",
            TaskRunStatus::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "queued" => Some(TaskRunStatus::Queued),
            "executing" => Some(TaskRunStatus::Executing),
            "waiting" => Some(TaskRunStatus::Waiting),
            "stopping" => Some(TaskRunStatus::Stopping),
            "stopped" => Some(TaskRunStatus::Stopped),
            "completed" => Some(TaskRunStatus::Completed),
            "failed" => Some(TaskRunStatus::Failed),
            _ => None,
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self,
            TaskRunStatus::Queued
                | TaskRunStatus::Executing
                | TaskRunStatus::Waiting
                | TaskRunStatus::Stopping
        )
    }

    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            TaskRunStatus::Stopped | TaskRunStatus::Completed | TaskRunStatus::Failed
        )
    }

    pub fn is_stoppable(&self) -> bool {
        matches!(
            self,
            TaskRunStatus::Queued | TaskRunStatus::Executing | TaskRunStatus::Waiting
        )
    }
}

impl std::fmt::Display for TaskRunStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// A durable workflow run for a task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct TaskRun {
    /// Unique identifier.
    pub id: String,

    /// Task ID.
    pub task_id: String,

    /// Project ID.
    pub project_id: String,

    /// User ID, present in GraphQL responses that request it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,

    /// Durable run lifecycle status.
    pub status: TaskRunStatus,

    /// Effective maximum number of concurrent step attempts for this run's
    /// root TaskRun tree. `None` uses Sacrum's global execution-pool limit.
    #[serde(default)]
    pub max_concurrency: Option<i32>,

    /// When the run started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,

    /// When the run ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,

    /// When a stop was requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_requested_at: Option<DateTime<Utc>>,

    /// Latest step execution ID associated with the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_step_execution_id: Option<String>,

    /// Terminal outcome kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome_kind: Option<String>,

    /// Structured terminal outcome context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome_context: Option<serde_json::Value>,

    /// Parent task run ID for child workflow runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_task_run_id: Option<String>,

    /// Root task run ID for a trace tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_task_run_id: Option<String>,

    /// Step execution that triggered this child run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triggered_by_step_execution_id: Option<String>,

    /// Creation timestamp from Sacrum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inserted_at: Option<DateTime<Utc>>,

    /// Last update timestamp from Sacrum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
}

impl TaskRun {
    pub fn is_active(&self) -> bool {
        self.status.is_active()
    }

    pub fn is_terminal(&self) -> bool {
        self.status.is_terminal()
    }

    pub fn is_stoppable(&self) -> bool {
        self.status.is_stoppable()
    }
}

/// Compact TaskRun representation for list and control surfaces.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskRunSummary {
    pub id: String,
    pub task_id: String,
    pub status: TaskRunStatus,
    #[serde(default)]
    pub max_concurrency: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_step_execution_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_task_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_task_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triggered_by_step_execution_id: Option<String>,
}

impl From<&TaskRun> for TaskRunSummary {
    fn from(run: &TaskRun) -> Self {
        Self {
            id: run.id.clone(),
            task_id: run.task_id.clone(),
            status: run.status.clone(),
            max_concurrency: run.max_concurrency,
            started_at: run.started_at,
            ended_at: run.ended_at,
            latest_step_execution_id: run.latest_step_execution_id.clone(),
            parent_task_run_id: run.parent_task_run_id.clone(),
            root_task_run_id: run.root_task_run_id.clone(),
            triggered_by_step_execution_id: run.triggered_by_step_execution_id.clone(),
        }
    }
}

/// Server-derived controls for Run/Stop task actions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct TaskRunControls {
    #[serde(default)]
    pub runnable: bool,
    #[serde(default)]
    pub stoppable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_reason_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_run: Option<TaskRun>,
}

/// Trace tree for a root TaskRun, including child runs and related records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct TaskRunTrace {
    pub root_task_run_id: String,
    #[serde(default)]
    pub task_runs: Vec<TaskRun>,
    #[serde(default)]
    pub step_executions: Vec<StepExecution>,
    #[serde(default)]
    pub session_logs: Vec<SessionLog>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_run_rejects_unknown_status() {
        let run = serde_json::json!({
            "id": "run-1",
            "task_id": "task-1",
            "project_id": "project-1",
            "status": "running",
        });
        let error = serde_json::from_value::<TaskRun>(run).unwrap_err();
        assert!(
            error.to_string().contains("unknown variant `running`"),
            "{error}"
        );
    }

    #[test]
    fn task_run_status_parse_display_and_helpers() {
        assert_eq!(TaskRunStatus::parse("queued"), Some(TaskRunStatus::Queued));
        assert_eq!(
            TaskRunStatus::parse("executing"),
            Some(TaskRunStatus::Executing)
        );
        assert_eq!(
            TaskRunStatus::parse("waiting"),
            Some(TaskRunStatus::Waiting)
        );
        assert_eq!(
            TaskRunStatus::parse("stopping"),
            Some(TaskRunStatus::Stopping)
        );
        assert_eq!(
            TaskRunStatus::parse("stopped"),
            Some(TaskRunStatus::Stopped)
        );
        assert_eq!(
            TaskRunStatus::parse("completed"),
            Some(TaskRunStatus::Completed)
        );
        assert_eq!(TaskRunStatus::parse("failed"), Some(TaskRunStatus::Failed));
        assert_eq!(TaskRunStatus::parse("unknown"), None);

        assert_eq!(TaskRunStatus::Waiting.to_string(), "waiting");
        assert!(TaskRunStatus::Executing.is_active());
        assert!(TaskRunStatus::Stopping.is_active());
        assert!(!TaskRunStatus::Stopping.is_stoppable());
        assert!(TaskRunStatus::Completed.is_terminal());
    }

    #[test]
    fn task_run_deserializes_snake_case_lineage_fields() {
        let json = r#"{
            "id": "run-child",
            "task_id": "task-child",
            "project_id": "project-1",
            "user_id": "user-1",
            "status": "waiting",
            "max_concurrency": 3,
            "started_at": "2026-05-07T12:00:00Z",
            "ended_at": null,
            "stop_requested_at": null,
            "latest_step_execution_id": "exec-child",
            "outcome_kind": null,
            "outcome_context": {"retry_count": 1},
            "parent_task_run_id": "run-parent",
            "root_task_run_id": "run-root",
            "triggered_by_step_execution_id": "exec-parent",
            "inserted_at": "2026-05-07T12:00:00Z",
            "updated_at": "2026-05-07T12:01:00Z"
        }"#;

        let run: TaskRun = serde_json::from_str(json).expect("deserialize task run");

        assert_eq!(run.id, "run-child");
        assert_eq!(run.task_id, "task-child");
        assert_eq!(run.project_id, "project-1");
        assert_eq!(run.user_id.as_deref(), Some("user-1"));
        assert_eq!(run.status, TaskRunStatus::Waiting);
        assert_eq!(run.max_concurrency, Some(3));
        assert!(run.is_active());
        assert!(run.is_stoppable());
        assert_eq!(run.latest_step_execution_id.as_deref(), Some("exec-child"));
        assert_eq!(
            run.outcome_context
                .as_ref()
                .and_then(|context| context.get("retry_count"))
                .and_then(serde_json::Value::as_i64),
            Some(1)
        );
        assert_eq!(run.parent_task_run_id.as_deref(), Some("run-parent"));
        assert_eq!(run.root_task_run_id.as_deref(), Some("run-root"));
        assert_eq!(
            run.triggered_by_step_execution_id.as_deref(),
            Some("exec-parent")
        );
        assert!(run.started_at.is_some());
        assert!(run.inserted_at.is_some());
        assert!(run.updated_at.is_some());
    }

    #[test]
    fn task_run_trace_deserializes_snake_case_payload() {
        let json = r#"{
            "root_task_run_id": "run-root",
            "task_runs": [
                {
                    "id": "run-root",
                    "task_id": "task-root",
                    "project_id": "project-1",
                    "status": "executing",
                    "max_concurrency": 3,
                    "started_at": "2026-05-07T12:00:00Z",
                    "parent_task_run_id": null,
                    "root_task_run_id": null,
                    "triggered_by_step_execution_id": null
                },
                {
                    "id": "run-child",
                    "task_id": "task-child",
                    "project_id": "project-1",
                    "status": "queued",
                    "max_concurrency": 3,
                    "started_at": "2026-05-07T12:02:00Z",
                    "parent_task_run_id": "run-root",
                    "root_task_run_id": "run-root",
                    "triggered_by_step_execution_id": "exec-root"
                }
            ],
            "step_executions": [
                {
                    "id": "exec-root",
                    "task_id": "task-root",
                    "task_run_id": "run-root",
                    "workflow_id": "workflow-1",
                    "step_name": "wait_children",
                    "started_at": "2026-05-07T12:01:00Z",
                    "status": "completed"
                }
            ],
            "session_logs": [
                {
                    "id": "log-root",
                    "step_execution_id": "exec-root",
                    "content": "child scheduled",
                    "inserted_at": "2026-05-07T12:01:30Z",
                    "updated_at": "2026-05-07T12:01:30Z"
                }
            ]
        }"#;

        let trace: TaskRunTrace = serde_json::from_str(json).expect("deserialize trace");

        assert_eq!(trace.root_task_run_id, "run-root");
        assert_eq!(trace.task_runs.len(), 2);
        assert_eq!(trace.task_runs[0].max_concurrency, Some(3));
        assert_eq!(trace.task_runs[1].max_concurrency, Some(3));
        assert_eq!(trace.task_runs[0].parent_task_run_id, None);
        assert_eq!(
            trace.task_runs[1].parent_task_run_id.as_deref(),
            Some("run-root")
        );
        assert_eq!(
            trace.task_runs[1].root_task_run_id.as_deref(),
            Some("run-root")
        );
        assert_eq!(
            trace.task_runs[1].triggered_by_step_execution_id.as_deref(),
            Some("exec-root")
        );
        assert_eq!(trace.step_executions.len(), 1);
        assert_eq!(
            trace.step_executions[0].task_run_id.as_deref(),
            Some("run-root")
        );
        assert_eq!(trace.session_logs.len(), 1);
        assert_eq!(trace.session_logs[0].id.as_deref(), Some("log-root"));
        assert_eq!(trace.session_logs[0].content, "child scheduled");
    }
}
