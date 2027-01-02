pub mod artifact_store;
pub use artifact_store::ArtifactStore;
pub mod decision_model;
pub mod error;
pub mod execution_service;
pub mod execution_settings;
pub mod id;
pub mod model_catalog;
pub mod models;
pub mod notification_service;
pub mod orchestrator;
pub mod provider;
pub use decision_model::DecisionModelConfig;
pub mod service;

pub mod run_history;
pub mod session;
pub mod step_constraints;
pub mod step_harness;

pub mod workflow_bundle;
pub mod workflow_service;

// Re-export main types for convenience

pub use error::{HumanInputRejection, ServiceError, ServiceResult};
pub use execution_service::{
    ExecutionMutationCallback, ExecutionMutationEvent, StopRunTarget, TASK_RUN_HISTORY_PAGE_MAX,
    TaskRunHistoryCursor, TaskRunHistoryEntry, TaskRunHistoryPage, TaskRunHistoryQuery,
    TaskRunHistoryTask, TaskSubtreeExecutionSummary, TaskSubtreeRunTarget,
    UpdateExecutionStatusParams,
};
pub use execution_settings::{OutputVerbosity, SpeedTier};
#[cfg(any(test, feature = "test-support"))]
pub use id::fixture_id;
pub use id::{
    ArtifactId, Id, InvalidId, InvalidTaskKey, InvalidTaskRef, NotificationId, ProjectId,
    ProjectRepositoryId, SessionLogId, StepExecutionId, StepId, TaskId, TaskKey, TaskRef,
    TaskRunId, UserId, WorkflowId, WorkflowTransitionId, is_short_id,
};
pub use model_catalog::{
    BuiltinProvider, DEFAULT_TYPESAFE_MODEL, ProviderAgentOptionMismatch, ProviderModelMismatch,
    ProviderPersonalityMismatch, ProviderReasoningEffortMismatch, ProviderVerbosityMismatch,
    SUPPORTED_CLAUDE_REASONING_EFFORTS, SUPPORTED_OPENAI_REASONING_EFFORTS, classify_model,
    harness_reasoning_efforts, normalize_harness_personality, normalize_harness_reasoning_effort,
    normalize_harness_verbosity, normalize_personality, validate_harness_agent_config,
    validate_harness_reasoning_effort, validate_provider_model,
    validate_provider_model_with_codex_provider,
};
pub use notification_service::{
    NOTIFICATION_BATCH_MAX, NOTIFICATION_MESSAGE_MAX_BYTES, Notification, NotificationCursor,
    NotificationPage, NotificationPageQuery, NotificationSeverity, validate_notification_message,
};
pub use orchestrator::{
    ORCHESTRATOR_AGENT_PATH, ORCHESTRATOR_MODEL, ORCHESTRATOR_PROMPT_TEMPLATE, OrchestratorOutput,
    orchestrator_agent_config, orchestrator_output_schema, orchestrator_prompt,
};
pub use provider::{ProviderId, ProviderProfile, ProviderWireApi};
pub use service::{CreateTaskOptions, MutationCallback, MutationEvent, UpdateTaskOptions};

pub use step_constraints::{apply_config_patch, validate_config_fields, validate_step_config};
pub use step_harness::StepHarness;

pub use workflow_bundle::{
    ManifestError, ManifestValidationError, RouteTargetRefs, StepAddress, StepEdge,
    StepEdgeSession, StepManifest, StepRef, WorkflowBundle, WorkflowBundleManifest,
    WorkflowBundleNameConflict, WorkflowEdge, WorkflowManifest, WorkflowRef, parse_manifest,
    symbolize_route_config, symbolize_wait_children_config,
};
pub use workflow_service::{
    AssignResult, CreateWorkflowOptions, UpdateWorkflowOptions, WorkflowBundleImportInput,
    WorkflowBundleImportResult, WorkflowInfo, WorkflowMutationCallback, WorkflowMutationEvent,
    WorkflowStepInput, WorkflowSummary,
};

// Re-export domain models for convenience
pub use models::{
    AdmissionCategory, AdmissionDiagnosis, AgentConfig, Artifact, ArtifactLinkMetadata,
    BlockerNode, CodeRef, ComparedRevision, CreateArtifactInput, ExecuteConfig, ExecutionStatus,
    GetArtifactByLogicalNameInput, HumanInputConfig, HumanInputDraft, HumanInputDraftViolation,
    Level, LlmInferenceConfig, PermissionMode, Priority, ProjectFreshness, ProjectRevisions,
    RevisionRelation, RouteConfig, RunState, STEP_CONFIG_VERSION, Section, SectionType,
    SessionDirective, SessionLog, SessionMode, Step, StepConfig, StepExecution, StepKind, StepType,
    StepUpdate, StructuredInferenceConfig, TargetObservation, TargetUnknown, Task, TaskFilter,
    TaskRun, TaskRunControls, TaskRunStatus, TaskRunSummary, TaskRunTrace, TaskUpdate, TokenUsage,
    UpdateArtifactInput, WaitChildrenConfig, Workflow, WorkflowTransition,
};
