#[cfg(feature = "test-support")]
pub mod test_support;

macro_rules! in_memory {
    ($client:expr, $operation:ident($($arg:expr),*)) => {
        #[cfg(feature = "test-support")]
        if let Some(memory) = &$client.memory {
            return memory.$operation($($arg),*).await;
        }
    };
}

pub mod artifact_service;
pub mod capabilities;
pub mod capability_checks;
pub mod client;
pub mod config;
pub mod daemon_service;
pub mod dependency_inputs;
pub mod error;
pub mod execution_service;
mod hydration;
pub mod notification_service;
pub mod placement_policy;
pub mod project;
pub mod project_locations;
pub mod queries;
pub mod resources;
pub mod run_history;
pub mod step_service;
pub mod task_placement;
pub mod task_service;
pub mod workflow_service;

pub use capabilities::CapabilityReport;
pub use capability_checks::{CapabilityCheck, CapabilityChecks, CheckedKind};
pub use client::{DaemonCredentialRecovery, GraphqlClient, SharedBearerToken, with_fragments};
pub use config::{
    GlobalSacrumSection, ObservabilityConfig, ObservabilityLevel, ObservabilityProtocol,
    ObservabilitySignal, ObservabilitySubsystem, ProjectSection, Projects, SacrumConfig,
    TypeSafeSection, VertebraeConfigFile, config_path, load_config_file, save_config_file,
};
pub use daemon_service::{
    AccountDaemons, DaemonBootstrap, DaemonBootstrapResponse, DaemonCredentialMetadata,
    DaemonCredentialMetadataResponse, DaemonEnrollmentMetadata, DaemonEnrollmentMetadataResponse,
    DaemonLocation, DaemonRename, DaemonResponse, DaemonServiceError, DaemonStatus, DaemonSummary,
};
pub use dependency_inputs::RequiredRevisions;
pub use error::{SacrumClientError, SacrumClientResult};
pub use placement_policy::{
    CapabilityEvidence, CapabilityKind, DaemonEvidence, DeclaredRepository, Enforcement,
    EvidenceStatus, ObservedCapability, PlacementAlternative, PlacementPolicy,
    PlacementRequirement, ProjectPlacement, ProjectRepository, RepositoryChange,
    RepositoryObservation, ResourceQuantity, TaskPlacementPolicy,
};
pub use project::{
    CreateProjectRequest, ProjectListResponse, ProjectOrigin, ProjectResponse, UpdateProjectRequest,
};

pub use project_locations::{
    Availability, CheckoutDiscovery, CheckoutFacts, CheckoutPolicy, CheckoutReadiness,
    EnrolledLocation, LocatedProject, LocationAvailability, ProjectAtLocation, ProjectAvailability,
    ProjectCheckout, ProjectLocations, ReportedRevision, Standing,
};
pub use resources::{PlacementRequest, ResourceAmounts, ResourceLimits};
pub use task_placement::{
    ActiveRun, BlockingStep, BlockingTask, ExcludedLocation, LaunchProblem, LocationCandidate,
    MachinePreview, Obstacle, PlacementChange, PlacementDecision, PlacementExplanation,
    PlacementOutcome, PlacementReason, PlacementRefusal, PlacementResult, PreviewWarning,
    RequestedPlacement, RequirementsDraft, RequirementsPreview, RequirementsSaved,
    ResolvedPlacement, RunWait, StartBlocker, TaskPlacement,
};
pub use task_service::{AssignedTask, TaskCheckout, TaskWorkspace};
pub use workflow_service::{
    PipelineStepCountsResponse, PipelineStepResponse, PipelineStepTransitionResponse,
    PipelineTaskCountsResponse, PipelineWorkflowResponse, PipelineWorkflowTransitionResponse,
    WorkflowBundleImportResponse, WorkflowExport, WorkflowExportSnapshot, WorkflowExportStep,
    WorkflowExportStepTransition, WorkflowExportTransition,
};
