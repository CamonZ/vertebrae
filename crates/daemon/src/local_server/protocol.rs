//! Typed request, response, WebSocket frame, and discovery schemas for
//! `local-server`, derived with `specta::Type` so the TypeScript frontend
//! consumes the API with full static type safety.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;
use vertebrae_chat_intelligence::association::{
    AssociationEntity, AssociationInput, AssociationResult, AssociationWorktree, ChatCheckoutStatus,
};
use vertebrae_chat_intelligence::attention::{TurnAttention, TurnAttentionInput};
use vertebrae_chat_runtime::account_catalog::{
    LocalChatProjectHistory, LocalChatSessionIndexEntry, ReviewLineRange, ReviewThread,
    ReviewThreadUpdate, SaveLocalChatSessionIndexInput,
};
use vertebrae_chat_runtime::annotations::{LocalChatAnnotation, LocalChatAnnotationEvent};
use vertebrae_chat_runtime::events::{
    LocalChatBackgroundRosterEvent, LocalChatBackgroundWorkEvent, LocalChatCompactionEvent,
    LocalChatDeliveredInputEvent, LocalChatEvent, LocalChatFileChangeEvent,
    LocalChatSessionEndEvent, LocalChatSessionErrorEvent, LocalChatSessionInitEvent,
    LocalChatSessionTitleEvent, LocalChatSessionUsageEvent, LocalChatSessionWarningEvent,
    LocalChatSteeringInputEvent, LocalChatTextEvent, LocalChatToolCallEvent,
    LocalChatToolResultEvent, LocalChatTurnStartedEvent, PermissionDismissedEvent,
    PermissionRequestEvent,
};
use vertebrae_chat_runtime::gate::{GateDraft, LocalChatGateBinding};
use vertebrae_chat_runtime::harnesses::acp::RecoveredAcpMessage;
use vertebrae_chat_runtime::permissions::LocalPermissionDecision;
use vertebrae_chat_runtime::replay::{
    LoadLocalChatSessionReplayInput, LoadLocalChatSessionReplayOutput, LocalChatChildSession,
};
use vertebrae_chat_runtime::store::ReviewDiscussionAnchor;
use vertebrae_chat_runtime::store::{
    ChatDraftSaveOutcome, ChatWorkspaceSaveOutcome, ChatWorkspaceScope, ClearChatDraftInput,
    PersistedChatDraft, PersistedChatWorkspaceSnapshot, PersistedProjectScope,
    PersistedWorkspacePane, SaveChatDraftInput, SaveChatWorkspaceInput, StoryMode,
};
use vertebrae_chat_runtime::title_inference::{
    InferLocalChatSessionTitleInput, InferLocalChatSessionTitleOutput,
};
use vertebrae_chat_runtime::turn_delivery::{Accepted, QueueAction, QueueView};
use vertebrae_chat_runtime::{
    ChatRuntimeCommand, ChatRuntimeCommandOutput, ChatRuntimeEvent, ChatRuntimeSnapshot,
    ChatRuntimeSnapshotQuery, CreateLocalChatSessionInput, LocalChatHarnessCatalog,
    LocalChatTurnSettings,
};
use vertebrae_core::{
    Artifact, ArtifactLinkMetadata, CodeRef, Notification, NotificationId, NotificationPage,
    Priority, ProjectFreshness, ProjectId, ProjectRevisions, Section, SectionType,
    SessionDirective, SessionLog, Step, StepExecution, StepHarness, StepId, StepType, Task, TaskId,
    TaskRun, TaskRunHistoryCursor, TaskRunHistoryPage, TaskRunTrace, TaskSubtreeExecutionSummary,
    Workflow, WorkflowId,
    execution_service::{RunArtifact, RunLogPage},
    run_history::{ArtifactRevision, RunExecutionsPage, RunTreePage, StepEvidence},
    service::TaskLevel,
};
use vertebrae_review_engine::github::{
    GithubCiRun, GithubCiRunRequest, GithubPrPollBatch, GithubPrPollRequest, GithubPrReviewThreads,
    GithubThreadMappingRequest, GithubThreadPosition, GithubThreadWrite, GithubThreadWritten,
    PrBranch, WorktreeGithub,
};
use vertebrae_review_engine::review_findings::ReportedFindings;
use vertebrae_review_engine::review_story::ReviewStoryPr;
use vertebrae_review_engine::review_threads::{
    CapturedReviewAnchor, DiscussionEditRequest, MappedReviewThread, ReviewAnchorError,
    ReviewAnchorLocation, ReviewAnchorRequest, ReviewMappingRequest,
};
use vertebrae_sacrum_client::{
    DaemonEvidence, PlacementChange, PlacementPolicy, PlacementResult, ProjectLocations,
    ProjectPlacement, ProjectRepository, RepositoryChange, RequirementsDraft, RequirementsPreview,
    RequirementsSaved, TaskPlacement, TaskPlacementPolicy,
};
use vertebrae_sacrum_realtime::RealtimeUpdate;
use vertebrae_sacrum_realtime::client::ConnectionState;
use vertebrae_sacrum_realtime::projections::ProjectedEvent;
use vertebrae_sacrum_realtime::types::{CatalogChange, CatalogEvent, Daemon, ReviewThreadChange};
use vertebrae_syntax::{ActivityAnalysis, ActivityInput};
use vertebrae_worktree_changes::{
    branches::BranchSize,
    comparison::{ComparisonRequest, ComparisonSnapshot, WorktreeChanges},
    files::{DirectoryListing, FileBody, SaveOutcome},
    intelligence::{
        CodeIntelligenceError, IntelligenceAnswer, IntelligenceRequest, IntelligenceSnapshot,
    },
    service::NewFilePatch,
    sides::ChangeSides,
};

use crate::host::WorkflowHostState;
use crate::reviews::{
    BranchPrs, BranchReview, BranchReviewChanged, BranchReviewDetail, BranchStanding, BranchUpdate,
    EditUndo, OpenReviewRequest, ReviewBranches, ReviewChanges, ReviewDiscussion, ReviewIntent,
    ReviewReport, ReviewTicket, SyncBranch, WorktreeRemoval,
};
pub use crate::story_run::DiscussionModelDto;
use crate::updates::UpdateStatus;
use crate::workspace_reads::{WorkspaceReadAnswer, WorkspaceReadOperation, WorkspaceReadTarget};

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

/// Redacted edit operation for a stored secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "action", content = "value", rename_all = "snake_case")]
pub enum SecretEditDto {
    Keep,
    Replace(String),
    Clear,
    Migrate,
}

/// Edit entry for a provider environment variable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EnvironmentEditDto {
    pub name: String,
    pub secret: SecretEditDto,
}

/// Redacted provider settings entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProviderSettingsDto {
    pub id: String,
    pub harness: String,
    pub endpoint: String,
    pub endpoint_hidden: bool,
    pub models: Vec<String>,
    pub default_model: String,
    pub api_key_env: String,
    pub has_api_key: bool,
    pub key_storage: String,
    pub credential_override: bool,
    pub environment_names: Vec<String>,
    pub wire_api: String,
}

