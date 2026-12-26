//! Typed request, response, WebSocket frame, and discovery schemas for
//! `local-server`, derived with `specta::Type` so the TypeScript frontend
//! consumes the API with full static type safety.

use serde::{Deserialize, Serialize};
use specta::Type;
use vertebrae_core::{
    Artifact, Notification, Priority, SectionType, Step, StepExecution, Task, TaskRun,
    TaskRunTrace, Workflow, WorkflowTransition, service::TaskLevel,
};

use crate::host::WorkflowHostState;

/// Current local-server wire protocol version.
pub const LOCAL_SERVER_PROTOCOL_VERSION: u32 = 1;

/// Discovery descriptor written to `<data_dir>/ipc/local-server.json` (`0o600`).
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LocalServerDescriptor {
    pub protocol_version: u32,
    pub host: String,
    pub port: u16,
    pub http_url: String,
    pub ws_url: String,
    pub boot_epoch: u64,
    pub pid: u32,
    /// Per-boot 256-bit random bearer token (stored only inside the `0o600` file).
    pub bearer_token: String,
}

/// Public unauthenticated liveness payload returned by `GET /health`.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct HealthResponse {
    pub status: String,
    pub protocol_version: u32,
    pub boot_epoch: u64,
}

/// Authenticated session overview returned by `GET /api/v1/session`.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SessionInfo {
    pub protocol_version: u32,
    pub boot_epoch: u64,
    pub active_project_id: Option<String>,
    pub active_project_path: Option<String>,
    pub sacrum_configured: bool,
    pub workflow_host_phase: String,
    pub workflow_daemon_id: Option<String>,
}

impl SessionInfo {
    pub fn from_workflow_state(
        boot_epoch: u64,
        active_project_id: Option<String>,
        active_project_path: Option<String>,
        sacrum_configured: bool,
        workflow_state: &WorkflowHostState,
    ) -> Self {
        let phase = match workflow_state {
            WorkflowHostState::Unenrolled => "unenrolled",
            WorkflowHostState::Connecting { .. } => "connecting",
            WorkflowHostState::Connected { .. } => "connected",
            WorkflowHostState::AwaitingReenrollment { .. } => "awaiting_reenrollment",
            WorkflowHostState::Retired { .. } => "retired",
        };
        Self {
            protocol_version: LOCAL_SERVER_PROTOCOL_VERSION,
            boot_epoch,
            active_project_id,
            active_project_path,
            sacrum_configured,
            workflow_host_phase: phase.to_string(),
            workflow_daemon_id: workflow_state.daemon_id().map(ToOwned::to_owned),
        }
    }
}

/// Structured error returned by `local-server` HTTP and WS responses.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ApiError {
    pub code: String,
    pub message: String,
}

impl ApiError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new("bad_request", message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new("unauthorized", message)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new("forbidden", message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new("not_found", message)
    }

    pub fn no_project(message: impl Into<String>) -> Self {
        Self::new("no_project_selected", message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new("internal_error", message)
    }

    pub fn sacrum(message: impl Into<String>) -> Self {
        Self::new("sacrum_error", message)
    }
}

/// Saved project entry exposed by `local-server`.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LocalProjectSummary {
    pub slug: String,
    pub project_id: String,
    pub path: String,
    pub is_active: bool,
}

/// Redacted Sacrum configuration status (never exposes the API token).
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SacrumConfigSummary {
    pub config_path: Option<String>,
    pub config_exists: bool,
    pub url: String,
    pub has_token: bool,
}

/// Redacted shared provider/observability settings snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RedactedSharedSettings {
    pub config_path: Option<String>,
    pub sacrum_url: String,
    pub has_sacrum_token: bool,
    pub has_typesafe_api_key: bool,
    pub typesafe_url: Option<String>,
    pub provider_ids: Vec<String>,
    pub project_count: u32,
}

/// DTO for creating a Sacrum task.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct CreateTaskRequest {
    pub title: String,
    pub description: Option<String>,
    pub level: Option<TaskLevel>,
    pub priority: Option<Priority>,
    pub tags: Vec<String>,
    pub parent_id: Option<String>,
}

/// DTO for updating a Sacrum task.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct UpdateTaskRequest {
    pub title: Option<String>,
    pub description: Option<String>,
    pub priority: Option<Priority>,
    pub level: Option<String>,
    pub archived: Option<bool>,
}

/// Summary of a workflow returned by `list_workflows`.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WorkflowSummaryDto {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub step_count: u32,
    pub is_default: bool,
}

/// DTO for creating a Sacrum workflow.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CreateWorkflowRequest {
    pub name: String,
    pub description: Option<String>,
}

/// DTO for updating a Sacrum workflow.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct UpdateWorkflowRequest {
    pub name: Option<String>,
    pub description: Option<String>,
}

/// DTO for updating a Sacrum workflow step.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct UpdateStepRequest {
    pub name: Option<String>,
    pub goal: Option<String>,
    pub config: Option<serde_json::Map<String, serde_json::Value>>,
}

/// DTO for stopping a running task or TaskRun.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum StopRunTargetDto {
    Task(String),
    TaskRun(String),
}

