//! Durable TaskRuns and their summaries, controls and traces.

use super::admission::{AdmissionDiagnosis, reported};
use super::execution::{SessionLog, StepExecution};
use crate::id::{ProjectId, StepExecutionId, TaskId, TaskRunId, UserId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Durable lifecycle status for a task workflow run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
    pub id: TaskRunId,

    /// Task ID.
    pub task_id: TaskId,

    /// Project ID.
    pub project_id: ProjectId,

    /// User ID, present in GraphQL responses that request it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<UserId>,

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
    pub latest_step_execution_id: Option<StepExecutionId>,

    /// Terminal outcome kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome_kind: Option<String>,

    /// Structured terminal outcome context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome_context: Option<serde_json::Value>,

    /// Parent task run ID for child workflow runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_task_run_id: Option<TaskRunId>,

    /// Root task run ID for a trace tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_task_run_id: Option<TaskRunId>,

    /// Step execution that triggered this child run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triggered_by_step_execution_id: Option<StepExecutionId>,

    /// Location that executes this attempt. Set once when the run is placed;
    /// absent before placement and from responses that do not request it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_location_id: Option<uuid::Uuid>,

    /// Daemon that executes this attempt, recorded with `actual_location_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_daemon_id: Option<uuid::Uuid>,

    /// Why the run could not start at Sacrum's last check. Null when nothing
    /// stands in its way; absent when unknown, as in live events and from a
    /// Sacrum that predates diagnoses.
    #[serde(
        default,
        deserialize_with = "reported",
        skip_serializing_if = "Option::is_none"
    )]
    pub admission_diagnosis: Option<Option<Box<AdmissionDiagnosis>>>,

    /// Creation timestamp from Sacrum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inserted_at: Option<DateTime<Utc>>,

    /// Last update timestamp from Sacrum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunState {
    Queued,
    Executing {
        started_at: Option<DateTime<Utc>>,
        latest_step_execution_id: Option<StepExecutionId>,
    },
    Waiting {
        started_at: Option<DateTime<Utc>>,
        latest_step_execution_id: Option<StepExecutionId>,
    },
    Stopping {
        stop_requested_at: Option<DateTime<Utc>>,
    },
    Stopped {
        ended_at: Option<DateTime<Utc>>,
        outcome_kind: Option<String>,
        outcome_context: Option<serde_json::Value>,
    },
    Completed {
        ended_at: Option<DateTime<Utc>>,
        outcome_kind: Option<String>,
        outcome_context: Option<serde_json::Value>,
    },
    Failed {
        ended_at: Option<DateTime<Utc>>,
        outcome_kind: Option<String>,
        outcome_context: Option<serde_json::Value>,
    },
}

impl TaskRun {
    pub fn state(&self) -> RunState {
        match self.status {
            TaskRunStatus::Queued => RunState::Queued,
            TaskRunStatus::Executing => RunState::Executing {
                started_at: self.started_at,
                latest_step_execution_id: self.latest_step_execution_id,
            },
            TaskRunStatus::Waiting => RunState::Waiting {
                started_at: self.started_at,
                latest_step_execution_id: self.latest_step_execution_id,
            },
            TaskRunStatus::Stopping => RunState::Stopping {
                stop_requested_at: self.stop_requested_at,
            },
            TaskRunStatus::Stopped => RunState::Stopped {
                ended_at: self.ended_at,
                outcome_kind: self.outcome_kind.clone(),
                outcome_context: self.outcome_context.clone(),
            },
            TaskRunStatus::Completed => RunState::Completed {
                ended_at: self.ended_at,
                outcome_kind: self.outcome_kind.clone(),
                outcome_context: self.outcome_context.clone(),
            },
            TaskRunStatus::Failed => RunState::Failed {
                ended_at: self.ended_at,
                outcome_kind: self.outcome_kind.clone(),
                outcome_context: self.outcome_context.clone(),
            },
        }
    }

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
    pub id: TaskRunId,
    pub task_id: TaskId,
    pub status: TaskRunStatus,
    #[serde(default)]
    pub max_concurrency: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_step_execution_id: Option<StepExecutionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_task_run_id: Option<TaskRunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_task_run_id: Option<TaskRunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triggered_by_step_execution_id: Option<StepExecutionId>,
}

