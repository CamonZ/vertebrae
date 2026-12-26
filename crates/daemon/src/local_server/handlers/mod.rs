//! Request dispatch and shared state for `local-server` handlers.

mod catalog_workspace;
mod chat;
mod projects;
mod sacrum;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::{RwLock, broadcast, watch};
use vertebrae_chat_runtime::PathAuthorizer;
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig, load_config_file};
use vertebrae_sacrum_realtime::RealtimeUpdate;

use crate::host::{LocalHost, WorkflowHostState};
use crate::local_server::auth::LocalServerConfig;
use crate::local_server::auth_state::{
    AuthMachineEvent, AuthStepOutcome, LocalServerAuthMachine, TraceObservation,
};
use crate::local_server::protocol::{
    ApiError, HealthResponse, LOCAL_SERVER_PROTOCOL_VERSION, LocalServerRequest,
    LocalServerResponse, LocalServerResult, RealtimeStatusPayload, SessionInfo,
};

const REALTIME_BROADCAST_CAPACITY: usize = 128;

/// Shared runtime state backing HTTP and WebSocket `local-server` handlers.
pub struct LocalServerState {
    pub config: LocalServerConfig,
    pub local_host: Arc<LocalHost>,
    pub workflow_state_rx: watch::Receiver<WorkflowHostState>,
    pub sacrum_client: RwLock<Option<Arc<GraphqlClient>>>,
    pub active_project_id: RwLock<Option<String>>,
    pub active_project_path: RwLock<Option<String>>,
    pub path_authorizer: PathAuthorizer,
    pub realtime_tx: broadcast::Sender<RealtimeUpdate>,
    auth_machine: Mutex<LocalServerAuthMachine>,
    auth_trace: Mutex<Option<Vec<TraceObservation>>>,
    next_conn_seq: AtomicU64,
}

impl LocalServerState {
    pub fn new(
        config: LocalServerConfig,
        local_host: Arc<LocalHost>,
        workflow_state_rx: watch::Receiver<WorkflowHostState>,
        path_authorizer: PathAuthorizer,
    ) -> Self {
        let (realtime_tx, _) = broadcast::channel(REALTIME_BROADCAST_CAPACITY);
        Self {
            config,
            local_host,
            workflow_state_rx,
            sacrum_client: RwLock::new(None),
            active_project_id: RwLock::new(None),
            active_project_path: RwLock::new(None),
            path_authorizer,
            realtime_tx,
            auth_machine: Mutex::new(LocalServerAuthMachine::new()),
            auth_trace: Mutex::new(None),
            next_conn_seq: AtomicU64::new(1),
        }
    }

    pub async fn with_sacrum_client(self, client: Arc<GraphqlClient>) -> Self {
        let project_id = client.project_id().trim().to_string();
        if !project_id.is_empty() {
            *self.active_project_id.write().await = Some(project_id);
        }
        *self.sacrum_client.write().await = Some(client);
        self
    }

    pub fn with_realtime_sender(mut self, realtime_tx: broadcast::Sender<RealtimeUpdate>) -> Self {
        self.realtime_tx = realtime_tx;
        self
    }

    pub fn subscribe_realtime(&self) -> broadcast::Receiver<RealtimeUpdate> {
        self.realtime_tx.subscribe()
    }

    /// Reload the Sacrum `GraphqlClient` from `load_config_file()`.
    ///
    /// Returns `true` when a client was built from a non-empty URL and token,
    /// or `false` when Sacrum credentials are not configured yet.
    pub async fn reload_sacrum_client(&self, project_id: Option<&str>) -> bool {
        let Ok(config) = load_config_file() else {
            return false;
        };
        let base_url = std::env::var("VTB_URL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| config.sacrum.url.trim().to_string());
        let token = config
            .sacrum
            .token
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(ToOwned::to_owned);
        let (Some(token), false) = (token, base_url.is_empty()) else {
            return false;
        };

        let existing_project_id = self.active_project_id.read().await.clone();
        let effective_project_id = project_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(ToOwned::to_owned)
            .or(existing_project_id)
            .or_else(|| {
                config
                    .projects
                    .values()
                    .next()
                    .map(|section| section.id.clone())
            })
            .unwrap_or_default();

        if !effective_project_id.is_empty() {
            let matched_path = config
                .projects
                .values()
                .find(|section| section.id == effective_project_id)
                .map(|section| section.path.clone());
            *self.active_project_id.write().await = Some(effective_project_id.clone());
            if let Some(path) = matched_path {
                *self.active_project_path.write().await = Some(path);
            }
        }

        let client = Arc::new(GraphqlClient::new(SacrumConfig::new(
            base_url,
            token,
            effective_project_id,
        )));
        *self.sacrum_client.write().await = Some(client);
        true
    }

    pub fn enable_auth_trace(&self) {
        let initial = self
            .auth_machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .initial_observation();
        *self.auth_trace.lock().unwrap_or_else(|e| e.into_inner()) = Some(vec![initial]);
    }

    pub fn take_auth_trace(&self) -> Vec<TraceObservation> {
        self.auth_trace
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_default()
    }

    pub fn auth_epoch(&self) -> u64 {
        self.auth_machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .session_epoch()
    }

    pub fn next_conn_id(&self) -> String {
        let seq = self.next_conn_seq.fetch_add(1, Ordering::Relaxed);
        format!("c{seq}")
    }

    pub fn record_auth_event(&self, event: AuthMachineEvent) -> AuthStepOutcome {
        let (outcome, obs) = self
            .auth_machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .step(event);
        if let Some(trace) = self
            .auth_trace
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            trace.push(obs);
        }
        outcome
    }