/// Summary of a backend project returned from Sacrum.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct BackendProjectSummary {
    pub id: String,
    pub name: String,
    pub slug: Option<String>,
    pub key_prefix: Option<String>,
}

/// Summary of a backend daemon record.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DaemonRecordSummary {
    pub id: String,
    pub name: String,
    pub status: String,
    pub max_concurrency: Option<u32>,
}

/// Summary of a directory entry returned by workspace listing.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WorkspaceEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
}

/// Read file payload from an authorized workspace root.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WorkspaceFileContent {
    pub path: String,
    pub content: String,
}

/// Status of the daemon's Sacrum realtime subscription bridge.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RealtimeStatusPayload {
    pub workflow_host_phase: String,
    pub connected: bool,
    pub daemon_id: Option<String>,
}

/// Status of the local chat catalog subsystem.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CatalogStatusPayload {
    pub active_conversations: u32,
    pub has_store: bool,
    pub has_annotations: bool,
    pub has_intelligence: bool,
}

/// Unified typed RPC request envelope sent to `POST /api/v1/rpc` or over WS.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "op", content = "params", rename_all = "snake_case")]
pub enum LocalServerRequest {
    // --- Session / health ---
    Health,
    SessionInfo,

    // --- Projects & Settings ---
    ListProjects,
    GetCurrentProject,
    SetCurrentProject {
        project_id: String,
    },
    RemoveProject {
        slug: String,
    },
    GetSacrumConfigStatus,
    SaveSacrumSettings {
        url: String,
        token: Option<String>,
    },
    GetSharedSettings,
    ListBackendProjects,

    // --- Sacrum Tasks ---
    ListTasks,
    ListReadyTasks,
    GetTask {
        task_id: String,
    },
    CreateTask {
        request: CreateTaskRequest,
    },
    UpdateTask {
        task_id: String,
        request: UpdateTaskRequest,
    },
    DeleteTask {
        task_id: String,
        cascade: bool,
    },
    AssignWorkflow {
        task_id: String,
        workflow_id: String,
    },
    SetTaskParent {
        task_id: String,
        parent_id: String,
    },
    RemoveTaskParent {
        task_id: String,
    },
    AddTaskDependency {
        task_id: String,
        blocker_id: String,
    },
    RemoveTaskDependency {
        task_id: String,
        blocker_id: String,
    },
    AddTaskSection {
        task_id: String,
        section_type: SectionType,
        content: String,
    },
    ToggleTaskSectionDone {
        task_id: String,
        section_type: SectionType,
        order: u32,
    },
    RemoveTaskSection {
        task_id: String,
        section_type: SectionType,
        order: u32,
    },

    // --- Sacrum Workflows & Steps ---
    ListWorkflows,
    GetWorkflow {
        workflow_id: String,
    },
    CreateWorkflow {
        request: CreateWorkflowRequest,
    },
    UpdateWorkflow {
        workflow_id: String,
        request: UpdateWorkflowRequest,
    },
    DeleteWorkflow {
        workflow_id: String,
    },
    ListWorkflowTransitions {
        workflow_id: String,
    },
    ListStepsForWorkflow {
        workflow_id: String,
    },
    GetStep {
        step_id: String,
    },
    UpdateStep {
        step_id: String,
        request: UpdateStepRequest,
    },
    DeleteStep {
        step_id: String,
    },

    // --- Sacrum Artifacts ---
    ListProjectArtifacts,
    ListTaskArtifacts {
        task_id: String,
    },
    CreateArtifact {
        filename: String,
        body: String,
        task_id: Option<String>,
        logical_name: Option<String>,
    },
    UpdateArtifact {
        artifact_id: String,
        body: Option<String>,
        filename: Option<String>,
    },
    DeleteArtifact {
        artifact_id: String,
    },

    // --- Sacrum Runs & Executions ---
    RunWorkflow {
        task_id: String,
    },
    OrchestrateTask {
        task_id: String,
    },
    StopRun {
        target: StopRunTargetDto,
    },
    StopOrchestrator {
        task_id: String,
    },
    GetTaskExecutions {
        task_id: String,
    },
    GetExecution {
        execution_id: String,
    },
    GetActiveRun {
        task_id: String,
    },
    GetTaskRuns {
        task_id: String,
    },
    GetTaskRunTrace {
        run_id: String,
    },

    // --- Sacrum Daemons ---
    ListDaemons,
    GetDaemon {
        daemon_id: String,
    },
    RenameDaemon {
        daemon_id: String,
        name: String,
    },
    RevokeDaemon {
        daemon_id: String,
    },

    // --- Sacrum Notifications ---
    ListNotifications {
        limit: Option<u32>,
    },
    MarkNotificationsRead {
        ids: Vec<String>,
    },

    // --- Chat runtime (typed JSON command/snapshot envelopes) ---
    ChatCommand {
        payload: serde_json::Value,
    },
    ChatQuerySnapshot {
        payload: serde_json::Value,
    },

    // --- Catalog ---
    CatalogStatus,

