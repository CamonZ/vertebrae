//! Vertebrae Core - Shared service layer for task management
//!
//! This crate provides the business logic layer for Vertebrae, abstracting task
//! management operations for both CLI and GUI.
//!
//! # Architecture
//!
//! ```text
//! CLI Commands ──┐
//!                ├──► vertebrae-core (service traits)
//! GUI Commands ──┘
//! ```
//!
//! # Main Components
//!
//! - [`TaskService`] - Trait defining all task management operations
//! - [`ServiceError`] - Error types for service operations
//!
//! # Example
//!
//! ```rust,ignore
//! use vertebrae_core::{TaskService, CreateTaskOptions, VertebraeServices};
//!
//! async fn example(services: &VertebraeServices) -> Result<(), Box<dyn std::error::Error>> {
//!     let id = services.tasks().create_task(
//!         CreateTaskOptions::new("My Task")
//!             .with_description("A task description")
//!     ).await?;
//!
//!     println!("Created task: {}", id);
//!     Ok(())
//! }
//! ```

pub mod artifact_service;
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
pub mod services;
pub mod step_constraints;
pub mod step_harness;
pub mod step_service;
pub mod workflow_bundle;
pub mod workflow_service;

// Re-export main types for convenience
pub use artifact_service::ArtifactService;
pub use error::{HumanInputRejection, ServiceError, ServiceResult};
pub use execution_service::{
    ExecutionMutationCallback, ExecutionMutationEvent, ExecutionService, StopRunTarget,
    TASK_RUN_HISTORY_PAGE_MAX, TaskRunHistoryCursor, TaskRunHistoryEntry, TaskRunHistoryPage,
    TaskRunHistoryQuery, TaskRunHistoryTask, UpdateExecutionStatusParams,
};
pub use execution_settings::{OutputVerbosity, SpeedTier};
#[cfg(any(test, feature = "test-support"))]
pub use id::fixture_id;
pub use id::{
    ArtifactId, Id, InvalidId, InvalidTaskKey, InvalidTaskRef, NotificationId, ProjectId,
    SessionLogId, StepExecutionId, StepId, TaskId, TaskKey, TaskRef, TaskRunId, UserId, WorkflowId,
    WorkflowTransitionId, is_short_id,
};
pub use model_catalog::{
    BuiltinProvider, DEFAULT_TYPESAFE_MODEL, ProviderAgentOptionMismatch, ProviderModelMismatch,
    ProviderPersonalityMismatch, ProviderReasoningEffortMismatch, ProviderVerbosityMismatch,
    SUPPORTED_OPENAI_REASONING_EFFORTS, classify_model, normalize_harness_personality,
    normalize_harness_reasoning_effort, normalize_harness_verbosity, normalize_personality,
    validate_harness_agent_config, validate_harness_reasoning_effort, validate_provider_model,
    validate_provider_model_with_codex_provider,
};
pub use notification_service::{
    NOTIFICATION_BATCH_MAX, NOTIFICATION_MESSAGE_MAX_BYTES, Notification, NotificationCursor,
    NotificationPage, NotificationPageQuery, NotificationService, NotificationSeverity,
    validate_notification_message,
};
pub use orchestrator::{
    ORCHESTRATOR_AGENT_PATH, ORCHESTRATOR_MODEL, ORCHESTRATOR_PROMPT_TEMPLATE, OrchestratorOutput,
    orchestrator_agent_config, orchestrator_output_schema, orchestrator_prompt,
};
pub use provider::{ProviderId, ProviderProfile, ProviderWireApi};
pub use service::{
    CreateTaskOptions, MutationCallback, MutationEvent, TaskService, UpdateTaskOptions,
};
pub use services::VertebraeServices;
pub use step_constraints::{apply_config_patch, validate_config_fields, validate_step_config};
pub use step_harness::StepHarness;
pub use step_service::StepService;
pub use workflow_bundle::{
    ManifestError, ManifestValidationError, RouteTargetRefs, StepAddress, StepEdge,
    StepEdgeSession, StepManifest, StepRef, WorkflowBundle, WorkflowBundleManifest,
    WorkflowBundleNameConflict, WorkflowEdge, WorkflowManifest, WorkflowRef, parse_manifest,
    symbolize_route_config, symbolize_wait_children_config,
};
pub use workflow_service::{
    AssignResult, CreateWorkflowOptions, UpdateWorkflowOptions, WorkflowBundleImportInput,
    WorkflowBundleImportResult, WorkflowInfo, WorkflowMutationCallback, WorkflowMutationEvent,
    WorkflowService, WorkflowStepInput, WorkflowSummary,
};

// Re-export domain models for convenience
pub use models::{
    AgentConfig, Artifact, ArtifactLinkMetadata, BlockerNode, CodeRef, CreateArtifactInput,
    ExecuteConfig, ExecutionStatus, GetArtifactByLogicalNameInput, HumanInputConfig,
    HumanInputDraft, HumanInputDraftViolation, Level, LlmInferenceConfig, PermissionMode, Priority,
    RouteConfig, RunState, STEP_CONFIG_VERSION, Section, SectionType, SessionDirective, SessionLog,
    SessionMode, Step, StepConfig, StepExecution, StepKind, StepType, StepUpdate,
    StructuredInferenceConfig, Task, TaskFilter, TaskRun, TaskRunControls, TaskRunStatus,
    TaskRunSummary, TaskRunTrace, TaskUpdate, TokenUsage, UpdateArtifactInput, WaitChildrenConfig,
    Workflow, WorkflowTransition,
};
