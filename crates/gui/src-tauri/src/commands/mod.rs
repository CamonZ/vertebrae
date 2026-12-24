//! Tauri command gateway for the GUI backend.
//!
//! Shared command state and errors live here; responsibility-specific command
//! implementations live in the sibling modules re-exported below.

use crate::local_chat::permissions::{LocalPermissionDecision, PermissionBridgeError};
#[cfg(test)]
use crate::local_chat::LocalChatSessionManager;
use crate::local_chat::{
    infer_session_title, CreateLocalChatSessionInput, InferLocalChatSessionTitleInput,
    InferLocalChatSessionTitleOutput, LocalChatHarnessCatalog, LocalChatSessionError,
};
use crate::project_config::{ProjectConfig, SavedProject};
use crate::types::{
    InitializeProjectResult, PermissionDecisionBehavior, ResolvePermissionRequestError,
    ResolvePermissionRequestErrorKind, ResolvePermissionRequestInput, SacrumConfigStatus,
    StopRunRequest, TaskFilterOptions, WorkflowWithTasks,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};
use tauri::State;
use tokio::sync::RwLock;
use vertebrae_core::{
    Section, SessionLog, Step, StepExecution, StopRunTarget, Task, TaskRun, TaskRunHistoryCursor,
    TaskRunHistoryPage, TaskRunTrace, TaskSubtreeExecutionSummary, Workflow,
};
use vertebrae_sacrum_client::GraphqlClient;

/// Application state holding the services
pub struct AppState {
    pub services: RwLock<Option<std::sync::Arc<GraphqlClient>>>,
    /// Raw Sacrum GraphQL client used for queries that bypass the service
    /// trait abstractions (e.g. `pipeline_summary`, which is GUI-specific).
    pub sacrum_client: RwLock<Option<std::sync::Arc<vertebrae_sacrum_client::GraphqlClient>>>,
    /// Project configuration manager
    pub project_config: ProjectConfig,
}

impl AppState {
    async fn read_services(
        &self,
        scope: Option<&crate::events::ProjectScope>,
    ) -> Result<std::sync::Arc<GraphqlClient>, CommandError> {
        if let Some(scope) = scope {
            // Project selection replaces both handles under these locks in this order.
            let services = self.services.read().await;
            let active = self.active_client().await?;
            let client = Self::scoped_client(active.clone(), Some(scope))?;
            if std::sync::Arc::ptr_eq(&active, &client) {
                return services
                    .clone()
                    .ok_or_else(CommandError::no_project_selected);
            }
            return Ok(client);
        }
        self.services
            .read()
            .await
            .clone()
            .ok_or_else(CommandError::no_project_selected)
    }

    async fn read_client(
        &self,
        scope: Option<&crate::events::ProjectScope>,
    ) -> Result<std::sync::Arc<vertebrae_sacrum_client::GraphqlClient>, CommandError> {
        Self::scoped_client(self.active_client().await?, scope)
    }

    async fn active_client(
        &self,
    ) -> Result<std::sync::Arc<vertebrae_sacrum_client::GraphqlClient>, CommandError> {
        self.sacrum_client
            .read()
            .await
            .clone()
            .ok_or_else(CommandError::no_project_selected)
    }

    fn scoped_client(
        client: std::sync::Arc<vertebrae_sacrum_client::GraphqlClient>,
        scope: Option<&crate::events::ProjectScope>,
    ) -> Result<std::sync::Arc<vertebrae_sacrum_client::GraphqlClient>, CommandError> {
        match scope {
            Some(scope) if scope.project_id.trim().is_empty() => {
                Err(CommandError::no_project_selected())
            }
            Some(scope) if client.connection_identity() != scope.connection_id => {
                Err(CommandError {
                    message: "Project belongs to a retired connection".into(),
                })
            }
            Some(scope) if client.project_id() != scope.project_id => Ok(std::sync::Arc::new(
                client.for_project(scope.project_id.clone()),
            )),
            None if client.project_id().trim().is_empty() => {
                Err(CommandError::no_project_selected())
            }
            _ => Ok(client),
        }
    }
}

/// Error response type for commands - simple string wrapper with specta support
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct CommandError {
    pub message: String,
}

impl From<vertebrae_core::ServiceError> for CommandError {
    fn from(err: vertebrae_core::ServiceError) -> Self {
        CommandError {
            message: err.to_string(),
        }
    }
}

impl From<vertebrae_core::InvalidId> for CommandError {
    fn from(err: vertebrae_core::InvalidId) -> Self {
        vertebrae_core::ServiceError::from(err).into()
    }
}

pub(crate) fn parse_id<K>(text: &str) -> Result<vertebrae_core::Id<K>, CommandError> {
    Ok(text.parse()?)
}

pub(crate) fn parse_ids<K>(texts: &[String]) -> Result<Vec<vertebrae_core::Id<K>>, CommandError> {
    texts.iter().map(|text| parse_id(text)).collect()
}

impl CommandError {
    pub fn task_not_found(id: &str) -> Self {
        CommandError {
            message: format!("Task not found: {}", id),
        }
    }

    pub fn workflow_not_found(id: &str) -> Self {
        CommandError {
            message: format!("Workflow not found: {}", id),
        }
    }

    pub fn no_project_selected() -> Self {
        CommandError {
            message: "No project selected. Please select a project first.".to_string(),
        }
    }
}