    pub fn health(&self) -> HealthResponse {
        HealthResponse {
            status: "ok".to_string(),
            protocol_version: LOCAL_SERVER_PROTOCOL_VERSION,
            boot_epoch: self.config.boot_epoch(),
        }
    }

    pub async fn session_info(&self) -> SessionInfo {
        let wf_state = self.workflow_state_rx.borrow().clone();
        let active_project_id = self.active_project_id.read().await.clone();
        let active_project_path = self.active_project_path.read().await.clone();
        let sacrum_configured = self.sacrum_client.read().await.is_some();
        SessionInfo::from_workflow_state(
            self.config.boot_epoch(),
            active_project_id,
            active_project_path,
            sacrum_configured,
            &wf_state,
        )
    }

    pub async fn require_sacrum(&self) -> Result<Arc<GraphqlClient>, ApiError> {
        self.sacrum_client
            .read()
            .await
            .clone()
            .ok_or_else(|| ApiError::no_project("No Sacrum project is currently selected"))
    }
}

/// Dispatch a typed `LocalServerRequest` to its domain handler.
#[expect(
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "Flat exhaustive RPC dispatch table keeps wildcard_enum_match_arm enforced across every LocalServerRequest variant."
)]
pub async fn dispatch(
    state: &LocalServerState,
    request: LocalServerRequest,
) -> LocalServerResponse {
    let result = match request {
        LocalServerRequest::Health => Ok(LocalServerResult::Health(state.health())),
        LocalServerRequest::SessionInfo => {
            Ok(LocalServerResult::SessionInfo(state.session_info().await))
        }
        LocalServerRequest::RealtimeStatus => realtime_status(state).await,
        LocalServerRequest::CatalogStatus => catalog_workspace::catalog_status(state).await,
        LocalServerRequest::WorkspaceListDirectory { path } => {
            catalog_workspace::list_directory(state, &path)
        }
        LocalServerRequest::WorkspaceReadFile { path } => {
            catalog_workspace::read_file(state, &path)
        }
        LocalServerRequest::ChatCommand { payload } => chat::handle_command(state, payload).await,
        LocalServerRequest::ChatQuerySnapshot { payload } => {
            chat::handle_query_snapshot(state, payload).await
        }
        LocalServerRequest::ListProjects => projects::list_projects(state).await,
        LocalServerRequest::GetCurrentProject => projects::get_current_project(state).await,
        LocalServerRequest::SetCurrentProject { project_id } => {
            projects::set_current_project(state, &project_id).await
        }
        LocalServerRequest::RemoveProject { slug } => projects::remove_project(&slug),
        LocalServerRequest::GetSacrumConfigStatus => projects::sacrum_config_status(),
        LocalServerRequest::SaveSacrumSettings { url, token } => {
            projects::save_sacrum_settings(state, &url, token.as_deref()).await
        }
        LocalServerRequest::GetSharedSettings => projects::shared_settings(),
        LocalServerRequest::ListBackendProjects => projects::list_backend_projects(state).await,
        LocalServerRequest::ListTasks => sacrum::list_tasks(state).await,
        LocalServerRequest::ListReadyTasks => sacrum::list_ready_tasks(state).await,
        LocalServerRequest::GetTask { task_id } => sacrum::get_task(state, &task_id).await,
        LocalServerRequest::CreateTask { request } => sacrum::create_task(state, request).await,
        LocalServerRequest::UpdateTask { task_id, request } => {
            sacrum::update_task(state, &task_id, request).await
        }
        LocalServerRequest::DeleteTask { task_id, cascade } => {
            sacrum::delete_task(state, &task_id, cascade).await
        }
        LocalServerRequest::AssignWorkflow {
            task_id,
            workflow_id,
        } => sacrum::assign_workflow(state, &task_id, &workflow_id).await,
        LocalServerRequest::SetTaskParent { task_id, parent_id } => {
            sacrum::set_task_parent(state, &task_id, &parent_id).await
        }
        LocalServerRequest::RemoveTaskParent { task_id } => {
            sacrum::remove_task_parent(state, &task_id).await
        }
        LocalServerRequest::AddTaskDependency {
            task_id,
            blocker_id,
        } => sacrum::add_task_dependency(state, &task_id, &blocker_id).await,
        LocalServerRequest::RemoveTaskDependency {
            task_id,
            blocker_id,
        } => sacrum::remove_task_dependency(state, &task_id, &blocker_id).await,
        LocalServerRequest::AddTaskSection {
            task_id,
            section_type,
            content,
        } => sacrum::add_task_section(state, &task_id, section_type, content).await,
        LocalServerRequest::ToggleTaskSectionDone {
            task_id,
            section_type,
            order,
        } => sacrum::toggle_task_section_done(state, &task_id, section_type, order).await,
        LocalServerRequest::RemoveTaskSection {
            task_id,
            section_type,
            order,
        } => sacrum::remove_task_section(state, &task_id, section_type, order).await,
        LocalServerRequest::ListWorkflows => sacrum::list_workflows(state).await,
        LocalServerRequest::GetWorkflow { workflow_id } => {
            sacrum::get_workflow(state, &workflow_id).await
        }
        LocalServerRequest::CreateWorkflow { request } => {
            sacrum::create_workflow(state, request).await
        }
        LocalServerRequest::UpdateWorkflow {
            workflow_id,
            request,
        } => sacrum::update_workflow(state, &workflow_id, request).await,
        LocalServerRequest::DeleteWorkflow { workflow_id } => {
            sacrum::delete_workflow(state, &workflow_id).await
        }
        LocalServerRequest::ListWorkflowTransitions { workflow_id } => {
            sacrum::list_workflow_transitions(state, &workflow_id).await
        }
        LocalServerRequest::ListStepsForWorkflow { workflow_id } => {
            sacrum::list_steps_for_workflow(state, &workflow_id).await
        }
        LocalServerRequest::GetStep { step_id } => sacrum::get_step(state, &step_id).await,
        LocalServerRequest::UpdateStep { step_id, request } => {
            sacrum::update_step(state, &step_id, request).await
        }
        LocalServerRequest::DeleteStep { step_id } => sacrum::delete_step(state, &step_id).await,
        LocalServerRequest::ListProjectArtifacts => sacrum::list_project_artifacts(state).await,
        LocalServerRequest::ListTaskArtifacts { task_id } => {
            sacrum::list_task_artifacts(state, &task_id).await
        }
        LocalServerRequest::CreateArtifact {
            filename,
            body,
            task_id,
            logical_name,
        } => sacrum::create_artifact(state, filename, body, task_id, logical_name).await,
        LocalServerRequest::UpdateArtifact {
            artifact_id,
            body,
            filename,
        } => sacrum::update_artifact(state, &artifact_id, body, filename).await,
        LocalServerRequest::DeleteArtifact { artifact_id } => {
            sacrum::delete_artifact(state, &artifact_id).await
        }
        LocalServerRequest::RunWorkflow { task_id } => sacrum::run_workflow(state, &task_id).await,
        LocalServerRequest::OrchestrateTask { task_id } => {
            sacrum::orchestrate_task(state, &task_id).await
        }
        LocalServerRequest::StopRun { target } => sacrum::stop_run(state, target).await,
        LocalServerRequest::StopOrchestrator { task_id } => {
            sacrum::stop_orchestrator(state, &task_id).await
        }
        LocalServerRequest::GetTaskExecutions { task_id } => {
            sacrum::get_task_executions(state, &task_id).await
        }
        LocalServerRequest::GetExecution { execution_id } => {
            sacrum::get_execution(state, &execution_id).await
        }
        LocalServerRequest::GetActiveRun { task_id } => {
            sacrum::get_active_run(state, &task_id).await
        }
        LocalServerRequest::GetTaskRuns { task_id } => sacrum::get_task_runs(state, &task_id).await,
        LocalServerRequest::GetTaskRunTrace { run_id } => {
            sacrum::get_task_run_trace(state, &run_id).await
        }
        LocalServerRequest::ListDaemons => sacrum::list_daemons(state).await,
        LocalServerRequest::GetDaemon { daemon_id } => sacrum::get_daemon(state, &daemon_id).await,
        LocalServerRequest::RenameDaemon { daemon_id, name } => {
            sacrum::rename_daemon(state, &daemon_id, name).await
        }
        LocalServerRequest::RevokeDaemon { daemon_id } => {
            sacrum::revoke_daemon(state, &daemon_id).await
        }
        LocalServerRequest::ListNotifications { limit } => {
            sacrum::list_notifications(state, limit).await
        }
        LocalServerRequest::MarkNotificationsRead { ids } => {
            sacrum::mark_notifications_read(state, &ids).await
        }
    };

    match result {
        Ok(data) => LocalServerResponse::ok(data),
        Err(error) => LocalServerResponse::err(error),
    }
}

async fn realtime_status(state: &LocalServerState) -> Result<LocalServerResult, ApiError> {
    let wf = state.workflow_state_rx.borrow().clone();
    let session = state.session_info().await;
    Ok(LocalServerResult::RealtimeStatus(RealtimeStatusPayload {
        workflow_host_phase: session.workflow_host_phase,
        connected: wf.can_execute_workflows(),
        daemon_id: wf.daemon_id().map(ToOwned::to_owned),
    }))
}