/// OpenTelemetry observability settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ObservabilitySettingsDto {
    pub enabled: bool,
    pub endpoint: String,
    pub protocol: String,
    pub signals: Vec<String>,
    pub subsystems: Vec<String>,
    pub level: String,
    pub capture_message_content: bool,
}

/// Decision model configuration snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DecisionModelSettingsDto {
    pub enabled: bool,
    pub provider: String,
    pub model: String,
    pub harness: Option<String>,
    pub validation_error: Option<String>,
}

/// ACP agent settings entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AcpAgentSettingsDto {
    pub id: String,
    pub name: String,
    pub executable: String,
    pub args: Vec<String>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub default_model: String,
}

/// Full redacted shared settings payload returned by `save_shared_settings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SharedSettingsDto {
    pub decision_model: DecisionModelSettingsDto,
    pub revision: String,
    pub path: String,
    pub connection_url: String,
    pub has_connection_token: bool,
    pub effective_connection_url: String,
    pub connection_url_override: bool,
    pub connection_token_override: bool,
    pub typesafe_url: String,
    pub typesafe_endpoint_hidden: bool,
    pub has_typesafe_key: bool,
    pub typesafe_key_storage: String,
    pub credential_warning: Option<String>,
    pub typesafe_key_override: bool,
    pub typesafe_url_override: bool,
    pub providers: Vec<ProviderSettingsDto>,
    #[specta(optional)]
    pub acp_providers: Vec<AcpAgentSettingsDto>,
    pub observability: ObservabilitySettingsDto,
}

/// Section-scoped edit payload for `save_shared_settings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "section", rename_all = "snake_case")]
pub enum SettingsEditDto {
    AcpAgent {
        create: bool,
        settings: AcpAgentSettingsDto,
    },
    RemoveAcpAgent {
        id: String,
    },
    DecisionModel {
        enabled: bool,
        provider: String,
        model: String,
    },
    Connection {
        url: String,
        token: SecretEditDto,
    },
    Typesafe {
        url: String,
        key: SecretEditDto,
    },
    Provider {
        id: String,
        create: bool,
        harness: String,
        endpoint: String,
        models: Vec<String>,
        default_model: String,
        api_key_env: String,
        key: SecretEditDto,
        environment: Vec<EnvironmentEditDto>,
        wire_api: String,
    },
    Observability {
        settings: ObservabilitySettingsDto,
    },
}

/// Ticket numbering options passed to `initialize_project`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TicketNumberingDto {
    pub key_prefix: Option<String>,
    pub number_existing: bool,
}

/// Result of initializing a project against Sacrum and local config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InitializeProjectResultDto {
    pub slug: String,
    pub project_id: String,
    pub project_name: String,
    pub path: String,
    pub project_created: bool,
}

/// Validation result for checking a candidate project name/path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ProjectNameCheckDto {
    Available { slug: String },
    AlreadyAdded { slug: String },
    Taken { slug: String, path: String },
    Unusable,
}

/// Project ticket numbering summary returned by `get_project_numbering`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectNumberingDto {
    pub key_prefix: Option<String>,
    pub key_prefix_locked: bool,
    pub ticket_count: u32,
}

/// Authenticated Sacrum project scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectScopeDto {
    pub project_id: String,
    pub connection_id: String,
}

/// Workflow bundled with its assigned tasks.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WorkflowWithTasksDto {
    pub workflow: Workflow,
    pub tasks: Vec<Task>,
}

/// Per-step task counts grouped by hierarchy level.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PipelineTaskCountsDto {
    pub epic: i32,
    pub ticket: i32,
    pub task: i32,
}

/// Outbound intra-workflow step transition inside a pipeline summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PipelineStepTransitionDto {
    pub id: String,
    pub from_step_id: String,
    pub to_step_id: String,
    pub label: String,
    #[serde(default)]
    pub session: Option<SessionDirective>,
}

/// Step entry with preloaded aggregates inside `PipelineWorkflowDto`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PipelineStepDto {
    pub id: String,
    pub name: String,
    pub goal: Option<String>,
    pub step_order: i32,
    pub step_type: String,
    pub workflow_id: String,
    pub task_counts: PipelineTaskCountsDto,
    pub transitions_to: Vec<String>,
    pub transitions: Vec<PipelineStepTransitionDto>,
    pub active_count: i32,
}

/// Inter-workflow transition entry returned by `get_pipeline_summary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PipelineWorkflowTransitionDto {
    pub id: String,
    pub from_workflow_id: String,
    pub to_workflow_id: String,
    pub target_step_id: Option<String>,
    pub label: String,
}

/// Workflow entry inside `PipelineSummaryDto`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PipelineWorkflowDto {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub initial_step_id: Option<String>,
    pub kanban_column: Option<String>,
    pub factory_name: Option<String>,
    pub is_default: bool,
    pub display_order: i32,
    pub workflow_steps: Vec<PipelineStepDto>,
    pub transitions: Vec<PipelineWorkflowTransitionDto>,
}

/// Full pipeline summary returned by `get_pipeline_summary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PipelineSummaryDto {
    pub workflows: Vec<PipelineWorkflowDto>,
}

/// DTO for creating a workflow step.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CreateStepRequest {
    pub workflow_id: WorkflowId,
    pub name: String,
    pub goal: Option<String>,
    pub order: i32,
    pub transitions_to: Vec<StepId>,
    #[serde(default)]
    pub transition_sessions: BTreeMap<StepId, SessionDirective>,
    #[serde(default)]
    pub step_type: StepType,
    #[serde(default)]
    pub harness: Option<StepHarness>,
    #[serde(default)]
    pub config: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    pub persistence_options: Option<serde_json::Value>,
}

/// Daemon credential metadata returned by `get_daemon_enrollment_metadata`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DaemonCredentialMetadataDto {
    pub id: String,
    pub credential_kind: String,
    pub status: String,
    pub expires_at: String,
    pub consumed_at: Option<String>,
    pub revoked_at: Option<String>,
    pub inserted_at: Option<String>,
    pub updated_at: Option<String>,
}

/// Daemon enrollment metadata snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DaemonEnrollmentMetadataDto {
    pub daemon_id: String,
    pub status: String,
    pub enrolled_at: Option<String>,
    pub credentials: Vec<DaemonCredentialMetadataDto>,
}

/// One-time daemon enrollment bootstrap payload (never logged or persisted).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct DaemonBootstrapDto {
    pub daemon: Daemon,
    pub enrollment_token: String,
    pub expires_at: String,
}

/// Daemon rename update preserving unchanged vs clear vs set semantics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum DaemonNameUpdateDto {
    Unchanged,
    Clear,
    Set { value: String },
}

/// Scoped daemon fleet snapshot returned by `list_daemon_fleet`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct DaemonFleetSnapshotDto {
    pub connection_id: String,
    pub daemons: Vec<Daemon>,
}