pub(crate) mod acp_transcript;
mod artifact;
mod backend;
pub(crate) mod catalog_adapter;
mod chat_association;
mod chat_attention;
mod daemon;
mod execution;
mod external_editor;
mod fonts;
mod github;
mod local_chat;
mod worktree;
pub use worktree::*;
mod notification;
mod project;
mod project_name;
mod project_numbering;
mod runs;
mod runtime;
mod settings;
mod steps;
mod task;
mod tool_activity;
mod workflow;

pub use artifact::*;
pub use backend::*;
pub use chat_association::*;
pub use chat_attention::*;
pub use daemon::*;
pub use execution::*;
pub use external_editor::*;
pub use fonts::*;
pub use github::*;
pub use local_chat::*;
pub use notification::*;
pub use project::*;
pub use project_name::*;
pub use project_numbering::*;
pub use runs::*;
pub use runtime::*;
pub use settings::*;
pub use steps::*;
pub use task::*;
pub use tool_activity::*;
pub use workflow::*;

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::mock::mock_services;
    use crate::project_config::ProjectConfig;
    use tauri::Manager;
    use tokio::sync::RwLock;

    fn test_client() -> vertebrae_sacrum_client::GraphqlClient {
        vertebrae_sacrum_client::GraphqlClient::new(vertebrae_sacrum_client::SacrumConfig::new(
            "http://localhost:4000".into(),
            "test-token".into(),
            vertebrae_core::fixture_id("mock-project"),
        ))
    }

    pub(crate) fn test_scope() -> crate::events::ProjectScope {
        crate::events::ProjectScope {
            project_id: vertebrae_core::fixture_id("mock-project"),
            connection_id: test_client().connection_identity().into(),
        }
    }

    /// Helper: build a mock Tauri app with services loaded.
    pub(crate) fn build_app_with_services() -> tauri::App<tauri::test::MockRuntime> {
        let services = mock_services();
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let project_config = ProjectConfig::with_path(tmp.path().to_path_buf());

        tauri::test::mock_builder()
            .manage(AppState {
                services: RwLock::new(Some(std::sync::Arc::new(services))),
                sacrum_client: RwLock::new(Some(std::sync::Arc::new(test_client()))),
                project_config,
            })
            .manage(LocalChatSessionManager::with_harnesses(Vec::new()))
            .manage(tokio::sync::Mutex::new(
                crate::websocket_client::SacrumSocket::disconnected(),
            ))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap()
    }

    /// Helper: build a mock Tauri app with NO project selected (services = None).
    pub(crate) fn build_app_without_services() -> tauri::App<tauri::test::MockRuntime> {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let project_config = ProjectConfig::with_path(tmp.path().to_path_buf());

        tauri::test::mock_builder()
            .manage(AppState {
                services: RwLock::new(None),
                sacrum_client: RwLock::new(None),
                project_config,
            })
            .manage(LocalChatSessionManager::with_harnesses(Vec::new()))
            .manage(tokio::sync::Mutex::new(
                crate::websocket_client::SacrumSocket::disconnected(),
            ))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap()
    }

    pub(crate) fn assert_no_project_error<T: std::fmt::Debug>(result: Result<T, CommandError>) {
        let err = result.expect_err("expected command to fail without a selected project");
        assert!(err.message.contains("No project selected"));
    }

    pub(crate) async fn create_task_with_workflow(
        app: &tauri::App<tauri::test::MockRuntime>,
    ) -> String {
        let app_state = app.state::<AppState>();
        let client = app_state
            .read_services(None)
            .await
            .expect("services initialized");

        let task_id = client
            .create_task(vertebrae_core::CreateTaskOptions::new(
                "TaskRun command task",
            ))
            .await
            .expect("create task");
        let workflow_id = client
            .create_workflow(vertebrae_core::CreateWorkflowOptions::new(
                "TaskRun command workflow",
                vec![],
            ))
            .await
            .expect("create workflow");
        client
            .assign_workflow(task_id, workflow_id)
            .await
            .expect("assign workflow");

        task_id.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ========================================================================
    // CommandError tests
    // ========================================================================

    #[tokio::test]
    async fn project_reads_require_a_project_on_the_current_connection() {
        use tauri::Manager;
        let app = test_support::build_app_without_services();
        let state = app.state::<AppState>();
        let client = vertebrae_sacrum_client::GraphqlClient::new(
            vertebrae_sacrum_client::SacrumConfig::new(
                "http://localhost".into(),
                "token".into(),
                String::new(),
            ),
        );
        let mut scope = crate::events::ProjectScope {
            connection_id: client.connection_identity().to_owned(),
            project_id: "  ".into(),
        };
        *state.sacrum_client.write().await = Some(std::sync::Arc::new(client));
        assert!(state.read_client(None).await.is_err());
        assert!(state.read_client(Some(&scope)).await.is_err());
        scope.project_id = "background".into();
        assert_eq!(
            state.read_client(Some(&scope)).await.unwrap().project_id(),
            "background"
        );
        scope.connection_id = "retired".into();
        assert!(state
            .read_client(Some(&scope))
            .await
            .err()
            .unwrap()
            .message
            .contains("retired"));
    }
    #[test]
    fn command_error_from_service_error() {
        let err = vertebrae_core::ServiceError::task_not_found("abc");
        let cmd_err: CommandError = err.into();
        assert!(cmd_err.message.contains("abc"));
    }

    #[test]
    fn command_error_helpers() {
        let err = CommandError::task_not_found("t1");
        assert!(err.message.contains("t1"));

        let err = CommandError::workflow_not_found("w1");
        assert!(err.message.contains("w1"));

        let err = CommandError::no_project_selected();
        assert!(err.message.contains("No project selected"));
    }
}
