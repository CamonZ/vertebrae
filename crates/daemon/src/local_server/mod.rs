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
    ApiError, BackendProjectSummary, CatalogStatusPayload, CreateTaskRequest,
    CreateWorkflowRequest, DaemonRecordSummary, HealthResponse, LOCAL_SERVER_PROTOCOL_VERSION,
    LocalProjectSummary, LocalServerDescriptor, LocalServerRequest, LocalServerResponse,
    LocalServerResult, RealtimeStatusPayload, RedactedSharedSettings, SacrumConfigSummary,
    SessionInfo, StopRunTargetDto, UpdateStepRequest, UpdateTaskRequest, UpdateWorkflowRequest,
    WorkspaceEntry, WorkspaceFileContent, WsClientFrame, WsEventPayload, WsServerFrame, WsTopic,
    export_typescript_bindings,
};
pub use server::LocalServer;