/// Scoped daemon detail snapshot returned by `get_daemon`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct DaemonDetailSnapshotDto {
    pub connection_id: String,
    pub daemon: Option<Daemon>,
}

/// Scoped daemon enrollment metadata snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DaemonEnrollmentSnapshotDto {
    pub connection_id: String,
    pub metadata: Option<DaemonEnrollmentMetadataDto>,
}

/// Scoped daemon mutation result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct DaemonMutationResultDto {
    pub connection_id: String,
    pub daemon: Daemon,
}

/// Scoped daemon bootstrap result returned by `create_daemon` / `rotate_daemon_credentials`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct DaemonBootstrapResultDto {
    pub connection_id: String,
    pub bootstrap: DaemonBootstrapDto,
}

/// Which projects are available where, as returned by `list_project_locations`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectLocationsSnapshotDto {
    pub connection_id: String,
    pub project_locations: ProjectLocations,
}

/// Confirms a `set_project_location`; list again for the resulting state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectLocationMutationResultDto {
    pub connection_id: String,
}

/// Where tasks run, as returned by `list_task_placements`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TaskPlacementsSnapshotDto {
    pub connection_id: String,
    pub placements: Vec<TaskPlacement>,
}

/// What became of each task of a `place_tasks`; some may have been refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TaskPlacementResultsDto {
    pub connection_id: String,
    pub results: Vec<PlacementResult>,
}

/// What a project needs from a machine and which repositories it consists of,
/// as returned by `get_project_placement`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectPlacementSnapshotDto {
    pub connection_id: String,
    pub placement: ProjectPlacement,
}

/// The policy that `set_project_placement_policy` stored. Null when cleared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectPolicyMutationResultDto {
    pub connection_id: String,
    pub policy: Option<PlacementPolicy>,
}

/// What a task needs from a machine, as returned by `get_task_placement_policy`
/// and `set_task_placement_additions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TaskPlacementPolicySnapshotDto {
    pub connection_id: String,
    pub policy: TaskPlacementPolicy,
}

/// What a draft would mean, as returned by `preview_requirements`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RequirementsPreviewSnapshotDto {
    pub connection_id: String,
    pub preview: RequirementsPreview,
}

/// Confirms a `save_requirements`; read again for the resulting state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RequirementsMutationResultDto {
    pub connection_id: String,
    pub saved: RequirementsSaved,
}

/// The repository after a `change_project_repository`. Null once removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectRepositoryMutationResultDto {
    pub connection_id: String,
    pub repository: Option<ProjectRepository>,
}

/// What daemons said about their tools and services, as returned by
/// `list_capability_evidence`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CapabilityEvidenceSnapshotDto {
    pub connection_id: String,
    pub daemons: Vec<DaemonEvidence>,
}

/// What a task's owning location answered to `read_remote_workspace`.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RemoteWorkspaceSnapshotDto {
    pub connection_id: String,
    pub answer: WorkspaceReadAnswer,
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
    /// Outer `Some` updates; inner `None` clears the description.
    pub description: Option<Option<String>>,
    /// Outer `Some` updates; inner `None` clears the priority.
    pub priority: Option<Option<Priority>>,
    #[serde(default)]
    pub add_tags: Vec<String>,
    #[serde(default)]
    pub remove_tags: Vec<String>,
    pub level: Option<String>,
    pub archived: Option<bool>,
    /// Outer `Some` updates; inner `None` clears the worktree path.
    pub worktree: Option<Option<String>>,
}

/// DTO for creating a Sacrum workflow.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct CreateWorkflowRequest {
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub order: i32,
    #[serde(default)]
    pub is_default: bool,
    pub kanban_column: Option<String>,
    pub factory_name: Option<String>,
}

/// DTO for updating a Sacrum workflow.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct UpdateWorkflowRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub clear_description: bool,
    pub order: Option<i32>,
    pub is_default: Option<bool>,
    pub kanban_column: Option<String>,
    #[serde(default)]
    pub clear_kanban_column: bool,
    pub factory_name: Option<String>,
    #[serde(default)]
    pub clear_factory_name: bool,
}

/// Workflow transition enriched with endpoint workflow names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct WorkflowTransitionDetailsDto {
    pub id: Option<String>,
    pub from_workflow_id: String,
    pub from_workflow_name: String,
    pub to_workflow_id: String,
    pub to_workflow_name: String,
    pub label: String,
    pub target_step_id: Option<String>,
}

/// Attachment target for creating an artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ArtifactAttachmentDto {
    Project,
    Task { task_id: String },
}

/// DTO for updating a Sacrum workflow step.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct UpdateStepRequest {
    pub name: Option<String>,
    pub goal: Option<String>,
    pub harness: Option<StepHarness>,
    #[serde(default)]
    pub config: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    pub persistence_options: Option<serde_json::Value>,
    #[serde(default)]
    pub clear_persistence_options: bool,
    pub order: Option<i32>,
    pub transitions_to: Option<Vec<StepId>>,
    #[serde(default)]
    pub transition_sessions: BTreeMap<StepId, Option<SessionDirective>>,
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

/// Review thread change notification pushed over WebSocket.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThreadChangedDto {
    pub project_id: String,
    pub thread_id: Uuid,
    pub thread: Option<ReviewThread>,
}

/// Review thread catalog recovery completion event pushed over WebSocket.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThreadCatalogRecoveredDto {
    pub project_id: String,
}

/// Review thread catalog recovery request event pushed over WebSocket.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThreadCatalogRecoveryNeededDto {
    pub project_id: String,
}

/// Status of the local chat catalog subsystem.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CatalogStatusPayload {
    pub active_conversations: u32,
    pub has_store: bool,
    pub has_annotations: bool,
    pub has_intelligence: bool,
}

