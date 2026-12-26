//! Error types for the vertebrae-core service layer
//!
//! Provides error handling for business logic operations, wrapping
//! database errors and adding service-specific error variants.

use thiserror::Error;

/// Service layer result type
pub type ServiceResult<T> = Result<T, ServiceError>;

/// Service layer errors
///
/// Encompasses both business logic errors and underlying database errors.
#[derive(Debug, Error)]
pub enum ServiceError {
    /// A task with the given ID was not found
    #[error("Task not found: {task_id}")]
    TaskNotFound { task_id: String },

    /// A workflow with the given ID was not found
    #[error("Workflow not found: {workflow_id}")]
    WorkflowNotFound { workflow_id: String },

    /// An artifact with the given ID was not found in the active project.
    #[error("Artifact not found: {artifact_id}")]
    ArtifactNotFound { artifact_id: String },

    /// Invalid task state transition
    #[error("Invalid status transition from '{from}' to '{to}'")]
    InvalidTransition {
        from: String,
        to: String,
        /// Valid transitions from the current status
        valid_transitions: Vec<String>,
    },

    /// Task is blocked by incomplete dependencies
    #[error("Task '{task_id}' is blocked by incomplete dependencies")]
    TaskBlocked { task_id: String },

    /// Validation failed
    #[error("Validation failed: {message}")]
    ValidationFailed { message: String },

    /// A parent task was not found
    #[error("Parent task not found: {parent_id}")]
    ParentNotFound { parent_id: String },

    /// A dependency task was not found
    #[error("Dependency task not found: {dependency_id}")]
    DependencyNotFound { dependency_id: String },

    /// Creating a dependency would cause a cycle
    #[error("Dependency would create a cycle")]
    CyclicDependency,

    /// Invalid input error
    #[error("Invalid input: {0}")]
    InvalidInput(String),

    /// API error from the Sacrum backend
    #[error("API error (HTTP {status}): {message}")]
    ApiError { status: u16, message: String },

    /// Network connectivity error
    #[error("Network error: {0}")]
    NetworkError(String),

    /// Configuration error
    #[error("Configuration error: {0}")]
    ConfigError(String),

    /// Sacrum rejected an artifact attached to resolve a `human_input` gate;
    /// nothing was stored.
    #[error("Human input rejected: {0}")]
    HumanInputRejected(HumanInputRejection),

    /// A task key was malformed (e.g. does not match `PREFIX-NUMBER`).
    #[error("{message}")]
    InvalidTaskKey { key: String, message: String },

    /// A project key prefix has an invalid format.
    #[error("Invalid key prefix: {message}")]
    InvalidKeyPrefix { message: String },

    /// A project key prefix cannot be changed after task identifiers have been issued.
    #[error("Key prefix is immutable: {message}")]
    KeyPrefixImmutable { message: String },
}

/// Why Sacrum rejected an artifact attached to a waiting `human_input`
/// execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HumanInputRejection {
    /// The artifact body is not JSON (`invalid_human_input_json`).
    InvalidJson { message: String },
    /// The body violates the gate's `output_schema` (`invalid_human_input`);
    /// each violation starts with its JSON path, such as `#/approved`.
    SchemaViolations { violations: Vec<String> },
    /// The execution is no longer parked on the gate
    /// (`human_input_execution_not_waiting`).
    NotWaiting { message: String },
    /// The execution is not a `human_input` gate (`not_human_input`).
    NotHumanInput { message: String },
    /// The gate's `output_schema` does not support drafts
    /// (`human_input_not_draftable`).
    NotDraftable { message: String },
    /// The gate names no artifact to resolve it with
    /// (`human_input_artifact_not_configured`).
    ArtifactNotConfigured { message: String },
    /// Draft keys that are not `output_schema` properties
    /// (`unknown_draft_field`); nothing was stored.
    UnknownDraftFields { fields: Vec<String> },
    /// The draft was submitted with required properties unset
    /// (`draft_incomplete`).
    DraftIncomplete { missing: Vec<String> },
}

