//! Domain models for Vertebrae
//!
//! These are the canonical domain models for the Vertebrae task management system.
//!
//! Each domain lives in its own submodule; everything is re-exported here so
//! `crate::models::*` paths stay stable.

mod admission;
mod agent;
mod artifact;
mod execution;
mod freshness;
mod run;
mod step;
mod step_config;
mod task;
pub(crate) mod wire;
mod workflow;

pub use admission::{AdmissionCategory, AdmissionDiagnosis};
pub use agent::{AgentConfig, PermissionMode, TokenUsage};
pub use artifact::{
    Artifact, ArtifactLinkMetadata, CreateArtifactInput, GetArtifactByLogicalNameInput,
    UpdateArtifactInput,
};
pub use execution::{ExecutionStatus, ExecutionUsage, SessionLog, StepExecution};
pub use freshness::{
    ComparedRevision, ProjectFreshness, ProjectRevisions, RevisionRelation, TargetObservation,
    TargetUnknown,
};
pub use run::{RunState, TaskRun, TaskRunControls, TaskRunStatus, TaskRunSummary, TaskRunTrace};
pub use step::{SessionDirective, SessionMode, Step, StepKind, StepType, StepUpdate};
pub use step_config::{
    ExecuteConfig, HUMAN_INPUT_CONFIG_VERSION, HumanInputConfig, HumanInputDraft,
    HumanInputDraftViolation, LlmInferenceConfig, RouteConfig, STEP_CONFIG_VERSION, StepConfig,
    StructuredInferenceConfig, WaitChildrenConfig,
};
pub use task::{
    BlockerNode, CodeRef, Level, Priority, Section, SectionType, Task, TaskFilter, TaskUpdate,
};
pub use workflow::{Workflow, WorkflowTransition};
