use serde::{Deserialize, Serialize};
use specta::Type;
use tauri_specta::Event;

use crate::types;

pub use vertebrae_sacrum_realtime::types::{
    ArtifactChangeType, DaemonChangeType, NotificationChangeType, ProjectScope,
    QuestionPresentation, SectionChangeType, StepChangeType, StepExecutionChangeType,
    StepExecutionStatus, StepTransitionChangeType, TaskChangeType, TaskPreviousBucketIdentity,
    TaskRunChangeType, TaskRunControlsPayload, UserQuestion, UserQuestionOption,
    WorkflowChangeType, WorkflowTransitionChangeType,
};

/// Complete account-scoped daemon projection changed by the Sacrum CDC
/// stream. The connection identity prevents a late event from a retired
/// backend/account socket from mutating the active GUI cache.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct DaemonChangedEvent {
    pub connection_id: String,
    pub daemon_id: String,
    pub change_type: DaemonChangeType,
    pub daemon: Option<types::Daemon>,
}

/// Ephemeral live telemetry for a durable daemon. Sacrum emits this on the
/// account topic; it updates existing GUI projections without creating a
/// daemon that was not present in a snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct DaemonMetricsEvent {
    pub connection_id: String,
    pub daemon_id: String,
    pub schema_version: i32,
    pub metrics: types::DaemonMetrics,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct LocalBackendProgressEvent {
    pub stage: LocalBackendProgressStage,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LocalBackendProgressStage {
    Pulling,
    Migrating,
    Health,
    Seeding,
}

/// Complete artifact projection changed on the active Sacrum project.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct ArtifactChangedEvent {
    pub scope: ProjectScope,
    pub artifact_id: String,
    pub task_id: Option<String>,
    pub change_type: ArtifactChangeType,
    pub artifact: Option<vertebrae_core::Artifact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logical_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<String>,
}

/// A task-owned relation changed and its detail projection needs a fresh read.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct TaskRelationsChangedEvent {
    pub scope: ProjectScope,
    pub task_id: String,
}

/// A durable notification changed on the active Sacrum project: published,
/// marked read, or deleted with its project or account. Every variant carries
/// the complete notification.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct NotificationChangedEvent {
    pub scope: ProjectScope,
    pub change_type: NotificationChangeType,
    pub notification: vertebrae_core::Notification,
}

/// Event payload for task changes.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct TaskChangedEvent {
    pub scope: ProjectScope,
    pub task_id: String,
    pub change_type: TaskChangeType,
    pub task: Option<vertebrae_core::Task>,
    pub current_step_id: Option<String>,
    pub workflow_id: Option<String>,
    pub level: Option<vertebrae_core::Level>,
    pub archived: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous: Option<TaskPreviousBucketIdentity>,
}

/// Event payload for TaskRun changes.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct TaskRunChangedEvent {
    pub scope: ProjectScope,
    pub task_run_id: String,
    pub task_id: String,
    pub status: vertebrae_core::TaskRunStatus,
    pub change_type: TaskRunChangeType,
    pub task_run: Option<vertebrae_core::TaskRun>,
    pub run_controls: TaskRunControlsPayload,
}

/// Event payload for workflow changes.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct WorkflowChangedEvent {
    pub scope: ProjectScope,
    pub workflow_id: String,
    pub change_type: WorkflowChangeType,
    pub workflow: Option<vertebrae_core::Workflow>,
}

/// Event payload for step changes.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct StepChangedEvent {
    pub scope: ProjectScope,
    pub step_id: String,
    pub workflow_id: String,
    pub change_type: StepChangeType,
    pub step: Option<vertebrae_core::Step>,
    pub includes_transitions: bool,
}

/// Event payload for manual task workflow step changes (no TaskRun involved).
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct TaskStepChangedEvent {
    pub scope: ProjectScope,
    pub task_id: String,
    pub from_step_id: Option<String>,
    pub to_step_id: Option<String>,
    pub workflow_id: String,
    pub level: vertebrae_core::Level,
}

/// Event payload for orchestrator-driven task workflow step changes.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct TaskRunStepChangedEvent {
    pub scope: ProjectScope,
    pub task_run_id: String,
    pub task_id: String,
    pub from_step_id: Option<String>,
    pub to_step_id: Option<String>,
    pub status: vertebrae_core::TaskRunStatus,
    pub level: vertebrae_core::Level,
}

/// Event payload for step execution changes.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct StepExecutionChangedEvent {
    pub scope: ProjectScope,
    pub execution_id: String,
    pub task_id: String,
    pub task_run_id: String,
    pub workflow_id: String,
    pub step_name: String,
    pub status: StepExecutionStatus,
    pub change_type: StepExecutionChangeType,
    pub execution: Option<vertebrae_core::StepExecution>,
}

/// Event payload for step transition changes.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct StepTransitionChangedEvent {
    pub scope: ProjectScope,
    pub transition_id: String,
    pub from_step_id: Option<String>,
    pub to_step_id: Option<String>,
    pub label: Option<String>,
    pub session: Option<vertebrae_core::SessionDirective>,
    pub change_type: StepTransitionChangeType,
}

/// Event payload for workflow transition changes.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct WorkflowTransitionChangedEvent {
    pub scope: ProjectScope,
    pub transition_id: String,
    pub from_workflow_id: Option<String>,
    pub to_workflow_id: Option<String>,
    pub target_step_id: Option<String>,
    pub label: Option<String>,
    pub change_type: WorkflowTransitionChangeType,
}

/// Event payload for session log creation.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct SessionLogCreatedEvent {
    pub scope: ProjectScope,
    pub log_id: String,
    pub step_execution_id: String,
    pub session_log: Option<vertebrae_core::SessionLog>,
}

/// Event payload for session log updates.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct SessionLogUpdatedEvent {
    pub scope: ProjectScope,
    pub log_id: String,
    pub step_execution_id: String,
    pub session_log: Option<vertebrae_core::SessionLog>,
}

/// Event payload for section changes.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct SectionChangedEvent {
    pub scope: ProjectScope,
    pub section_id: String,
    pub task_id: String,
    pub change_type: SectionChangeType,
    pub section: Option<vertebrae_core::Section>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct PermissionRequestEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub scope: Option<ProjectScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub question_presentation: Option<QuestionPresentation>,
    pub request_id: String,
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub thread_id: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub is_root: bool,
    pub tool_name: String,
    pub tool_use_id: String,
    pub input: serde_json::Value,
    pub message: Option<String>,
    #[serde(default)]
    pub questions: Option<Vec<UserQuestion>>,
    #[serde(default)]
    pub input_error: Option<String>,
}