/// Takes null but no missing field, so that a forgotten one never clears a policy.
fn explicit<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer)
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
    SaveSharedSettings {
        revision: String,
        edit: SettingsEditDto,
    },
    InitializeProject {
        path: String,
        name: Option<String>,
        numbering: TicketNumberingDto,
    },
    CheckProjectName {
        path: String,
        name: String,
    },
    ListBackendProjects,
    GetProjectNumbering {
        project_id: String,
    },
    SetProjectKeyPrefix {
        project_id: String,
        key_prefix: Option<String>,
    },
    GetCurrentProjectScope,
    GetCurrentProjectPath,
    HasProjectSelected,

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
    SyncDependencies {
        task_id: String,
        depends_on_ids: Vec<String>,
    },
    AddTaskSection {
        task_id: String,
        section_type: SectionType,
        content: String,
    },
    EditSection {
        task_id: String,
        section_type: SectionType,
        ordinal: u32,
        new_content: String,
    },
    ToggleTaskSectionDone {
        task_id: String,
        section_type: SectionType,
        order: u32,
    },
    SwapSections {
        task_id: String,
        section_type: SectionType,
        first_ordinal: u32,
        second_ordinal: u32,
    },
    RemoveTaskSection {
        task_id: String,
        section_type: SectionType,
        order: u32,
    },
    AddCriterionRef {
        task_id: String,
        section_ordinal: u32,
        file_path: String,
        line_number: Option<u32>,
        name: Option<String>,
    },
    AddCodeRef {
        task_id: String,
        reference: CodeRef,
    },
    RemoveCodeRefs {
        task_id: String,
        indices: Option<Vec<u32>>,
    },
    ReplaceCodeRefs {
        task_id: String,
        refs: Vec<CodeRef>,
    },

    // --- Sacrum Workflows & Steps ---
    ListWorkflows,
    GetWorkflow {
        workflow_id: String,
    },
    GetWorkflowWithTasks {
        workflow_id: String,
    },
    GetWorkflowWithTaskDetails {
        workflow_id: String,
    },
    GetPipelineSummary,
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
        #[serde(default)]
        workflow_id: Option<String>,
    },
    CreateWorkflowTransition {
        from_workflow_id: String,
        to_workflow_id: String,
        label: Option<String>,
        target_step_id: Option<String>,
    },
    DeleteWorkflowTransition {
        from_workflow_id: String,
        to_workflow_id: String,
    },
    ListStepsForWorkflow {
        workflow_id: String,
    },
    GetStep {
        step_id: String,
    },
    CreateStep {
        options: CreateStepRequest,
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
        attachment: ArtifactAttachmentDto,
        #[serde(default)]
        metadata: Option<ArtifactLinkMetadata>,
        #[serde(default)]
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
    SaveStatechartArtifact {
        body: String,
        ticket_id: String,
    },
    SaveFlowArtifact {
        body: String,
        ticket_id: String,
    },
    ListArtifactPresentations,
    FindArtifactPresentation {
        artifact_id: String,
    },

    // --- Sacrum Runs & Executions ---
    RunWorkflow {
        task_id: String,
        #[serde(default)]
        max_concurrency: Option<i32>,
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
    GetExecutionLogs {
        execution_id: String,
    },
    GetActiveRun {
        task_id: String,
    },
    GetTaskRuns {
        task_id: String,
    },
    GetTaskSubtreeExecutionSummary {
        task_id: String,
    },
    GetTaskRunHistory {
        include_completed: bool,
        search: Option<String>,
        after: Option<TaskRunHistoryCursor>,
        limit: Option<u32>,
    },
    GetRunLogPage {
        run_id: String,
        before: Option<String>,
    },
    /// One page of a root run and its descendants, in every status.
    GetRunTreePage {
        project_id: String,
        root_run_id: String,
        before: Option<String>,
    },
    GetRunExecutionsPage {
        run_id: String,
        before: Option<String>,
    },
    /// What one step execution originally ran with and produced.
    GetStepEvidence {
        run_id: String,
        execution_id: String,
    },
    /// One version of an artifact as it was written, whatever replaced it.
    GetArtifactRevision {
        artifact_id: String,
        revision: i32,
    },
    GetRunArtifacts {
        run_id: String,
    },
    GetRunArtifact {
        run_id: String,
        artifact_id: String,
    },
    GetTaskRunTrace {
        run_id: String,
    },
    GetHumanInputDraft {
        execution_id: String,
    },
    SetHumanInputDraft {
        execution_id: String,
        values: serde_json::Map<String, serde_json::Value>,
    },
    SubmitHumanInputDraft {
        execution_id: String,
    },

    // --- Sacrum Daemons ---
    GetSacrumConnectionIdentity,
    ListDaemons,
    ListDaemonFleet {
        connection_id: String,
    },
    GetDaemon {
        connection_id: String,
        daemon_id: String,
    },
    GetDaemonEnrollmentMetadata {
        connection_id: String,
        daemon_id: String,
    },
    CreateDaemon {
        connection_id: String,
        name: Option<String>,
    },
    RenameDaemon {
        connection_id: String,
        daemon_id: String,
        name: DaemonNameUpdateDto,
    },
    SetDaemonMaxConcurrency {
        connection_id: String,
        daemon_id: String,
        max_concurrency: i32,
    },
    ClearDaemonMaxConcurrency {
        connection_id: String,
        daemon_id: String,
    },
    RevokeDaemon {
        connection_id: String,
        daemon_id: String,
    },
    UnregisterDaemon {
        connection_id: String,
        daemon_id: String,
    },
    RotateDaemonCredentials {
        connection_id: String,
        daemon_id: String,
    },
    ListProjectLocations {
        connection_id: String,
    },
    /// Compare commits that locations reported with the integration branch, as
    /// this machine's checkouts of the projects know it.
    CompareRevisions {
        projects: Vec<ProjectRevisions>,
    },
    /// What release this installation has, what is newer, and how its last
    /// update went.
    UpdateStatus,
    /// Look for a newer release now.
    CheckForUpdate,
    /// Install an offered release once nothing would be interrupted. Only send
    /// it when the user approved exactly this release.
    InstallUpdate {
        version: String,
        build: String,
    },
    SetProjectLocation {
        connection_id: String,
        project_id: ProjectId,
        location_id: Uuid,
        enabled: bool,
    },
    ListTaskPlacements {
        connection_id: String,
        task_ids: Vec<TaskId>,
    },
    PlaceTasks {
        connection_id: String,
        task_ids: Vec<TaskId>,
        change: PlacementChange,
    },
    GetProjectPlacement {
        connection_id: String,
        project_id: ProjectId,
    },
    /// Replace the whole policy. An explicit null clears it.
    SetProjectPlacementPolicy {
        connection_id: String,
        project_id: ProjectId,
        #[serde(deserialize_with = "explicit")]
        policy: Option<PlacementPolicy>,
    },
    GetTaskPlacementPolicy {
        connection_id: String,
        task_id: TaskId,
    },
    /// Replace all additions. An explicit null clears them.
    SetTaskPlacementAdditions {
        connection_id: String,
        task_id: TaskId,
        #[serde(deserialize_with = "explicit")]
        additions: Option<PlacementPolicy>,
    },
    /// What saving a draft would change, and which machines fit it. Saves
    /// nothing.
    PreviewRequirements {
        connection_id: String,
        draft: RequirementsDraft,
    },
    SaveRequirements {
        connection_id: String,
        draft: RequirementsDraft,
    },
    ChangeProjectRepository {
        connection_id: String,
        change: RepositoryChange,
    },
    ListCapabilityEvidence {
        connection_id: String,
    },
    /// Read a task's changes or conversations from the location that owns it.
    /// Never answered from this machine's own checkout or chats.
    ReadRemoteWorkspace {
        connection_id: String,
        target: WorkspaceReadTarget,
        operation: WorkspaceReadOperation,
    },

    // --- Sacrum Notifications ---
    ListNotifications {
        #[serde(default)]
        after_inserted_at: Option<String>,
        #[serde(default)]
        after_id: Option<NotificationId>,
        #[serde(default)]
        limit: Option<u32>,
        #[serde(default)]
        unread_only: bool,
    },
    MarkNotificationsRead {
        ids: Vec<NotificationId>,
    },

    // --- Chat runtime (concrete specta-derived command/snapshot envelopes) ---
    ChatCommand {
        command: Box<ChatRuntimeCommand>,
    },
    ChatQuerySnapshot {
        query: ChatRuntimeSnapshotQuery,
    },

    // --- Typed local_chat session / queue / index / transcript / annotation / permission RPCs ---
    GetSupportedLocalChatHarnesses,
    PrewarmLocalChatSession {
        input: Box<CreateLocalChatSessionInput>,
    },
    ReleaseLocalChatStandby {
        chat_session_id: String,
    },
    CreateLocalChatSession {
        input: Box<CreateLocalChatSessionInput>,
    },
    RefreshLocalChatSessionGate {
        backend_session_id: String,
        gate: Box<LocalChatGateBinding>,
    },
    SendLocalChatMessage {
        backend_session_id: String,
        content: String,
        #[serde(default)]
        settings: Option<LocalChatTurnSettings>,
    },
    /// Repeating a `request_id` returns its recorded outcome, never a second send.
    SubmitLocalChatMessage {
        backend_session_id: String,
        request_id: String,
        content: String,
        settings: LocalChatTurnSettings,
    },
    LocalChatDeliveryQueue {
        backend_session_id: String,
        action: QueueAction,
    },
    CompactLocalChatSession {
        backend_session_id: String,
    },
    SteerLocalChatTurn {
        backend_session_id: String,
        expected_turn_id: String,
        content: String,
    },
    InterruptLocalChatTurn {
        backend_session_id: String,
        #[serde(default)]
        expected_turn_id: Option<String>,
    },
    CloseLocalChatSession {
        backend_session_id: String,
    },
    SetLocalChatRecordingWorktree {
        backend_session_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
        #[serde(default)]
        intended_branch: Option<String>,
    },
    InferLocalChatSessionTitle {
        input: InferLocalChatSessionTitleInput,
    },
    LoadLocalChatSessionIndex,
    RecoverLocalChatSessionIndex,
    SaveLocalChatSessionIndex {
        input: SaveLocalChatSessionIndexInput,
    },
    LoadLocalChatQueues,
    SaveLocalChatQueue {
        session_id: String,
        #[serde(default)]
        session: Option<Box<LocalChatSessionIndexEntry>>,
    },
    LoadChatWorkspace {
        scope: ChatWorkspaceScope,
    },
    SaveChatWorkspace {
        input: SaveChatWorkspaceInput,
    },
    LoadChatDrafts {
        scope: ChatWorkspaceScope,
    },
    LoadChatDraftRevisions {
        scope: ChatWorkspaceScope,
    },
    SaveChatDraft {
        input: SaveChatDraftInput,
    },
    ClearChatDraft {
        input: ClearChatDraftInput,
    },
    FlushChatPersistence,
    LoadLocalChatAnnotations {
        session_id: String,
    },
    DeleteLocalChatAnnotations {
        session_id: String,
    },
    DiscoverLocalChatChildSessions {
        input: LoadLocalChatSessionReplayInput,
    },
    LoadLocalChatSessionReplay {
        input: LoadLocalChatSessionReplayInput,
    },
    ResolvePermissionRequest {
        request_id: String,
        decision: LocalPermissionDecision,
    },
    LoadAcpTranscript {
        session_id: String,
    },
    RecoverAcpTranscript {
        provider_id: String,
        provider_resume_id: String,
        working_dir: String,
    },

    // --- Chat intelligence (attention & tool activity) ---
    ClassifyChatTurnAttention {
        input: TurnAttentionInput,
    },
    AnalyzeToolActivities {
        calls: Vec<ActivityInput>,
    },
    ClassifyToolOperations {
        commands: Vec<String>,
        #[serde(default)]
        project_path: Option<String>,
        #[serde(default)]
        session_id: Option<String>,
    },

    // --- Chat catalog & review catalog ---
    ExportLocalChatCatalogDiagnostic,
    LoadLocalChatProjectHistory {
        project_id: String,
        include_completed: bool,
    },
    LoadCachedLocalChatProjectExclusions {
        project_id: String,
    },
    MoveLocalChat {
        chat_id: String,
        source_path: String,
        destination_id: String,
        mutation_id: String,
    },
    ListReviewThreads {
        project_id: String,
    },
    PutReviewThread {
        project_id: String,
        thread_id: Uuid,
        payload: ReviewThreadUpdate,
    },
    TombstoneReviewThread {
        project_id: String,
        thread_id: Uuid,
    },
    CheckReviewAnchorWorktree {
        worktree: String,
    },
    CaptureReviewAnchor {
        request: ReviewAnchorRequest,
    },
    MapReviewThreads {
        worktree: String,
        threads: Vec<ReviewMappingRequest>,
    },
    FollowDiscussionEdit {
        request: DiscussionEditRequest,
    },
    ReadReviewAnchor {
        worktree: String,
        thread_id: Uuid,
        range: ReviewLineRange,
    },

    // --- GitHub ---
    ResolveWorktreeGithub {
        worktree_path: String,
        branch: String,
    },
    PollGithubPrs {
        requests: Vec<GithubPrPollRequest>,
    },
    GetGithubCiRun {
        request: GithubCiRunRequest,
    },
    RerunGithubPrCheck {
        worktree_path: String,
        branch: String,
        repo: String,
        pr_number: u32,
        check_id: String,
    },
    CancelGithubPrCheck {
        worktree_path: String,
        branch: String,
        repo: String,
        pr_number: u32,
        check_id: String,
    },
    GetWorktreePublishedHead {
        worktree_path: String,
        branch: String,
    },
    GetGithubPrReviewThreads {
        worktree_path: String,
        branch: String,
        repo: String,
        pr_number: u32,
        refresh: Option<bool>,
    },
    WriteGithubPrReviewThread {
        worktree_path: String,
        branch: String,
        repo: String,
        pr_number: u32,
        write: GithubThreadWrite,
    },
    MapWorktreePrReviewThreads {
        worktree_path: String,
        request: GithubThreadMappingRequest,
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
    GetLocalFileRoots {
        project_root: String,
    },
    WorktreeFileExists {
        worktree_path: String,
        path: String,
    },
    LoadWorktreeChanges {
        worktree_path: String,
        request: ComparisonRequest,
    },
    LoadChangeSides {
        worktree_path: String,
        comparison: ComparisonSnapshot,
        path: String,
        old_path: Option<String>,
        semantic: bool,
    },
    WalkPieces {
        files: Vec<NewFilePatch>,
    },
    CodeIntelligence {
        worktree_path: String,
        snapshot: IntelligenceSnapshot,
        request: IntelligenceRequest,
    },
    ListWorktreeDirectory {
        worktree_path: String,
        path: String,
    },
    ReadWorktreeFile {
        worktree_path: String,
        path: String,
    },
    ReadWorktreeBaselineFile {
        worktree_path: String,
        path: String,
        commit: String,
    },
    SaveWorktreeFile {
        worktree_path: String,
        path: String,
        contents: String,
        expected_revision: String,
    },

    // --- Chat Association ---
    ResolveChatCheckout {
        project_root: Option<String>,
        worktree_path: Option<String>,
    },
    GetMainChatWorktree {
        project_root: String,
    },
    ResolveChatAssociation {
        input: AssociationInput,
    },
    ResolveChatAssociationEntity {
        project_root: String,
        id: String,
    },

    // --- Reviews of branches ---
    /// A project's reviews, most recently updated first.
    ListReviews {
        project_id: String,
    },
    /// The ticket each review is for, in the order asked; null when that is
    /// not one ticket. The project must be the active one.
    GetReviewTickets {
        project_id: String,
        review_ids: Vec<String>,
    },
    /// The branches a review can start from, as of the last fetch.
    ListReviewBranches {
        project_id: String,
    },
    /// Fetch every remote, then list the branches.
    FetchReviewBranches {
        project_id: String,
    },
    /// How much a branch changes; `remote` names where it is when it is not
    /// local.
    MeasureReviewBranch {
        project_id: String,
        branch: String,
        remote: Option<String>,
    },
    /// The project's review of a branch, made if there is none, with the
    /// branch checked out.
    OpenReview {
        project_id: String,
        request: OpenReviewRequest,
    },
    GetReview {
        review_id: String,
    },
    /// What a revision of a review changes.
    GetReviewChanges {
        revision_id: String,
    },
    /// What the review's branch is for: what its pull request `pr` says,
    /// else its ticket, else its commits.
    GetReviewIntent {
        review_id: String,
        pr: Option<ReviewStoryPr>,
    },
    /// Mark the review's chunks with this fingerprint reviewed or unread.
    SetChunkReviewed {
        review_id: String,
        fingerprint: String,
        reviewed: bool,
    },
    /// Start a discussion a review owns. Its agent, started by creating the
    /// chat session of the same ID, only reads.
    StartReviewDiscussion {
        review_id: String,
        anchor: ReviewDiscussionAnchor,
        /// What is asked first. It names the discussion; sending it to the
        /// agent is the caller's.
        question: String,
    },
    /// Delete a review's discussion and its conversation.
    DeleteReviewDiscussion {
        discussion_id: String,
    },
    /// What an edit asked for in a discussion changed.
    GetReviewEditChanges {
        edit_id: String,
    },
    /// Take back what an edit changed; refused when those lines changed since.
    UndoReviewEdit {
        edit_id: String,
    },
    /// Start a discussion on a finding's code, to be edited in. The finding is
    /// fixed once an edit there changed something.
    FixReviewFinding {
        review_id: String,
        finding_id: String,
    },
    /// Take in what a source found wrong with a revision, whole or not at
    /// all.
    ReportReviewFindings {
        review_id: String,
        report: ReviewReport,
    },
    /// A source says one of its findings is fixed.
    ResolveReviewFinding {
        review_id: String,
        source: String,
        key: String,
        #[serde(default)]
        #[specta(optional)]
        note: Option<String>,
    },
    /// The user says a finding does not apply, and why.
    DismissReviewFinding {
        review_id: String,
        finding_id: String,
        reason: String,
    },
    ReopenReviewFinding {
        review_id: String,
        finding_id: String,
    },
    /// Fit a review's story to the code, or write a new one. Returns once
    /// that has begun.
    UpdateBranchStory {
        review_id: String,
        mode: StoryMode,
        #[serde(default)]
        #[specta(optional)]
        model: Option<DiscussionModelDto>,
    },
    /// Stop writing a review's story; the one before stays.
    StopBranchStory {
        review_id: String,
    },
    /// Delete a review and its discussions; its branch and worktree stay.
    DeleteReview {
        review_id: String,
    },
    /// Refused while the worktree holds uncommitted work, unless
    /// `discard_uncommitted` confirms losing it.
    RemoveReviewWorktree {
        review_id: String,
        discard_uncommitted: bool,
    },

    /// The pull request of each branch, read from GitHub.
    GetBranchPrs {
        project_id: String,
        branches: Vec<PrBranch>,
    },
    /// Where each branch stands against what is published of it, as last
    /// fetched.
    GetBranchStandings {
        project_id: String,
        branches: Vec<SyncBranch>,
    },
    /// Ask the remote what it has of a review's branch.
    FetchReviewBranch {
        review_id: String,
        pr_head: Option<String>,
    },
    /// Fast-forward a review's branch; refused when that would touch
    /// uncommitted work.
    UpdateReviewBranch {
        review_id: String,
        pr_head: Option<String>,
    },

    // --- Realtime ---
    RealtimeStatus,
}

/// Typed result payload for `LocalServerRequest`.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum LocalServerResult {
    Unit,
    Bool(bool),
    String(String),
    StringList(Vec<String>),
    OptionalString(Option<String>),
    Health(HealthResponse),
    SessionInfo(SessionInfo),
    Projects(Vec<LocalProjectSummary>),
    CurrentProject(Option<LocalProjectSummary>),
    ProjectScope(Option<ProjectScopeDto>),
    ProjectNameCheck(ProjectNameCheckDto),
    ProjectNumbering(ProjectNumberingDto),
    InitializeProject(InitializeProjectResultDto),
    SacrumConfigStatus(SacrumConfigSummary),
    SharedSettings(RedactedSharedSettings),
    SharedSettingsDetail(SharedSettingsDto),
    BackendProjects(Vec<BackendProjectSummary>),
    Tasks(Vec<Task>),
    Task(Task),
    TaskId(String),
    Section(Section),
    Workflows(Vec<Workflow>),
    Workflow(Workflow),
    WorkflowWithTasks(WorkflowWithTasksDto),
    PipelineSummary(PipelineSummaryDto),
    WorkflowTransitions(Vec<WorkflowTransitionDetailsDto>),
    Steps(Vec<Step>),
    Step(Option<Step>),
    CreatedStep(Step),
    Artifacts(Vec<Artifact>),
    Artifact(Artifact),
    OptionalArtifact(Option<Artifact>),
    Executions(Vec<StepExecution>),
    Execution(Option<StepExecution>),
    SessionLogs(Vec<SessionLog>),
    TaskRun(Option<TaskRun>),
    StartedRun(TaskRun),
    TaskRuns(Vec<TaskRun>),
    TaskSubtreeExecutionSummary(TaskSubtreeExecutionSummary),
    TaskRunHistory(TaskRunHistoryPage),
    RunLogPage(RunLogPage),
    RunTreePage(RunTreePage),
    RunExecutionsPage(RunExecutionsPage),
    StepEvidence(StepEvidence),
    ArtifactRevision(ArtifactRevision),
    RunArtifacts(Vec<RunArtifact>),
    TaskRunTrace(TaskRunTrace),
    OptionalGateDraft(Option<GateDraft>),
    GateDraft(GateDraft),
    Daemons(Vec<DaemonRecordSummary>),
    Daemon(Option<DaemonRecordSummary>),
    DaemonFleet(DaemonFleetSnapshotDto),
    DaemonDetail(DaemonDetailSnapshotDto),
    DaemonEnrollment(DaemonEnrollmentSnapshotDto),
    DaemonMutation(DaemonMutationResultDto),
    DaemonBootstrap(DaemonBootstrapResultDto),
    ProjectLocations(ProjectLocationsSnapshotDto),
    ProjectFreshness(Vec<ProjectFreshness>),
    UpdateStatus(UpdateStatus),
    ProjectLocationMutation(ProjectLocationMutationResultDto),
    TaskPlacements(TaskPlacementsSnapshotDto),
    TaskPlacementResults(TaskPlacementResultsDto),
    ProjectPlacement(ProjectPlacementSnapshotDto),
    ProjectPolicyMutation(ProjectPolicyMutationResultDto),
    TaskPlacementPolicy(TaskPlacementPolicySnapshotDto),
    RequirementsPreview(RequirementsPreviewSnapshotDto),
    RequirementsMutation(RequirementsMutationResultDto),
    ProjectRepositoryMutation(ProjectRepositoryMutationResultDto),
    CapabilityEvidence(CapabilityEvidenceSnapshotDto),
    RemoteWorkspace(RemoteWorkspaceSnapshotDto),
    NotificationPage(NotificationPage),
    Notifications(Vec<Notification>),
    ChatOutput(ChatRuntimeCommandOutput),
    ChatSnapshot(ChatRuntimeSnapshot),
    LocalChatHarnessCatalog(LocalChatHarnessCatalog),
    OptionalQueueView(Option<QueueView>),
    QueueView(QueueView),
    TurnAccepted(Accepted),
    InferredSessionTitle(InferLocalChatSessionTitleOutput),
    LocalChatSessionIndex(Vec<LocalChatSessionIndexEntry>),
    ChatWorkspaceSnapshot(Option<PersistedChatWorkspaceSnapshot>),
    ChatWorkspaceSaveOutcome(ChatWorkspaceSaveOutcome),
    ChatDrafts(Vec<PersistedChatDraft>),
    ChatDraftRevisions(BTreeMap<String, u64>),
    ChatDraftSaveOutcome(ChatDraftSaveOutcome),
    LocalChatAnnotations(Vec<LocalChatAnnotation>),
    LocalChatChildSessions(Vec<LocalChatChildSession>),
    LocalChatSessionReplay(LoadLocalChatSessionReplayOutput),
    LocalPermissionDecision(LocalPermissionDecision),
    RecoveredAcpMessages(Vec<RecoveredAcpMessage>),
    TurnAttention(TurnAttention),
    ToolActivityAnalyses(Vec<Option<ActivityAnalysis>>),
    ToolOperationClassifications(Vec<Vec<String>>),
    LocalChatProjectHistory(LocalChatProjectHistory),
    ReviewBranches(ReviewBranches),
    BranchSize(BranchSize),
    BranchReviews(Vec<BranchReview>),
    ReviewTickets(Vec<Option<ReviewTicket>>),
    BranchReview(Box<BranchReview>),
    BranchReviewDetail(Box<BranchReviewDetail>),
    ReviewChanges(Box<ReviewChanges>),
    ReviewIntent(ReviewIntent),
    ReviewDiscussion(Box<ReviewDiscussion>),
    EditUndo(EditUndo),
    ReportedFindings(ReportedFindings),
    WorktreeRemoval(WorktreeRemoval),
    BranchPrs(BranchPrs),
    BranchStandings(Vec<BranchStanding>),
    BranchStanding(BranchStanding),
    BranchUpdate(BranchUpdate),
    ReviewThreads(Vec<ReviewThread>),
    CapturedReviewAnchor(CapturedReviewAnchor),
    MappedReviewThreads(Vec<MappedReviewThread>),
    CatalogStatus(CatalogStatusPayload),
    WorkspaceEntries(Vec<WorkspaceEntry>),
    WorkspaceFile(WorkspaceFileContent),
    RealtimeStatus(RealtimeStatusPayload),
    WorktreeGithub(WorktreeGithub),
    GithubPrPollBatch(GithubPrPollBatch),
    GithubCiRun(Box<GithubCiRun>),
    GithubPrReviewThreads(GithubPrReviewThreads),
    GithubThreadWritten(GithubThreadWritten),
    GithubThreadPositions(Vec<GithubThreadPosition>),
    WorktreeChanges(WorktreeChanges),
    ChangeSides(ChangeSides),
    WalkPieces(Vec<Option<Vec<vertebrae_syntax::semantic::LineSpan>>>),
    IntelligenceAnswer(IntelligenceAnswer),
    DirectoryListing(DirectoryListing),
    FileBody(FileBody),
    SaveOutcome(SaveOutcome),
    ChatCheckoutStatus(ChatCheckoutStatus),
    MainChatWorktree(Option<AssociationWorktree>),
    AssociationResult(AssociationResult),
    AssociationEntity(AssociationEntity),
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
        request: Box<LocalServerRequest>,
    },
    Ping,
}