impl From<&TaskRun> for TaskRunSummary {
    fn from(run: &TaskRun) -> Self {
        Self {
            id: run.id,
            task_id: run.task_id,
            status: run.status,
            max_concurrency: run.max_concurrency,
            started_at: run.started_at,
            ended_at: run.ended_at,
            latest_step_execution_id: run.latest_step_execution_id,
            parent_task_run_id: run.parent_task_run_id,
            root_task_run_id: run.root_task_run_id,
            triggered_by_step_execution_id: run.triggered_by_step_execution_id,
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
    pub root_task_run_id: TaskRunId,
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
    use hegel::generators as gs;

    #[test]
    fn task_run_rejects_unknown_status() {
        let run = serde_json::json!({
            "id": crate::fixture_id("run-1"),
            "task_id": crate::fixture_id("task-1"),
            "project_id": crate::fixture_id("project-1"),
            "status": "running",
        });
        let error = serde_json::from_value::<TaskRun>(run).unwrap_err();
        assert!(
            error.to_string().contains("unknown variant `running`"),
            "{error}"
        );
    }

    #[hegel::test(test_cases = 256)]
    fn task_run_status_round_trips_and_state_matches(tc: hegel::TestCase) {
        let status = tc.draw(hegel::generators::sampled_from(vec![
            TaskRunStatus::Queued,
            TaskRunStatus::Executing,
            TaskRunStatus::Waiting,
            TaskRunStatus::Stopping,
            TaskRunStatus::Stopped,
            TaskRunStatus::Completed,
            TaskRunStatus::Failed,
        ]));
        assert_eq!(TaskRunStatus::parse(status.as_str()), Some(status));
        assert_eq!(status.to_string(), status.as_str());
        assert_eq!(status.is_active(), !status.is_terminal());
        let run: TaskRun = serde_json::from_value(serde_json::json!({
            "id": crate::fixture_id("run-prop"),
            "task_id": crate::fixture_id("task-prop"),
            "project_id": crate::fixture_id("proj-prop"),
            "status": status.as_str(),
        }))
        .unwrap();
        let state_json = serde_json::to_value(run.state()).unwrap();
        assert_eq!(&state_json["type"], &serde_json::json!(status.as_str()));
    }

    #[hegel::test(test_cases = 256)]
    fn task_run_round_trips_generated_placement_ids(tc: hegel::TestCase) {
        let location = tc.draw(gs::optional(gs::integers::<u128>()));
        let daemon = tc.draw(gs::optional(gs::integers::<u128>()));

        let mut wire = serde_json::json!({
            "id": crate::fixture_id("run-prop"),
            "task_id": crate::fixture_id("task-prop"),
            "project_id": crate::fixture_id("proj-prop"),
            "status": "executing",
            "max_concurrency": null,
        });

        for (field, raw) in [
            ("actual_location_id", location),
            ("actual_daemon_id", daemon),
        ] {
            if let Some(raw) = raw {
                wire[field] = canonical_uuid_text(raw).into();
            }
        }

        let run: TaskRun = serde_json::from_value(wire.clone()).unwrap();

        assert_eq!(run.actual_location_id.map(|id| id.as_u128()), location);
        assert_eq!(run.actual_daemon_id.map(|id| id.as_u128()), daemon);
        assert_eq!(serde_json::to_value(run).unwrap(), wire);
    }

    fn queued_run(diagnosis: Option<serde_json::Value>) -> serde_json::Value {
        let mut run = serde_json::json!({
            "id": crate::fixture_id("run"), "task_id": crate::fixture_id("task"),
            "project_id": crate::fixture_id("project"),
            "status": "queued", "max_concurrency": null,
        });
        if let Some(diagnosis) = diagnosis {
            run["admission_diagnosis"] = diagnosis;
        }
        run
    }

    #[hegel::test(test_cases = 256)]
    fn a_diagnosis_survives_without_a_step_and_apart_from_none(tc: hegel::TestCase) {
        let (sacrums, ours) = tc.draw(gs::sampled_from(vec![
            ("DEPENDENCY", "dependency"),
            ("OWNER_CONFLICT", "owner_conflict"),
            ("MISSING_EVIDENCE", "missing_evidence"),
            ("HEALTH", "health"),
            ("CAPACITY", "capacity"),
            ("INTERNAL", "internal"),
            ("ADDED_LATER", "unrecognized"),
        ]));
        let uuid = || gs::optional(gs::integers::<u128>());
        let machine = |id: Option<u128>| id.map(canonical_uuid_text);
        let blockers: Vec<String> = tc
            .draw(gs::vecs(gs::integers::<u128>()).max_size(3))
            .into_iter()
            .map(canonical_uuid_text)
            .collect();
        let mut wire = serde_json::json!({
            "code": tc.draw(gs::text()),
            "category": sacrums,
            "assigned_daemon_id": machine(tc.draw(uuid())),
            "assigned_location_id": machine(tc.draw(uuid())),
            "expected_daemon_id": machine(tc.draw(uuid())),
            "expected_location_id": machine(tc.draw(uuid())),
            "pinned_location_id": machine(tc.draw(uuid())),
            "blocker_task_ids": blockers,
            "next_action": tc.draw(gs::text()),
            "automatic_retry": tc.draw(gs::booleans()),
            "recorded_at": "2027-01-02T10:00:00.123456Z",
        });

        let run: TaskRun = serde_json::from_value(queued_run(Some(wire.clone()))).unwrap();
        assert_eq!(run.latest_step_execution_id, None);

        wire["category"] = ours.into();
        let forwarded = serde_json::to_value(&run).unwrap();
        assert_eq!(forwarded, queued_run(Some(wire)));
        assert_eq!(serde_json::from_value::<TaskRun>(forwarded).unwrap(), run);
    }

    #[test]
    fn no_diagnosis_differs_from_an_unknown_one() {
        for (wire, expected) in [(None, None), (Some(serde_json::Value::Null), Some(None))] {
            let run: TaskRun = serde_json::from_value(queued_run(wire.clone())).unwrap();

            assert_eq!(run.admission_diagnosis, expected);
            assert_eq!(serde_json::to_value(run).unwrap(), queued_run(wire));
        }
    }

    /// Formats the wire text without the `uuid` crate, as an independent oracle.
    fn canonical_uuid_text(raw: u128) -> String {
        let hex = format!("{raw:032x}");

        [
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..],
        ]
        .join("-")
    }

    #[test]
    fn task_run_rejects_malformed_placement_ids() {
        for field in ["actual_location_id", "actual_daemon_id"] {
            for malformed in [
                serde_json::json!(""),
                serde_json::json!("not-a-uuid"),
                serde_json::json!("43672f40-4877-5bee-bf67-1d137e3c743"),
                serde_json::json!(7),
            ] {
                let mut run = serde_json::json!({
                    "id": crate::fixture_id("run-1"),
                    "task_id": crate::fixture_id("task-1"),
                    "project_id": crate::fixture_id("project-1"),
                    "status": "executing",
                });
                run[field] = malformed.clone();

                assert!(
                    serde_json::from_value::<TaskRun>(run).is_err(),
                    "{field}: {malformed}"
                );
            }
        }
    }

    #[test]
    fn task_run_deserializes_snake_case_lineage_fields() {
        let json = r#"{
            "id": "43672f40-4877-5bee-bf67-1d137e3c7432",
            "task_id": "115c9cc1-164d-558b-b37f-cfbb0cfe2c64",
            "project_id": "b9225193-828a-53cd-9667-1fce3e32c4a4",
            "user_id": "b88f5d8f-14e6-5a0a-8f6c-6b720a0f672c",
            "status": "waiting",
            "max_concurrency": 3,
            "started_at": "2026-05-07T12:00:00Z",
            "ended_at": null,
            "stop_requested_at": null,
            "latest_step_execution_id": "e0342b1b-2a00-509a-8e06-a33734783e87",
            "outcome_kind": null,
            "outcome_context": {"retry_count": 1},
            "parent_task_run_id": "03193f31-0c98-5799-998b-09e59e517916",
            "root_task_run_id": "43719587-a4b3-5350-99eb-33d38ba4e10b",
            "triggered_by_step_execution_id": "0c3f7437-c4e9-53d6-8d04-f15d1a56ff69",
            "inserted_at": "2026-05-07T12:00:00Z",
            "updated_at": "2026-05-07T12:01:00Z"
        }"#;

        let run: TaskRun = serde_json::from_str(json).expect("deserialize task run");

        assert_eq!(run.id, crate::Id::fixture("run-child"));
        assert_eq!(run.task_id, crate::Id::fixture("task-child"));
        assert_eq!(run.project_id, crate::Id::fixture("project-1"));
        assert_eq!(run.user_id, Some(crate::Id::fixture("user-1")));
        assert_eq!(run.status, TaskRunStatus::Waiting);
        assert_eq!(run.max_concurrency, Some(3));
        assert!(run.is_active());
        assert!(run.is_stoppable());
        assert_eq!(
            run.latest_step_execution_id,
            Some(crate::Id::fixture("exec-child"))
        );
        assert_eq!(
            run.outcome_context
                .as_ref()
                .and_then(|context| context.get("retry_count"))
                .and_then(serde_json::Value::as_i64),
            Some(1)
        );
        assert_eq!(
            run.parent_task_run_id,
            Some(crate::Id::fixture("run-parent"))
        );
        assert_eq!(run.root_task_run_id, Some(crate::Id::fixture("run-root")));
        assert_eq!(
            run.triggered_by_step_execution_id,
            Some(crate::Id::fixture("exec-parent"))
        );
        assert!(run.started_at.is_some());
        assert!(run.inserted_at.is_some());
        assert!(run.updated_at.is_some());
    }

