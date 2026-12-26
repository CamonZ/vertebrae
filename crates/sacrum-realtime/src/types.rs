//! Shared Tauri-free domain projection and realtime event payload types.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Authenticated connection and project that own a realtime projection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ProjectScope {
    pub connection_id: String,
    pub project_id: String,
}

impl ProjectScope {
    pub fn from_client(client: &vertebrae_sacrum_client::GraphqlClient) -> Self {
        Self {
            project_id: client.project_id().into(),
            connection_id: client.connection_identity().into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Daemon {
    pub id: String,
    pub status: String,
    pub name: Option<String>,
    pub display_name: String,
    pub max_concurrency: Option<i32>,
    pub enrolled_at: Option<String>,
    pub removed_at: Option<String>,
    pub inserted_at: Option<String>,
    pub updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub daemon_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub architecture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub last_seen_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub report_version: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub capabilities: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub connection_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub health: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub health_reason: Option<String>,
}

impl From<vertebrae_sacrum_client::daemon_service::DaemonSummary> for Daemon {
    fn from(summary: vertebrae_sacrum_client::daemon_service::DaemonSummary) -> Self {
        Self {
            id: summary.id,
            status: summary.status.to_string(),
            name: summary.name,
            display_name: summary.display_name,
            max_concurrency: summary.max_concurrency,
            enrolled_at: summary.enrolled_at.map(|dt| dt.to_rfc3339()),
            removed_at: summary.removed_at.map(|dt| dt.to_rfc3339()),
            inserted_at: summary.inserted_at.map(|dt| dt.to_rfc3339()),
            updated_at: summary.updated_at.map(|dt| dt.to_rfc3339()),
            daemon_version: summary.daemon_version,
            os: summary.os,
            architecture: summary.architecture,
            host: summary.host,
            started_at: summary.started_at.map(|dt| dt.to_rfc3339()),
            last_seen_at: summary.last_seen_at.map(|dt| dt.to_rfc3339()),
            report_version: summary.report_version,
            capabilities: summary.capabilities,
            connection_status: summary.connection_status,
            health: summary.health,
            health_reason: summary.health_reason,
        }
    }
}

/// Live, ephemeral telemetry fields published by Sacrum's daemon telemetry registry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct DaemonMetrics {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub daemon_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub architecture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub last_seen_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub report_version: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub capabilities: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub connection_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub health: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub health_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum DaemonChangeType {
    Created,
    Updated,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonChangedPayload {
    pub connection_id: String,
    pub daemon_id: String,
    pub change_type: DaemonChangeType,
    pub daemon: Option<Daemon>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonMetricsPayload {
    pub connection_id: String,
    pub daemon_id: String,
    pub schema_version: i32,
    pub metrics: DaemonMetrics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum ArtifactChangeType {
    Created,
    Updated,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactChangedPayload {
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRelationsChangedPayload {
    pub scope: ProjectScope,
    pub task_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum NotificationChangeType {
    Created,
    Updated,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationChangedPayload {
    pub scope: ProjectScope,
    pub change_type: NotificationChangeType,
    pub notification: vertebrae_core::Notification,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct TaskPreviousBucketIdentity {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<Option<vertebrae_core::Level>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_step_id: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_id: Option<Option<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum TaskChangeType {
    Created,
    Updated,
    Deleted,
    StatusChanged,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskChangedPayload {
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", content = "controls", rename_all = "snake_case")]
pub enum TaskRunControlsPayload {
    Present(Box<vertebrae_core::TaskRunControls>),
    Deleted,
    Malformed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum TaskRunChangeType {
    Created,
    Updated,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRunChangedPayload {
    pub scope: ProjectScope,
    pub task_run_id: String,
    pub task_id: String,
    pub status: vertebrae_core::TaskRunStatus,
    pub change_type: TaskRunChangeType,
    pub task_run: Option<vertebrae_core::TaskRun>,
    pub run_controls: TaskRunControlsPayload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum WorkflowChangeType {
    Created,
    Updated,
    Deleted,
    TaskAssigned,
    TaskUnassigned,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowChangedPayload {
    pub scope: ProjectScope,
    pub workflow_id: String,
    pub change_type: WorkflowChangeType,
    pub workflow: Option<vertebrae_core::Workflow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum StepChangeType {
    Created,
    Updated,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepChangedPayload {
    pub scope: ProjectScope,
    pub step_id: String,
    pub workflow_id: String,
    pub change_type: StepChangeType,
    pub step: Option<vertebrae_core::Step>,
    pub includes_transitions: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskStepChangedPayload {
    pub scope: ProjectScope,
    pub task_id: String,
    pub from_step_id: Option<String>,
    pub to_step_id: Option<String>,
    pub workflow_id: String,
    pub level: vertebrae_core::Level,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRunStepChangedPayload {
    pub scope: ProjectScope,
    pub task_run_id: String,
    pub task_id: String,
    pub from_step_id: Option<String>,
    pub to_step_id: Option<String>,
    pub status: vertebrae_core::TaskRunStatus,
    pub level: vertebrae_core::Level,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum StepExecutionStatus {
    Pending,
    Running,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum StepExecutionChangeType {
    Created,
    StatusChanged,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepExecutionChangedPayload {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum StepTransitionChangeType {
    Created,
    Updated,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepTransitionChangedPayload {
    pub scope: ProjectScope,
    pub transition_id: String,
    pub from_step_id: Option<String>,
    pub to_step_id: Option<String>,
    pub label: Option<String>,
    pub session: Option<vertebrae_core::SessionDirective>,
    pub change_type: StepTransitionChangeType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum WorkflowTransitionChangeType {
    Created,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowTransitionChangedPayload {
    pub scope: ProjectScope,
    pub transition_id: String,
    pub from_workflow_id: Option<String>,
    pub to_workflow_id: Option<String>,
    pub target_step_id: Option<String>,
    pub label: Option<String>,
    pub change_type: WorkflowTransitionChangeType,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionLogChangedPayload {
    pub scope: ProjectScope,
    pub log_id: String,
    pub step_execution_id: String,
    pub session_log: Option<vertebrae_core::SessionLog>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum SectionChangeType {
    Created,
    Updated,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SectionChangedPayload {
    pub scope: ProjectScope,
    pub section_id: String,
    pub task_id: String,
    pub change_type: SectionChangeType,
    pub section: Option<vertebrae_core::Section>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct UserQuestionOption {
    pub label: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct UserQuestion {
    pub question: String,
    pub header: String,
    pub options: Vec<UserQuestionOption>,
    pub multi_select: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum QuestionPresentation {
    Approval,
    FixedChoice,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionRequestPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<ProjectScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_presentation: Option<QuestionPresentation>,
    pub request_id: String,
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub is_root: bool,
    pub tool_name: String,
    pub tool_use_id: String,
    pub input: Value,
    pub message: Option<String>,
    #[serde(default)]
    pub questions: Option<Vec<UserQuestion>>,
    #[serde(default)]
    pub input_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct CatalogChange {
    pub project_id: String,
    pub installation_id: String,
    pub chat_id: String,
    pub revision: u64,
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ReviewThreadChange {
    pub project_id: String,
    pub installation_id: String,
    pub thread_id: Uuid,
    pub revision: u64,
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CatalogEvent {
    Chat(CatalogChange),
    ReviewThread {
        change: ReviewThreadChange,
        deleted: bool,
    },
}