impl HumanInputRejection {
    fn hint(&self) -> &'static str {
        match self {
            Self::InvalidJson { .. } => {
                "hint: The gate's artifact body must be a JSON document. Fix the body and attach it again."
            }
            Self::SchemaViolations { .. } => {
                "hint: Fix each listed path and send the response again; 'vtb step show <STEP>' prints the gate's output_schema."
            }
            Self::NotWaiting { .. } => {
                "hint: The execution already completed, was cancelled, or its run moved on. Run 'vtb show <TASK>' and attach to the run's current waiting execution (latestStep=...) instead."
            }
            Self::NotHumanInput { .. } => {
                "hint: Name the waiting human_input execution of the run (latestStep=... in 'vtb show <TASK>')."
            }
            Self::NotDraftable { .. } => {
                "hint: This gate does not accept drafts; resolve it by attaching its whole artifact with 'vtb artifact add'."
            }
            Self::ArtifactNotConfigured { .. } => {
                "hint: The gate's step config names no artifact; set one with 'vtb step update <STEP> --config'."
            }
            Self::UnknownDraftFields { .. } => {
                "hint: Set only the gate's fields; 'vtb gate show <EXECUTION_ID>' lists them."
            }
            Self::DraftIncomplete { .. } => {
                "hint: Set the listed fields with 'vtb gate set', then submit again."
            }
        }
    }
}

impl std::fmt::Display for HumanInputRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidJson { message } => {
                write!(f, "artifact body is not valid JSON: {message}")
            }
            Self::SchemaViolations { violations } => {
                write!(f, "the response does not satisfy the gate's output_schema:")?;
                for violation in violations {
                    write!(f, "\n  - {violation}")?;
                }
                Ok(())
            }
            Self::NotWaiting { message }
            | Self::NotHumanInput { message }
            | Self::NotDraftable { message }
            | Self::ArtifactNotConfigured { message } => write!(f, "{message}"),
            Self::UnknownDraftFields { fields } => write!(
                f,
                "not a property of the gate's output_schema: {}",
                fields.join(", ")
            ),
            Self::DraftIncomplete { missing } => write!(
                f,
                "draft is missing required fields: {}",
                missing.join(", ")
            ),
        }
    }
}

impl ServiceError {
    /// Create a TaskNotFound error
    pub fn task_not_found(task_id: impl std::fmt::Display) -> Self {
        Self::TaskNotFound {
            task_id: task_id.to_string(),
        }
    }

    /// Create a WorkflowNotFound error
    pub fn workflow_not_found(workflow_id: impl std::fmt::Display) -> Self {
        Self::WorkflowNotFound {
            workflow_id: workflow_id.to_string(),
        }
    }

    /// Create an ArtifactNotFound error.
    pub fn artifact_not_found(artifact_id: impl std::fmt::Display) -> Self {
        Self::ArtifactNotFound {
            artifact_id: artifact_id.to_string(),
        }
    }

    /// Create an InvalidTransition error
    pub fn invalid_transition(from: &str, to: &str, valid_transitions: Vec<String>) -> Self {
        Self::InvalidTransition {
            from: from.to_string(),
            to: to.to_string(),
            valid_transitions,
        }
    }

    /// Create a TaskBlocked error
    pub fn task_blocked(task_id: impl std::fmt::Display) -> Self {
        Self::TaskBlocked {
            task_id: task_id.to_string(),
        }
    }

    /// Create a ValidationFailed error
    pub fn validation_failed(message: impl Into<String>) -> Self {
        Self::ValidationFailed {
            message: message.into(),
        }
    }

    /// Create a ParentNotFound error
    pub fn parent_not_found(parent_id: impl std::fmt::Display) -> Self {
        Self::ParentNotFound {
            parent_id: parent_id.to_string(),
        }
    }