    #[test]
    fn task_run_trace_deserializes_snake_case_payload() {
        let json = r#"{
            "root_task_run_id": "43719587-a4b3-5350-99eb-33d38ba4e10b",
            "task_runs": [
                {
                    "id": "43719587-a4b3-5350-99eb-33d38ba4e10b",
                    "task_id": "c8fa2a9a-6937-5cfb-af21-d5a1cc4aa94d",
                    "project_id": "b9225193-828a-53cd-9667-1fce3e32c4a4",
                    "status": "executing",
                    "max_concurrency": 3,
                    "started_at": "2026-05-07T12:00:00Z",
                    "parent_task_run_id": null,
                    "root_task_run_id": null,
                    "triggered_by_step_execution_id": null
                },
                {
                    "id": "43672f40-4877-5bee-bf67-1d137e3c7432",
                    "task_id": "115c9cc1-164d-558b-b37f-cfbb0cfe2c64",
                    "project_id": "b9225193-828a-53cd-9667-1fce3e32c4a4",
                    "status": "queued",
                    "max_concurrency": 3,
                    "started_at": "2026-05-07T12:02:00Z",
                    "parent_task_run_id": "43719587-a4b3-5350-99eb-33d38ba4e10b",
                    "root_task_run_id": "43719587-a4b3-5350-99eb-33d38ba4e10b",
                    "triggered_by_step_execution_id": "698c10fb-147f-5eb3-899e-608f3f675895"
                }
            ],
            "step_executions": [
                {
                    "id": "698c10fb-147f-5eb3-899e-608f3f675895",
                    "task_id": "c8fa2a9a-6937-5cfb-af21-d5a1cc4aa94d",
                    "task_run_id": "43719587-a4b3-5350-99eb-33d38ba4e10b",
                    "workflow_id": "63c0dfd9-9af6-5c19-aa4f-b3307e2fd5e4",
                    "step_name": "wait_children",
                    "started_at": "2026-05-07T12:01:00Z",
                    "status": "completed"
                }
            ],
            "session_logs": [
                {
                    "id": "4f77fb7c-1b61-5788-8d0d-155b177763f5",
                    "step_execution_id": "698c10fb-147f-5eb3-899e-608f3f675895",
                    "content": "child scheduled",
                    "inserted_at": "2026-05-07T12:01:30Z",
                    "updated_at": "2026-05-07T12:01:30Z"
                }
            ]
        }"#;