/// Multiplexed event payload pushed to subscribed WebSocket clients.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "topic", content = "payload", rename_all = "snake_case")]
pub enum WsEventPayload {
    Chat(Box<ChatRuntimeEvent>),
    Realtime(RealtimeUpdate),
    ChatCatalogEntryChanged(Box<vertebrae_chat_runtime::account_catalog::CatalogEntryChanged>),
    ChatCatalogChanged,
    ReviewThreadChanged(ReviewThreadChangedDto),
    ReviewThreadCatalogRecovered(ReviewThreadCatalogRecoveredDto),
    ReviewThreadCatalogRecoveryNeeded(ReviewThreadCatalogRecoveryNeededDto),
    BranchReviewChanged(BranchReviewChanged),
    WorkflowHost {
        phase: String,
        daemon_id: Option<String>,
    },
}

/// Server-to-client WebSocket message frame.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
#[expect(
    clippy::large_enum_variant,
    reason = "Wire frame embeds WsEventPayload directly for flat match and serde ergonomics."
)]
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

fn register_settings_and_project_types(types: &mut specta::TypeCollection) {
    types.register::<LocalProjectSummary>();
    types.register::<SacrumConfigSummary>();
    types.register::<RedactedSharedSettings>();
    types.register::<SecretEditDto>();
    types.register::<EnvironmentEditDto>();
    types.register::<ProviderSettingsDto>();
    types.register::<ObservabilitySettingsDto>();
    types.register::<DecisionModelSettingsDto>();
    types.register::<AcpAgentSettingsDto>();
    types.register::<SharedSettingsDto>();
    types.register::<SettingsEditDto>();
    types.register::<TicketNumberingDto>();
    types.register::<InitializeProjectResultDto>();
    types.register::<ProjectNameCheckDto>();
    types.register::<ProjectNumberingDto>();
    types.register::<ProjectScopeDto>();
    types.register::<BackendProjectSummary>();
}