    // --- Workspace ---
    WorkspaceListDirectory {
        path: String,
    },
    WorkspaceReadFile {
        path: String,
    },

    // --- Realtime ---
    RealtimeStatus,
}

/// Typed result payload for `LocalServerRequest`.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum LocalServerResult {
    Unit,
    Health(HealthResponse),
    SessionInfo(SessionInfo),
    Projects(Vec<LocalProjectSummary>),
    CurrentProject(Option<LocalProjectSummary>),
    SacrumConfigStatus(SacrumConfigSummary),
    SharedSettings(RedactedSharedSettings),
    BackendProjects(Vec<BackendProjectSummary>),
    Tasks(Vec<Task>),
    Task(Task),
    TaskId(String),
    Workflows(Vec<WorkflowSummaryDto>),
    Workflow(Workflow),
    WorkflowTransitions(Vec<WorkflowTransition>),
    Steps(Vec<Step>),
    Step(Option<Step>),
    Artifacts(Vec<Artifact>),
    Artifact(Artifact),
    Executions(Vec<StepExecution>),
    Execution(Option<StepExecution>),
    TaskRun(Option<TaskRun>),
    TaskRuns(Vec<TaskRun>),
    TaskRunTrace(TaskRunTrace),
    Daemons(Vec<DaemonRecordSummary>),
    Daemon(Option<DaemonRecordSummary>),
    Notifications(Vec<Notification>),
    ChatOutput(serde_json::Value),
    ChatSnapshot(serde_json::Value),
    CatalogStatus(CatalogStatusPayload),
    WorkspaceEntries(Vec<WorkspaceEntry>),
    WorkspaceFile(WorkspaceFileContent),
    RealtimeStatus(RealtimeStatusPayload),
}

/// Unified HTTP/WS response envelope.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LocalServerResponse {
    Ok { data: Box<LocalServerResult> },
    Error { error: ApiError },
}

impl LocalServerResponse {
    pub fn ok(data: LocalServerResult) -> Self {
        Self::Ok {
            data: Box::new(data),
        }
    }

    pub fn err(error: ApiError) -> Self {
        Self::Error { error }
    }
}

/// WebSocket subscription topic names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WsTopic {
    Chat,
    Realtime,
    WorkflowHost,
}

/// Client-to-server WebSocket message frame.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsClientFrame {
    Auth {
        token: String,
    },
    Subscribe {
        topic: WsTopic,
    },
    Unsubscribe {
        topic: WsTopic,
    },
    Rpc {
        id: String,
        request: LocalServerRequest,
    },
    Ping,
}

/// Multiplexed event payload pushed to subscribed WebSocket clients.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "topic", content = "payload", rename_all = "snake_case")]
pub enum WsEventPayload {
    Chat(serde_json::Value),
    Realtime(serde_json::Value),
    WorkflowHost {
        phase: String,
        daemon_id: Option<String>,
    },
}

/// Server-to-client WebSocket message frame.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsServerFrame {
    AuthOk {
        boot_epoch: u64,
        protocol_version: u32,
    },
    AuthError {
        error: ApiError,
    },
    Subscribed {
        topic: WsTopic,
    },
    Unsubscribed {
        topic: WsTopic,
    },
    RpcResult {
        id: String,
        response: Box<LocalServerResponse>,
    },
    Event {
        event: WsEventPayload,
    },
    Pong,
    Error {
        error: ApiError,
    },
}

/// Export TypeScript definitions for all `local-server` wire types using `specta`.
pub fn export_typescript_bindings() -> Result<String, specta_typescript::ExportError> {
    let mut types = specta::TypeCollection::default();
    types.register::<LocalServerDescriptor>();
    types.register::<HealthResponse>();
    types.register::<SessionInfo>();
    types.register::<ApiError>();
    types.register::<LocalProjectSummary>();
    types.register::<SacrumConfigSummary>();
    types.register::<RedactedSharedSettings>();
    types.register::<CreateTaskRequest>();
    types.register::<UpdateTaskRequest>();
    types.register::<WorkflowSummaryDto>();
    types.register::<CreateWorkflowRequest>();
    types.register::<UpdateWorkflowRequest>();
    types.register::<UpdateStepRequest>();
    types.register::<StopRunTargetDto>();
    types.register::<BackendProjectSummary>();
    types.register::<DaemonRecordSummary>();
    types.register::<WorkspaceEntry>();
    types.register::<WorkspaceFileContent>();
    types.register::<Notification>();
    types.register::<RealtimeStatusPayload>();
    types.register::<CatalogStatusPayload>();
    types.register::<LocalServerRequest>();
    types.register::<LocalServerResult>();
    types.register::<LocalServerResponse>();
    types.register::<WsTopic>();
    types.register::<WsClientFrame>();
    types.register::<WsEventPayload>();
    types.register::<WsServerFrame>();

    let exporter = specta_typescript::Typescript::default()
        .bigint(specta_typescript::BigIntExportBehavior::Number)
        .header(
            "/* eslint-disable */\n// @ts-nocheck\n// Auto-generated by vertebrae-daemon local-server specta exporter. Do not edit.",
        );
    exporter.export(&types)
}