        let trace: TaskRunTrace = serde_json::from_str(json).expect("deserialize trace");

        assert_eq!(trace.root_task_run_id, crate::Id::fixture("run-root"));
        assert_eq!(trace.task_runs.len(), 2);
        assert_eq!(trace.task_runs[0].max_concurrency, Some(3));
        assert_eq!(trace.task_runs[1].max_concurrency, Some(3));
        assert_eq!(trace.task_runs[0].parent_task_run_id, None);
        assert_eq!(
            trace.task_runs[1].parent_task_run_id,
            Some(crate::Id::fixture("run-root"))
        );
        assert_eq!(
            trace.task_runs[1].root_task_run_id,
            Some(crate::Id::fixture("run-root"))
        );
        assert_eq!(
            trace.task_runs[1].triggered_by_step_execution_id,
            Some(crate::Id::fixture("exec-root"))
        );
        assert_eq!(trace.step_executions.len(), 1);
        assert_eq!(
            trace.step_executions[0].task_run_id,
            Some(crate::Id::fixture("run-root"))
        );
        assert_eq!(trace.session_logs.len(), 1);
        assert_eq!(
            trace.session_logs[0].id,
            Some(crate::Id::fixture("log-root"))
        );
        assert_eq!(trace.session_logs[0].content, "child scheduled");
    }
}