fn register_workflow_and_daemon_types(types: &mut specta::TypeCollection) {
    types.register::<CreateTaskRequest>();
    types.register::<UpdateTaskRequest>();
    types.register::<WorkflowTransitionDetailsDto>();
    types.register::<ArtifactAttachmentDto>();
    types.register::<WorkflowWithTasksDto>();
    types.register::<PipelineTaskCountsDto>();
    types.register::<PipelineStepTransitionDto>();
    types.register::<PipelineStepDto>();
    types.register::<PipelineWorkflowTransitionDto>();
    types.register::<PipelineWorkflowDto>();
    types.register::<PipelineSummaryDto>();
    types.register::<CreateWorkflowRequest>();
    types.register::<UpdateWorkflowRequest>();
    types.register::<CreateStepRequest>();
    types.register::<UpdateStepRequest>();
    types.register::<StopRunTargetDto>();
    types.register::<DaemonRecordSummary>();
    types.register::<DaemonNameUpdateDto>();
    types.register::<DaemonCredentialMetadataDto>();
    types.register::<DaemonEnrollmentMetadataDto>();
    types.register::<DaemonBootstrapDto>();
    types.register::<DaemonFleetSnapshotDto>();
    types.register::<DaemonDetailSnapshotDto>();
    types.register::<DaemonEnrollmentSnapshotDto>();
    types.register::<DaemonMutationResultDto>();
    types.register::<DaemonBootstrapResultDto>();
    types.register::<ProjectLocationsSnapshotDto>();
    types.register::<ProjectLocationMutationResultDto>();
    types.register::<TaskPlacementsSnapshotDto>();
    types.register::<TaskPlacementResultsDto>();
    types.register::<ProjectPlacementSnapshotDto>();
    types.register::<ProjectPolicyMutationResultDto>();
    types.register::<TaskPlacementPolicySnapshotDto>();
    types.register::<RequirementsDraft>();
    types.register::<RequirementsPreviewSnapshotDto>();
    types.register::<RequirementsMutationResultDto>();
    types.register::<ProjectRepositoryMutationResultDto>();
    types.register::<CapabilityEvidenceSnapshotDto>();
    types.register::<RemoteWorkspaceSnapshotDto>();
    types.register::<NotificationPage>();
}