    /// Create a DependencyNotFound error
    pub fn dependency_not_found(dependency_id: impl std::fmt::Display) -> Self {
        Self::DependencyNotFound {
            dependency_id: dependency_id.to_string(),
        }
    }

    /// Create an InvalidInput error
    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::InvalidInput(message.into())
    }

    /// Create an ApiError
    pub fn api_error(status: u16, message: impl Into<String>) -> Self {
        Self::ApiError {
            status,
            message: message.into(),
        }
    }

    /// Create a NetworkError
    pub fn network_error(message: impl Into<String>) -> Self {
        Self::NetworkError(message.into())
    }

    /// Create a ConfigError
    pub fn config_error(message: impl Into<String>) -> Self {
        Self::ConfigError(message.into())
    }

    /// Create an InvalidTaskKey error
    pub fn invalid_task_key(key: impl Into<String>, message: impl Into<String>) -> Self {
        Self::InvalidTaskKey {
            key: key.into(),
            message: message.into(),
        }
    }

    /// Create an InvalidKeyPrefix error
    pub fn invalid_key_prefix(message: impl Into<String>) -> Self {
        Self::InvalidKeyPrefix {
            message: message.into(),
        }
    }

    /// Create a KeyPrefixImmutable error
    pub fn key_prefix_immutable(message: impl Into<String>) -> Self {
        Self::KeyPrefixImmutable {
            message: message.into(),
        }
    }

    /// Create an InvalidTransition error with valid transitions
    pub fn invalid_transition_with_valid(
        from: &str,
        to: &str,
        valid_transitions: Vec<String>,
    ) -> Self {
        Self::InvalidTransition {
            from: from.to_string(),
            to: to.to_string(),
            valid_transitions,
        }
    }

    /// Get a user-friendly hint message for this error
    ///
    /// Returns an optional string with actionable advice for the user.
    pub fn hint(&self) -> Option<String> {
        match self {
            ServiceError::TaskNotFound { task_id } => Some(format!(
                "hint: Task '{task_id}' does not exist. Use 'vtb list' to see available tasks."
            )),
            ServiceError::WorkflowNotFound { workflow_id } => Some(format!(
                "hint: Workflow '{workflow_id}' does not exist. Use 'vtb workflow list' to see available workflows."
            )),
            ServiceError::ArtifactNotFound { artifact_id } => Some(format!(
                "hint: Artifact '{artifact_id}' does not exist in the active project."
            )),
            ServiceError::InvalidTransition {
                from,
                valid_transitions,
                ..
            } if valid_transitions.is_empty() => Some(format!(
                "hint: No transitions available from '{from}'. Check 'vtb list' for current status."
            )),
            ServiceError::InvalidTransition {
                valid_transitions, ..
            } => Some(format!(
                "hint: Valid transitions from current status: {}",
                valid_transitions.join(", ")
            )),
            ServiceError::TaskBlocked { task_id } => Some(format!(
                "hint: Use 'vtb blockers {task_id}' to see what's blocking this task."
            )),
            ServiceError::CyclicDependency => {
                Some("hint: This would create a circular dependency chain.".to_string())
            }
            ServiceError::ApiError { status, .. } => Some(match *status {
                401 => "hint: Check [sacrum].token in ~/.config/vertebrae/config.toml".to_string(),
                404 => "hint: Resource not found on the server.".to_string(),
                422 => "hint: Invalid request data sent to the server.".to_string(),
                500..=599 => "hint: Server error. Try again later.".to_string(),
                _ => format!("hint: HTTP {status} error from the API."),
            }),
            ServiceError::NetworkError(_) => {
                Some("hint: Check your network connection and try again.".to_string())
            }
            ServiceError::ConfigError(_) => {
                Some("hint: Check your configuration settings.".to_string())
            }
            ServiceError::HumanInputRejected(rejection) => Some(rejection.hint().to_string()),
            ServiceError::InvalidTaskKey { .. } => Some(
                "hint: Task keys look like VTB-1 (1-10 letters or digits, starting with a letter, followed by a positive number)."
                    .to_string(),
            ),
            ServiceError::InvalidKeyPrefix { .. } => Some(
                "hint: Key prefixes must be 1-10 uppercase letters or digits starting with a letter (e.g. VTB)."
                    .to_string(),
            ),
            ServiceError::KeyPrefixImmutable { .. } => Some(
                "hint: Once a project has numbered tasks, its key prefix cannot be changed or cleared."
                    .to_string(),
            ),
            ServiceError::ValidationFailed { .. }
            | ServiceError::ParentNotFound { .. }
            | ServiceError::DependencyNotFound { .. }
            | ServiceError::InvalidInput(_) => None,
        }
    }
}

