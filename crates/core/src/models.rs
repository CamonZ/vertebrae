//! Domain models for Vertebrae
//!
//! These are the canonical domain models for the Vertebrae task management system.
//! All IDs are plain strings rather than database-specific record types.
//!
//! Each domain lives in its own submodule; everything is re-exported here so
//! `crate::models::*` paths stay stable.

mod agent;
mod artifact;
mod execution;
mod run;
mod step;
mod step_config;
mod task;
mod thing;
pub(crate) mod wire;
mod workflow;

pub use agent::{AgentConfig, PermissionMode, TokenUsage};
pub use artifact::{
    Artifact, ArtifactLinkMetadata, CreateArtifactInput, GetArtifactByLogicalNameInput,
    UpdateArtifactInput,
};
pub use execution::{ExecutionStatus, SessionLog, StepExecution};
pub use run::{TaskRun, TaskRunControls, TaskRunStatus, TaskRunSummary, TaskRunTrace};
pub use step::{SessionDirective, SessionMode, Step, StepType, StepUpdate};
pub use step_config::{
    ExecuteConfig, HUMAN_INPUT_CONFIG_VERSION, HumanInputConfig, HumanInputDraft,
    HumanInputDraftViolation, LlmInferenceConfig, RouteConfig, STEP_CONFIG_VERSION, StepConfig,
    StructuredInferenceConfig, WaitChildrenConfig,
};
pub use task::{
    BlockerNode, CodeRef, DEFAULT_WORKFLOW_ID, Level, Priority, Section, SectionType, Task,
    TaskFilter, TaskUpdate,
};
pub use thing::Thing;
pub use workflow::{Workflow, WorkflowTransition};