fn register_chat_event_types(types: &mut specta::TypeCollection) {
    types.register::<ChatRuntimeEvent>();
    types.register::<LocalChatEvent>();
    types.register::<LocalChatSessionInitEvent>();
    types.register::<LocalChatSessionTitleEvent>();
    types.register::<LocalChatSteeringInputEvent>();
    types.register::<LocalChatDeliveredInputEvent>();
    types.register::<LocalChatTurnStartedEvent>();
    types.register::<LocalChatTextEvent>();
    types.register::<LocalChatToolCallEvent>();
    types.register::<LocalChatToolResultEvent>();
    types.register::<LocalChatFileChangeEvent>();
    types.register::<LocalChatSessionUsageEvent>();
    types.register::<LocalChatSessionEndEvent>();
    types.register::<LocalChatSessionErrorEvent>();
    types.register::<LocalChatSessionWarningEvent>();
    types.register::<LocalChatCompactionEvent>();
    types.register::<LocalChatBackgroundWorkEvent>();
    types.register::<LocalChatBackgroundRosterEvent>();
    types.register::<LocalChatAnnotationEvent>();
    types.register::<PermissionRequestEvent>();
    types.register::<PermissionDismissedEvent>();
    types.register::<RealtimeUpdate>();
    types.register::<ConnectionState>();
    types.register::<ProjectedEvent>();
    types.register::<CatalogEvent>();
    types.register::<CatalogChange>();
    types.register::<ReviewThreadChange>();
    types.register::<ReviewThreadChangedDto>();
    types.register::<ReviewThreadCatalogRecoveredDto>();
    types.register::<ReviewThreadCatalogRecoveryNeededDto>();
    types.register::<DiscussionModelDto>();
    types.register::<CodeIntelligenceError>();
}