impl From<crate::InvalidId> for ServiceError {
    fn from(error: crate::InvalidId) -> Self {
        Self::InvalidInput(error.to_string())
    }
}

impl From<crate::InvalidTaskKey> for ServiceError {
    fn from(error: crate::InvalidTaskKey) -> Self {
        let message = error.to_string();
        Self::InvalidTaskKey {
            key: error.0,
            message,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_human_input_rejections_have_distinct_messages_and_hints() {
        let invalid_json = ServiceError::HumanInputRejected(HumanInputRejection::InvalidJson {
            message: "unexpected byte at position 0".to_string(),
        });
        assert_eq!(
            invalid_json.to_string(),
            "Human input rejected: artifact body is not valid JSON: unexpected byte at position 0"
        );
        assert!(
            invalid_json
                .hint()
                .unwrap()
                .contains("must be a JSON document")
        );

        let violations = ServiceError::HumanInputRejected(HumanInputRejection::SchemaViolations {
            violations: vec![
                "#/approved: Type mismatch. Expected Boolean but got String.".to_string(),
                "#: Required property reason was not present.".to_string(),
            ],
        });
        assert_eq!(
            violations.to_string(),
            "Human input rejected: the response does not satisfy the gate's output_schema:\n  \
             - #/approved: Type mismatch. Expected Boolean but got String.\n  \
             - #: Required property reason was not present."
        );
        assert!(violations.hint().unwrap().contains("Fix each listed path"));

        let not_waiting = ServiceError::HumanInputRejected(HumanInputRejection::NotWaiting {
            message: "step execution is not waiting for human input".to_string(),
        });
        assert_eq!(
            not_waiting.to_string(),
            "Human input rejected: step execution is not waiting for human input"
        );
        assert!(
            not_waiting
                .hint()
                .unwrap()
                .contains("current waiting execution")
        );
    }

    #[test]
    fn test_draft_rejections_list_their_fields_and_hint_the_gate_commands() {
        let unknown = ServiceError::HumanInputRejected(HumanInputRejection::UnknownDraftFields {
            fields: vec!["nope".to_string(), "size".to_string()],
        });
        assert_eq!(
            unknown.to_string(),
            "Human input rejected: not a property of the gate's output_schema: nope, size"
        );
        assert!(unknown.hint().unwrap().contains("vtb gate show"));

        let incomplete = ServiceError::HumanInputRejected(HumanInputRejection::DraftIncomplete {
            missing: vec!["reason".to_string()],
        });
        assert_eq!(
            incomplete.to_string(),
            "Human input rejected: draft is missing required fields: reason"
        );
        assert!(incomplete.hint().unwrap().contains("vtb gate set"));

        let not_draftable = ServiceError::HumanInputRejected(HumanInputRejection::NotDraftable {
            message: "the gate's output_schema does not support drafts".to_string(),
        });
        assert!(not_draftable.hint().unwrap().contains("vtb artifact add"));
    }

    #[test]
    fn test_task_not_found_error() {
        let err = ServiceError::task_not_found("abc123");
        assert!(matches!(err, ServiceError::TaskNotFound { .. }));
        assert!(err.to_string().contains("abc123"));
    }

    #[test]
    fn test_workflow_not_found_error() {
        let err = ServiceError::workflow_not_found("default");
        assert!(matches!(err, ServiceError::WorkflowNotFound { .. }));
        assert!(err.to_string().contains("default"));
    }

    #[test]
    fn test_artifact_not_found_error() {
        let err = ServiceError::artifact_not_found("artifact123");
        assert!(matches!(err, ServiceError::ArtifactNotFound { .. }));
        assert!(err.to_string().contains("artifact123"));
        assert!(err.hint().is_some_and(|hint| hint.contains("artifact123")));
    }

    #[test]
    fn test_invalid_transition_error() {
        let err = ServiceError::invalid_transition("backlog", "done", vec![]);
        assert!(matches!(err, ServiceError::InvalidTransition { .. }));
        let msg = err.to_string();
        assert!(msg.contains("backlog"));
        assert!(msg.contains("done"));
    }

    #[test]
    fn test_validation_failed_error() {
        let err = ServiceError::validation_failed("Title cannot be empty");
        assert!(matches!(err, ServiceError::ValidationFailed { .. }));
        assert!(err.to_string().contains("Title cannot be empty"));
    }

    #[test]
    fn test_parent_not_found_error() {
        let err = ServiceError::parent_not_found("parent123");
        assert!(matches!(err, ServiceError::ParentNotFound { .. }));
        assert!(err.to_string().contains("parent123"));
    }

    #[test]
    fn test_dependency_not_found_error() {
        let err = ServiceError::dependency_not_found("dep456");
        assert!(matches!(err, ServiceError::DependencyNotFound { .. }));
        assert!(err.to_string().contains("dep456"));
    }

    #[test]
    fn test_cyclic_dependency_error() {
        let err = ServiceError::CyclicDependency;
        assert!(err.to_string().contains("cycle"));
    }

    #[test]
    fn test_task_blocked_error() {
        let err = ServiceError::TaskBlocked {
            task_id: "blocked123".to_string(),
        };
        assert!(err.to_string().contains("blocked123"));
        assert!(err.to_string().contains("blocked"));
    }

    #[test]
    fn test_invalid_input_error() {
        let err = ServiceError::invalid_input("Bad data");
        assert!(matches!(err, ServiceError::InvalidInput(_)));
        assert!(err.to_string().contains("Bad data"));
    }

    #[test]
    fn test_hint_task_not_found() {
        let err = ServiceError::task_not_found("abc123");
        let hint = err.hint();
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("vtb list"));
    }

    #[test]
    fn test_hint_workflow_not_found() {
        let err = ServiceError::workflow_not_found("default");
        let hint = err.hint();
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("vtb workflow list"));
    }

