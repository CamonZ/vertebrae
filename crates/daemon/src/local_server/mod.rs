//! Unified authenticated local-server API hosted by `vtb-daemon`.
//!
//! Exposes Sacrum CRUD, redacted settings/projects, chat-runtime, catalog,
//! workspace operations, and multiplexed WebSocket event subscriptions over a
//! loopback-only HTTP/WebSocket endpoint protected by a per-boot 256-bit bearer
//! token and strict Origin/CSRF checks.

pub mod auth;
pub mod auth_state;
pub mod discovery;
pub mod handlers;
pub mod protocol;
pub mod server;

pub use auth::{
    AuthPolicyError, DEFAULT_ALLOWED_ORIGINS, LocalServerConfig, generate_bearer_token,
    resolve_discovery_path,
};
pub use auth_state::{
    AuthMachineEvent, AuthStepOutcome, ConnectionSlot, ConnectionState, LocalServerAuthMachine,
    ServerLifecycleState, SubscriptionTopic, TraceObservation,
};
pub use handlers::{LocalServerState, dispatch};
pub use protocol::{
    AcpAgentSettingsDto, ApiError, ArtifactAttachmentDto, BackendProjectSummary,
    CapabilityEvidenceSnapshotDto, CatalogStatusPayload, CreateStepRequest, CreateTaskRequest,
    CreateWorkflowRequest, DaemonBootstrapDto, DaemonBootstrapResultDto,
    DaemonCredentialMetadataDto, DaemonDetailSnapshotDto, DaemonEnrollmentMetadataDto,
    DaemonEnrollmentSnapshotDto, DaemonFleetSnapshotDto, DaemonMutationResultDto,
    DaemonNameUpdateDto, DaemonRecordSummary, DecisionModelSettingsDto, EnvironmentEditDto,
    HealthResponse, InitializeProjectResultDto, LOCAL_SERVER_PROTOCOL_VERSION, LocalProjectSummary,
    LocalServerDescriptor, LocalServerRequest, LocalServerResponse, LocalServerResult,
    ObservabilitySettingsDto, PipelineStepDto, PipelineStepTransitionDto, PipelineSummaryDto,
    PipelineTaskCountsDto, PipelineWorkflowDto, PipelineWorkflowTransitionDto,
    ProjectLocationMutationResultDto, ProjectLocationsSnapshotDto, ProjectNameCheckDto,
    ProjectNumberingDto, ProjectPlacementSnapshotDto, ProjectPolicyMutationResultDto,
    ProjectRepositoryMutationResultDto, ProjectScopeDto, ProviderSettingsDto,
    RealtimeStatusPayload, RedactedSharedSettings, RemoteWorkspaceSnapshotDto,
    RequirementsMutationResultDto, RequirementsPreviewSnapshotDto, ReviewThreadCatalogRecoveredDto,
    ReviewThreadCatalogRecoveryNeededDto, ReviewThreadChangedDto, SacrumConfigSummary,
    SecretEditDto, SessionInfo, SettingsEditDto, SharedSettingsDto, StopRunTargetDto,
    TaskPlacementPolicySnapshotDto, TaskPlacementResultsDto, TaskPlacementsSnapshotDto,
    TicketNumberingDto, UpdateStepRequest, UpdateTaskRequest, UpdateWorkflowRequest,
    WorkflowTransitionDetailsDto, WorkflowWithTasksDto, WorkspaceEntry, WorkspaceFileContent,
    WsClientFrame, WsEventPayload, WsServerFrame, WsTopic, export_typescript_bindings,
};
pub use server::LocalServer;