fn register_chat_rpc_types(types: &mut specta::TypeCollection) {
    types.register::<ChatRuntimeCommand>();
    types.register::<ChatRuntimeSnapshotQuery>();
    types.register::<ChatRuntimeCommandOutput>();
    types.register::<ChatRuntimeSnapshot>();
    types.register::<LocalChatHarnessCatalog>();
    types.register::<CreateLocalChatSessionInput>();
    types.register::<LocalChatTurnSettings>();
    types.register::<LocalChatGateBinding>();
    types.register::<QueueAction>();
    types.register::<QueueView>();
    types.register::<Accepted>();
    types.register::<InferLocalChatSessionTitleInput>();
    types.register::<InferLocalChatSessionTitleOutput>();
    types.register::<LocalChatSessionIndexEntry>();
    types.register::<SaveLocalChatSessionIndexInput>();
    types.register::<PersistedProjectScope>();
    types.register::<PersistedWorkspacePane>();
    types.register::<ChatWorkspaceScope>();
    types.register::<PersistedChatWorkspaceSnapshot>();
    types.register::<SaveChatWorkspaceInput>();
    types.register::<ChatWorkspaceSaveOutcome>();
    types.register::<PersistedChatDraft>();
    types.register::<SaveChatDraftInput>();
    types.register::<ClearChatDraftInput>();
    types.register::<ChatDraftSaveOutcome>();
    types.register::<LocalChatAnnotation>();
    types.register::<LoadLocalChatSessionReplayInput>();
    types.register::<LoadLocalChatSessionReplayOutput>();
    types.register::<LocalChatChildSession>();
    types.register::<LocalPermissionDecision>();
    types.register::<RecoveredAcpMessage>();
    types.register::<TurnAttentionInput>();
    types.register::<TurnAttention>();
    types.register::<ActivityInput>();
    types.register::<ActivityAnalysis>();
    types.register::<LocalChatProjectHistory>();
    types.register::<ReviewThread>();
    types.register::<ReviewThreadUpdate>();
    types.register::<ReviewAnchorError>();
    types.register::<ReviewAnchorRequest>();
    types.register::<CapturedReviewAnchor>();
    types.register::<ReviewMappingRequest>();
    types.register::<MappedReviewThread>();
    types.register::<ReviewAnchorLocation>();
    types.register::<ReviewLineRange>();
    types.register::<DiscussionEditRequest>();
}

/// Export TypeScript definitions for all `local-server` wire types using `specta`.
pub fn export_typescript_bindings() -> Result<String, specta_typescript::ExportError> {
    let mut types = specta::TypeCollection::default();
    types.register::<LocalServerDescriptor>();
    types.register::<HealthResponse>();
    types.register::<SessionInfo>();
    types.register::<ApiError>();
    register_settings_and_project_types(&mut types);
    register_workflow_and_daemon_types(&mut types);
    register_chat_event_types(&mut types);
    register_chat_rpc_types(&mut types);
    types.register::<UpdateStatus>();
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