    #[test]
    fn test_hint_invalid_transition() {
        // Test with valid transitions provided
        let err = ServiceError::invalid_transition_with_valid(
            "backlog",
            "done",
            vec!["in_progress".to_string(), "rejected".to_string()],
        );
        let hint = err.hint();
        assert!(hint.is_some());
        assert!(
            hint.unwrap()
                .contains("Valid transitions from current status: in_progress, rejected")
        );
    }

    #[test]
    fn test_hint_invalid_transition_terminal_state() {
        // Test with empty valid transitions (terminal state)
        let err = ServiceError::invalid_transition("done", "backlog", vec![]);
        let hint = err.hint();
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("vtb list"));
    }

    #[test]
    fn test_hint_task_blocked() {
        let err = ServiceError::TaskBlocked {
            task_id: "blocked123".to_string(),
        };
        let hint = err.hint();
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("vtb blockers"));
    }

    #[test]
    fn test_hint_cyclic_dependency() {
        let err = ServiceError::CyclicDependency;
        let hint = err.hint();
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("circular"));
    }

    #[test]
    fn test_hint_validation_failed_returns_none() {
        let err = ServiceError::validation_failed("Some validation error");
        assert!(err.hint().is_none());
    }

    #[test]
    fn test_hint_parent_not_found() {
        let err = ServiceError::parent_not_found("parent123");
        // ParentNotFound doesn't have a specific hint
        assert!(err.hint().is_none());
    }

    #[test]
    fn test_api_error_401_unauthorized() {
        let err = ServiceError::api_error(401, "Unauthorized");
        assert!(matches!(err, ServiceError::ApiError { status: 401, .. }));
        assert!(err.to_string().contains("401"));
        assert!(err.to_string().contains("Unauthorized"));
        let hint = err.hint();
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("config.toml"));
    }

    #[test]
    fn test_api_error_404_not_found() {
        let err = ServiceError::api_error(404, "Not found");
        assert!(matches!(err, ServiceError::ApiError { status: 404, .. }));
        let hint = err.hint();
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("Resource not found"));
    }

    #[test]
    fn test_api_error_422_unprocessable() {
        let err = ServiceError::api_error(422, "Invalid input");
        assert!(matches!(err, ServiceError::ApiError { status: 422, .. }));
        let hint = err.hint();
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("Invalid request data"));
    }

    #[test]
    fn test_api_error_500_server_error() {
        let err = ServiceError::api_error(500, "Internal server error");
        assert!(matches!(err, ServiceError::ApiError { status: 500, .. }));
        let hint = err.hint();
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("Server error"));
    }

    #[test]
    fn test_api_error_generic_status() {
        let err = ServiceError::api_error(429, "Too many requests");
        assert!(matches!(err, ServiceError::ApiError { status: 429, .. }));
        let hint = err.hint();
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("429"));
    }

    #[test]
    fn test_network_error() {
        let err = ServiceError::network_error("Connection timeout");
        assert!(matches!(err, ServiceError::NetworkError(_)));
        assert!(err.to_string().contains("Connection timeout"));
        let hint = err.hint();
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("network connection"));
    }

    #[test]
    fn test_config_error() {
        let err = ServiceError::config_error("Missing environment variable");
        assert!(matches!(err, ServiceError::ConfigError(_)));
        assert!(err.to_string().contains("Missing environment variable"));
        let hint = err.hint();
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("configuration"));
    }

    #[test]
    fn test_api_error_display_format() {
        let err = ServiceError::api_error(400, "Bad Request");
        let display = err.to_string();
        assert!(display.contains("API error"));
        assert!(display.contains("400"));
        assert!(display.contains("Bad Request"));
    }

    #[test]
    fn test_network_error_display_format() {
        let err = ServiceError::network_error("DNS resolution failed");
        assert!(err.to_string().contains("DNS resolution failed"));
    }

    #[test]
    fn test_config_error_display_format() {
        let err = ServiceError::config_error("Invalid configuration file");
        assert!(err.to_string().contains("Invalid configuration file"));
    }

    #[test]
    fn test_key_and_prefix_service_errors_have_distinct_display_and_hints() {
        let invalid_key: ServiceError = crate::InvalidTaskKey("bad".to_string()).into();
        assert!(matches!(
            invalid_key,
            ServiceError::InvalidTaskKey { ref key, .. } if key == "bad"
        ));
        assert!(invalid_key.to_string().contains("bad"));
        assert!(invalid_key.hint().unwrap().contains("VTB-1"));

        let invalid_prefix = ServiceError::invalid_key_prefix(
            "must be 1-10 uppercase letters or digits, starting with a letter",
        );
        assert!(matches!(
            invalid_prefix,
            ServiceError::InvalidKeyPrefix { .. }
        ));
        assert!(invalid_prefix.to_string().contains("Invalid key prefix"));
        assert!(invalid_prefix.hint().unwrap().contains("1-10 uppercase"));

        let immutable = ServiceError::key_prefix_immutable(
            "cannot be changed after task identifiers have been issued",
        );
        assert!(matches!(immutable, ServiceError::KeyPrefixImmutable { .. }));
        assert!(immutable.to_string().contains("immutable"));
        assert!(immutable.hint().unwrap().contains("cannot be changed"));
    }
}
