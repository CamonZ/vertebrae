//! Request dispatch and shared state for `local-server` handlers.

mod catalog_workspace;
mod chat;
mod chat_association;
mod chat_catalog;
mod freshness;
pub(crate) mod github;
mod projects;
mod reviews;
mod sacrum;
mod settings;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::{RwLock, broadcast, watch};
use vertebrae_chat_runtime::PathAuthorizer;
use vertebrae_project_registry::ProjectRegistry;
use vertebrae_sacrum_client::{GraphqlClient, Projects, SacrumConfig, load_config_file};
use vertebrae_sacrum_realtime::RealtimeUpdate;

use crate::host::{LocalHost, WorkflowHostState};
use crate::local_server::auth::LocalServerConfig;
use crate::local_server::auth_state::{
    AuthMachineEvent, AuthStepOutcome, LocalServerAuthMachine, TraceObservation,
};
use crate::local_server::protocol::{
    ApiError, HealthResponse, LOCAL_SERVER_PROTOCOL_VERSION, LocalServerRequest,
    LocalServerResponse, LocalServerResult, RealtimeStatusPayload, SessionInfo, WsEventPayload,
};
use crate::updates::Updates;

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
    realtime_connected: AtomicBool,
    pub realtime_tx: broadcast::Sender<RealtimeUpdate>,
    pub review_event_tx: broadcast::Sender<WsEventPayload>,
    pub review_threads_cache: vertebrae_review_engine::github::ReviewThreadsCache,
    auth_machine: Mutex<LocalServerAuthMachine>,
    auth_trace: Mutex<Option<Vec<TraceObservation>>>,
    next_conn_seq: AtomicU64,
    updates: Option<Arc<Updates>>,
}

impl LocalServerState {
    pub fn new(
        config: LocalServerConfig,
        local_host: Arc<LocalHost>,
        workflow_state_rx: watch::Receiver<WorkflowHostState>,
        path_authorizer: PathAuthorizer,
    ) -> Self {
        let (realtime_tx, _) = broadcast::channel(REALTIME_BROADCAST_CAPACITY);
        let (review_event_tx, _) = broadcast::channel(REALTIME_BROADCAST_CAPACITY);
        Self {
            config,
            local_host,
            workflow_state_rx,
            sacrum_client: RwLock::new(None),
            active_project_id: RwLock::new(None),
            active_project_path: RwLock::new(None),
            path_authorizer,
            realtime_connected: AtomicBool::new(false),
            realtime_tx,
            review_event_tx,
            review_threads_cache: vertebrae_review_engine::github::ReviewThreadsCache::default(),
            auth_machine: Mutex::new(LocalServerAuthMachine::new()),
            auth_trace: Mutex::new(None),
            next_conn_seq: AtomicU64::new(1),
            updates: None,
        }
    }

    pub fn with_updates(mut self, updates: Arc<Updates>) -> Self {
        self.updates = Some(updates);
        self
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

    pub fn publish_review_event(&self, event: WsEventPayload) {
        let _ = self.review_event_tx.send(event);
    }

    pub fn subscribe_review_events(&self) -> broadcast::Receiver<WsEventPayload> {
        self.review_event_tx.subscribe()
    }

    /// The projects registered with the daemon behind this server.
    pub(super) fn project_registry(&self) -> Result<ProjectRegistry, ApiError> {
        Ok(ProjectRegistry::in_data_dir(&chat::data_root(self)?))
    }

    pub(super) fn projects(&self) -> Result<Projects, ApiError> {
        self.project_registry()?
            .projects()
            .map_err(|error| ApiError::internal(error.to_string()))
    }

    /// Reload the Sacrum `GraphqlClient` from `load_config_file()`.
    ///
    /// Returns `true` when a client was built from a non-empty URL and token,
    /// or `false` when Sacrum credentials are not configured yet.
    pub async fn reload_sacrum_client(&self, project_id: Option<&str>) -> bool {
        let (Ok(config), Ok(projects)) = (load_config_file(), self.projects()) else {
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
            .or_else(|| projects.values().next().map(|project| project.id.clone()))
            .unwrap_or_default();

        if !effective_project_id.is_empty() {
            let matched_path = projects
                .values()
                .find(|project| project.id == effective_project_id)
                .map(|project| project.path.clone());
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

pub async fn dispatch(
    state: &LocalServerState,
    request: LocalServerRequest,
) -> LocalServerResponse {
    vertebrae_chat_runtime::account_catalog::with_catalog_store(
        state.local_host.manager().local_store(),
        dispatch_inner(state, request),
    )
    .await
}

fn updates(state: &LocalServerState) -> Result<&Updates, ApiError> {
    state
        .updates
        .as_deref()
        .ok_or_else(|| ApiError::internal("This server does not manage updates"))
}

/// Dispatch a typed `LocalServerRequest` to its domain handler.
#[expect(
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "Flat exhaustive RPC dispatch table keeps wildcard_enum_match_arm enforced across every LocalServerRequest variant."
)]
async fn dispatch_inner(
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
        LocalServerRequest::GetLocalFileRoots { project_root } => {
            catalog_workspace::get_local_file_roots(&project_root)
        }
        LocalServerRequest::WorktreeFileExists {
            worktree_path,
            path,
        } => catalog_workspace::worktree_file_exists(worktree_path, path).await,
        LocalServerRequest::LoadWorktreeChanges {
            worktree_path,
            request,
        } => catalog_workspace::load_worktree_changes(worktree_path, request).await,
        LocalServerRequest::LoadChangeSides {
            worktree_path,
            comparison,
            path,
            old_path,
            semantic,
        } => {
            catalog_workspace::load_change_sides(
                worktree_path,
                comparison,
                path,
                old_path,
                semantic,
            )
            .await
        }
        LocalServerRequest::WalkPieces { files } => catalog_workspace::walk_pieces(files).await,
        LocalServerRequest::CodeIntelligence {
            worktree_path,
            snapshot,
            request,
        } => catalog_workspace::code_intelligence(worktree_path, snapshot, request).await,
        LocalServerRequest::ListWorktreeDirectory {
            worktree_path,
            path,
        } => catalog_workspace::list_worktree_directory(worktree_path, path).await,
        LocalServerRequest::ReadWorktreeFile {
            worktree_path,
            path,
        } => catalog_workspace::read_worktree_file(worktree_path, path).await,
        LocalServerRequest::ReadWorktreeBaselineFile {
            worktree_path,
            path,
            commit,
        } => catalog_workspace::read_worktree_baseline_file(worktree_path, path, commit).await,
        LocalServerRequest::SaveWorktreeFile {
            worktree_path,
            path,
            contents,
            expected_revision,
        } => {
            catalog_workspace::save_worktree_file(worktree_path, path, contents, expected_revision)
                .await
        }
        LocalServerRequest::ResolveChatCheckout {
            project_root,
            worktree_path,
        } => Ok(chat_association::resolve_chat_checkout(project_root, worktree_path).await),
        LocalServerRequest::GetMainChatWorktree { project_root } => {
            chat_association::get_main_chat_worktree(state, project_root).await
        }
        LocalServerRequest::ResolveChatAssociation { input } => {
            chat_association::resolve_chat_association(state, input).await
        }
        LocalServerRequest::ResolveChatAssociationEntity { project_root, id } => {
            chat_association::resolve_chat_association_entity(state, project_root, id).await
        }
        LocalServerRequest::ChatCommand { command } => chat::handle_command(state, *command).await,
        LocalServerRequest::ChatQuerySnapshot { query } => {
            chat::handle_query_snapshot(state, query).await
        }
        LocalServerRequest::GetSupportedLocalChatHarnesses => {
            chat::get_supported_harnesses(state).await
        }
        LocalServerRequest::PrewarmLocalChatSession { input } => {
            chat::prewarm_session(state, *input).await
        }
        LocalServerRequest::ReleaseLocalChatStandby { chat_session_id } => {
            chat::release_standby(state, chat_session_id).await
        }
        LocalServerRequest::CreateLocalChatSession { input } => {
            chat::create_session(state, *input).await
        }
        LocalServerRequest::RefreshLocalChatSessionGate {
            backend_session_id,
            gate,
        } => chat::refresh_gate(state, backend_session_id, *gate).await,
        LocalServerRequest::SubmitLocalChatMessage {
            backend_session_id,
            request_id,
            content,
            settings,
        } => chat::submit_message(state, backend_session_id, request_id, content, settings).await,
        LocalServerRequest::SendLocalChatMessage {
            backend_session_id,
            content,
            settings,
        } => chat::send_message(state, backend_session_id, content, settings).await,
        LocalServerRequest::LocalChatDeliveryQueue {
            backend_session_id,
            action,
        } => chat::delivery_queue(state, backend_session_id, action).await,
        LocalServerRequest::CompactLocalChatSession { backend_session_id } => {
            chat::compact_session(state, backend_session_id).await
        }
        LocalServerRequest::SteerLocalChatTurn {
            backend_session_id,
            expected_turn_id,
            content,
        } => chat::steer_turn(state, backend_session_id, expected_turn_id, content).await,
        LocalServerRequest::InterruptLocalChatTurn {
            backend_session_id,
            expected_turn_id,
        } => chat::interrupt_turn(state, backend_session_id, expected_turn_id).await,
        LocalServerRequest::CloseLocalChatSession { backend_session_id } => {
            chat::close_session(state, backend_session_id).await
        }
        LocalServerRequest::SetLocalChatRecordingWorktree {
            backend_session_id,
            worktree_path,
            intended_branch,
        } => {
            chat::set_recording_worktree(state, backend_session_id, worktree_path, intended_branch)
                .await
        }
        LocalServerRequest::InferLocalChatSessionTitle { input } => {
            chat::infer_title(state, input).await
        }
        LocalServerRequest::LoadLocalChatSessionIndex => chat::load_session_index(state).await,
        LocalServerRequest::RecoverLocalChatSessionIndex => {
            chat::recover_session_index(state).await
        }
        LocalServerRequest::SaveLocalChatSessionIndex { input } => {
            chat::save_session_index(state, input).await
        }
        LocalServerRequest::LoadLocalChatQueues => chat::load_queues(state).await,
        LocalServerRequest::SaveLocalChatQueue {
            session_id,
            session,
        } => chat::save_queue(state, session_id, session.map(|s| *s)).await,
        LocalServerRequest::LoadChatWorkspace { scope } => {
            chat::load_chat_workspace(state, scope).await
        }
        LocalServerRequest::SaveChatWorkspace { input } => {
            chat::save_chat_workspace(state, input).await
        }
        LocalServerRequest::LoadChatDrafts { scope } => chat::load_chat_drafts(state, scope).await,
        LocalServerRequest::LoadChatDraftRevisions { scope } => {
            chat::load_chat_draft_revisions(state, scope).await
        }
        LocalServerRequest::SaveChatDraft { input } => chat::save_chat_draft(state, input).await,
        LocalServerRequest::ClearChatDraft { input } => chat::clear_chat_draft(state, input).await,
        LocalServerRequest::FlushChatPersistence => chat::flush_chat_persistence(state).await,
        LocalServerRequest::LoadLocalChatAnnotations { session_id } => {
            chat::load_annotations(state, session_id).await
        }
        LocalServerRequest::DeleteLocalChatAnnotations { session_id } => {
            chat::delete_annotations(state, session_id).await
        }
        LocalServerRequest::DiscoverLocalChatChildSessions { input } => {
            chat::discover_child_sessions(input).await
        }
        LocalServerRequest::LoadLocalChatSessionReplay { input } => {
            chat::load_session_replay(input).await
        }
        LocalServerRequest::ResolvePermissionRequest {
            request_id,
            decision,
        } => chat::resolve_permission(state, request_id, decision).await,
        LocalServerRequest::LoadAcpTranscript { session_id } => {
            chat::load_acp_transcript(state, session_id).await
        }
        LocalServerRequest::RecoverAcpTranscript {
            provider_id,
            provider_resume_id,
            working_dir,
        } => {
            chat::recover_acp_transcript(state, provider_id, provider_resume_id, working_dir).await
        }
        LocalServerRequest::ClassifyChatTurnAttention { input } => {
            chat_catalog::classify_chat_turn_attention(state, input).await
        }
        LocalServerRequest::AnalyzeToolActivities { calls } => {
            chat_catalog::analyze_tool_activities(calls).await
        }
        LocalServerRequest::ClassifyToolOperations {
            commands,
            project_path,
            session_id,
        } => {
            chat_catalog::classify_tool_operations(state, commands, project_path, session_id).await
        }
        LocalServerRequest::ExportLocalChatCatalogDiagnostic => {
            chat_catalog::export_catalog_diagnostic(state).await
        }
        LocalServerRequest::LoadLocalChatProjectHistory {
            project_id,
            include_completed,
        } => chat_catalog::load_project_history(state, project_id, include_completed).await,
        LocalServerRequest::LoadCachedLocalChatProjectExclusions { project_id } => {
            chat_catalog::load_cached_exclusions(state, project_id).await
        }
        LocalServerRequest::MoveLocalChat {
            chat_id,
            source_path,
            destination_id,
            mutation_id,
        } => {
            chat_catalog::move_local_chat(state, chat_id, source_path, destination_id, mutation_id)
                .await
        }
        LocalServerRequest::ListReviewThreads { project_id } => {
            chat_catalog::list_review_threads(state, project_id).await
        }
        LocalServerRequest::PutReviewThread {
            project_id,
            thread_id,
            payload,
        } => chat_catalog::put_review_thread(state, project_id, thread_id, payload).await,
        LocalServerRequest::TombstoneReviewThread {
            project_id,
            thread_id,
        } => chat_catalog::tombstone_review_thread(state, project_id, thread_id).await,
        LocalServerRequest::CheckReviewAnchorWorktree { worktree } => {
            chat_catalog::check_review_anchor_worktree(worktree).await
        }
        LocalServerRequest::CaptureReviewAnchor { request } => {
            chat_catalog::capture_review_anchor(state, request).await
        }
        LocalServerRequest::MapReviewThreads { worktree, threads } => {
            chat_catalog::map_review_threads(worktree, threads).await
        }
        LocalServerRequest::FollowDiscussionEdit { request } => {
            chat_catalog::follow_discussion_edit(state, request).await
        }
        LocalServerRequest::ReadReviewAnchor {
            worktree,
            thread_id,
            range,
        } => chat_catalog::read_review_anchor(worktree, thread_id, range).await,
        LocalServerRequest::ListProjects => projects::list_projects(state).await,
        LocalServerRequest::GetCurrentProject => projects::get_current_project(state).await,
        LocalServerRequest::SetCurrentProject { project_id } => {
            projects::set_current_project(state, &project_id).await
        }
        LocalServerRequest::RemoveProject { slug } => projects::remove_project(state, &slug).await,
        LocalServerRequest::GetSacrumConfigStatus => projects::sacrum_config_status(),
        LocalServerRequest::SaveSacrumSettings { url, token } => {
            projects::save_sacrum_settings(state, &url, token.as_deref()).await
        }
        LocalServerRequest::GetSharedSettings => settings::get_shared_settings().await,
        LocalServerRequest::SaveSharedSettings { revision, edit } => {
            settings::save_shared_settings(state, revision, edit).await
        }
        LocalServerRequest::InitializeProject {
            path,
            name,
            numbering,
        } => projects::initialize_project(state, &path, name, numbering).await,
        LocalServerRequest::CheckProjectName { path, name } => {
            projects::check_project_name(state, &path, &name)
        }
        LocalServerRequest::ListBackendProjects => projects::list_backend_projects(state).await,
        LocalServerRequest::GetProjectNumbering { project_id } => {
            projects::get_project_numbering(state, &project_id).await
        }
        LocalServerRequest::SetProjectKeyPrefix {
            project_id,
            key_prefix,
        } => projects::set_project_key_prefix(state, &project_id, key_prefix.as_deref()).await,
        LocalServerRequest::GetCurrentProjectScope => {
            projects::get_current_project_scope(state).await
        }
        LocalServerRequest::GetCurrentProjectPath => {
            projects::get_current_project_path(state).await
        }
        LocalServerRequest::HasProjectSelected => projects::has_project_selected(state).await,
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
        LocalServerRequest::SyncDependencies {
            task_id,
            depends_on_ids,
        } => sacrum::sync_dependencies(state, &task_id, &depends_on_ids).await,
        LocalServerRequest::AddTaskSection {
            task_id,
            section_type,
            content,
        } => sacrum::add_task_section(state, &task_id, section_type, content).await,
        LocalServerRequest::EditSection {
            task_id,
            section_type,
            ordinal,
            new_content,
        } => sacrum::edit_section(state, &task_id, section_type, ordinal, &new_content).await,
        LocalServerRequest::ToggleTaskSectionDone {
            task_id,
            section_type,
            order,
        } => sacrum::toggle_task_section_done(state, &task_id, section_type, order).await,
        LocalServerRequest::SwapSections {
            task_id,
            section_type,
            first_ordinal,
            second_ordinal,
        } => {
            sacrum::swap_sections(state, &task_id, section_type, first_ordinal, second_ordinal)
                .await
        }
        LocalServerRequest::RemoveTaskSection {
            task_id,
            section_type,
            order,
        } => sacrum::remove_task_section(state, &task_id, section_type, order).await,
        LocalServerRequest::AddCriterionRef {
            task_id,
            section_ordinal,
            file_path,
            line_number,
            name,
        } => {
            sacrum::add_criterion_ref(
                state,
                &task_id,
                section_ordinal,
                vertebrae_core::CodeRef {
                    path: file_path,
                    line_start: line_number,
                    line_end: None,
                    name,
                    description: None,
                },
            )
            .await
        }
        LocalServerRequest::AddCodeRef { task_id, reference } => {
            sacrum::add_code_ref(state, &task_id, reference).await
        }
        LocalServerRequest::RemoveCodeRefs { task_id, indices } => {
            sacrum::remove_code_refs(state, &task_id, indices).await
        }
        LocalServerRequest::ReplaceCodeRefs { task_id, refs } => {
            sacrum::replace_code_refs(state, &task_id, refs).await
        }
        LocalServerRequest::ListWorkflows => sacrum::list_workflows(state).await,
        LocalServerRequest::GetWorkflow { workflow_id } => {
            sacrum::get_workflow(state, &workflow_id).await
        }
        LocalServerRequest::GetWorkflowWithTasks { workflow_id } => {
            sacrum::get_workflow_with_tasks(state, &workflow_id).await
        }
        LocalServerRequest::GetWorkflowWithTaskDetails { workflow_id } => {
            sacrum::get_workflow_with_task_details(state, &workflow_id).await
        }
        LocalServerRequest::GetPipelineSummary => sacrum::get_pipeline_summary(state).await,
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
            sacrum::list_workflow_transitions(state, workflow_id.as_deref()).await
        }
        LocalServerRequest::CreateWorkflowTransition {
            from_workflow_id,
            to_workflow_id,
            label,
            target_step_id,
        } => {
            sacrum::create_workflow_transition(
                state,
                &from_workflow_id,
                &to_workflow_id,
                label,
                target_step_id,
            )
            .await
        }
        LocalServerRequest::DeleteWorkflowTransition {
            from_workflow_id,
            to_workflow_id,
        } => sacrum::delete_workflow_transition(state, &from_workflow_id, &to_workflow_id).await,
        LocalServerRequest::ListStepsForWorkflow { workflow_id } => {
            sacrum::list_steps_for_workflow(state, &workflow_id).await
        }
        LocalServerRequest::GetStep { step_id } => sacrum::get_step(state, &step_id).await,
        LocalServerRequest::CreateStep { options } => sacrum::create_step(state, options).await,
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
            attachment,
            metadata,
            logical_name,
        } => {
            sacrum::create_artifact(
                state,
                sacrum::NewArtifactParams {
                    filename,
                    body,
                    attachment,
                    metadata,
                    logical_name,
                },
            )
            .await
        }
        LocalServerRequest::UpdateArtifact {
            artifact_id,
            body,
            filename,
        } => sacrum::update_artifact(state, &artifact_id, body, filename).await,
        LocalServerRequest::DeleteArtifact { artifact_id } => {
            sacrum::delete_artifact(state, &artifact_id).await
        }
        LocalServerRequest::SaveStatechartArtifact { body, ticket_id } => {
            sacrum::save_statechart_artifact(state, body, ticket_id).await
        }
        LocalServerRequest::SaveFlowArtifact { body, ticket_id } => {
            sacrum::save_flow_artifact(state, body, ticket_id).await
        }
        LocalServerRequest::ListArtifactPresentations => {
            sacrum::list_artifact_presentations(state).await
        }
        LocalServerRequest::FindArtifactPresentation { artifact_id } => {
            sacrum::find_artifact_presentation(state, &artifact_id).await
        }
        LocalServerRequest::RunWorkflow {
            task_id,
            max_concurrency,
        } => sacrum::run_workflow(state, &task_id, max_concurrency).await,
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
        LocalServerRequest::GetExecutionLogs { execution_id } => {
            sacrum::get_execution_logs(state, &execution_id).await
        }
        LocalServerRequest::GetActiveRun { task_id } => {
            sacrum::get_active_run(state, &task_id).await
        }
        LocalServerRequest::GetTaskRuns { task_id } => sacrum::get_task_runs(state, &task_id).await,
        LocalServerRequest::GetTaskSubtreeExecutionSummary { task_id } => {
            sacrum::get_task_subtree_execution_summary(state, &task_id).await
        }
        LocalServerRequest::GetTaskRunHistory {
            include_completed,
            search,
            after,
            limit,
        } => sacrum::get_task_run_history(state, include_completed, search, after, limit).await,
        LocalServerRequest::GetRunLogPage { run_id, before } => {
            sacrum::get_run_log_page(state, &run_id, before).await
        }
        LocalServerRequest::GetRunTreePage {
            project_id,
            root_run_id,
            before,
        } => sacrum::get_run_tree_page(state, &project_id, &root_run_id, before).await,
        LocalServerRequest::GetRunExecutionsPage { run_id, before } => {
            sacrum::get_run_executions_page(state, &run_id, before).await
        }
        LocalServerRequest::GetStepEvidence {
            run_id,
            execution_id,
        } => sacrum::get_step_evidence(state, &run_id, &execution_id).await,
        LocalServerRequest::GetArtifactRevision {
            artifact_id,
            revision,
        } => sacrum::get_artifact_revision(state, &artifact_id, revision).await,
        LocalServerRequest::GetRunArtifacts { run_id } => {
            sacrum::get_run_artifacts(state, &run_id).await
        }
        LocalServerRequest::GetRunArtifact {
            run_id,
            artifact_id,
        } => sacrum::get_run_artifact(state, &run_id, &artifact_id).await,
        LocalServerRequest::GetTaskRunTrace { run_id } => {
            sacrum::get_task_run_trace(state, &run_id).await
        }
        LocalServerRequest::GetHumanInputDraft { execution_id } => {
            sacrum::get_human_input_draft(state, &execution_id).await
        }
        LocalServerRequest::SetHumanInputDraft {
            execution_id,
            values,
        } => sacrum::set_human_input_draft(state, &execution_id, values).await,
        LocalServerRequest::SubmitHumanInputDraft { execution_id } => {
            sacrum::submit_human_input_draft(state, &execution_id).await
        }
        LocalServerRequest::GetSacrumConnectionIdentity => {
            sacrum::get_sacrum_connection_identity(state).await
        }
        LocalServerRequest::ListDaemons => sacrum::list_daemons(state).await,
        LocalServerRequest::ListDaemonFleet { connection_id } => {
            sacrum::list_daemon_fleet(state, &connection_id).await
        }
        LocalServerRequest::GetDaemon {
            connection_id,
            daemon_id,
        } => sacrum::get_daemon(state, &connection_id, &daemon_id).await,
        LocalServerRequest::GetDaemonEnrollmentMetadata {
            connection_id,
            daemon_id,
        } => sacrum::get_daemon_enrollment_metadata(state, &connection_id, &daemon_id).await,
        LocalServerRequest::CreateDaemon {
            connection_id,
            name,
        } => sacrum::create_daemon(state, &connection_id, name).await,
        LocalServerRequest::RenameDaemon {
            connection_id,
            daemon_id,
            name,
        } => sacrum::rename_daemon(state, &connection_id, &daemon_id, name).await,
        LocalServerRequest::SetDaemonMaxConcurrency {
            connection_id,
            daemon_id,
            max_concurrency,
        } => {
            sacrum::set_daemon_max_concurrency(state, &connection_id, &daemon_id, max_concurrency)
                .await
        }
        LocalServerRequest::ClearDaemonMaxConcurrency {
            connection_id,
            daemon_id,
        } => sacrum::clear_daemon_max_concurrency(state, &connection_id, &daemon_id).await,
        LocalServerRequest::RevokeDaemon {
            connection_id,
            daemon_id,
        } => sacrum::revoke_daemon(state, &connection_id, &daemon_id).await,
        LocalServerRequest::UnregisterDaemon {
            connection_id,
            daemon_id,
        } => sacrum::unregister_daemon(state, &connection_id, &daemon_id).await,
        LocalServerRequest::RotateDaemonCredentials {
            connection_id,
            daemon_id,
        } => sacrum::rotate_daemon_credentials(state, &connection_id, &daemon_id).await,
        LocalServerRequest::ListProjectLocations { connection_id } => {
            sacrum::list_project_locations(state, &connection_id).await
        }
        LocalServerRequest::CompareRevisions { projects } => {
            freshness::compare_revisions(state, projects).await
        }
        LocalServerRequest::UpdateStatus => {
            updates(state).map(|updates| LocalServerResult::UpdateStatus(updates.status()))
        }
        LocalServerRequest::CheckForUpdate => match updates(state) {
            Ok(updates) => Ok(LocalServerResult::UpdateStatus(updates.check().await)),
            Err(error) => Err(error),
        },
        LocalServerRequest::InstallUpdate { version, build } => {
            updates(state).and_then(|updates| {
                updates
                    .install(version, build)
                    .map(LocalServerResult::UpdateStatus)
                    .map_err(ApiError::bad_request)
            })
        }
        LocalServerRequest::SetProjectLocation {
            connection_id,
            project_id,
            location_id,
            enabled,
        } => {
            sacrum::set_project_location(state, &connection_id, project_id, location_id, enabled)
                .await
        }
        LocalServerRequest::ListTaskPlacements {
            connection_id,
            task_ids,
        } => sacrum::list_task_placements(state, &connection_id, &task_ids).await,
        LocalServerRequest::PlaceTasks {
            connection_id,
            task_ids,
            change,
        } => sacrum::place_tasks(state, &connection_id, &task_ids, &change).await,
        LocalServerRequest::GetProjectPlacement {
            connection_id,
            project_id,
        } => sacrum::get_project_placement(state, &connection_id, project_id).await,
        LocalServerRequest::SetProjectPlacementPolicy {
            connection_id,
            project_id,
            policy,
        } => {
            sacrum::set_project_placement_policy(state, &connection_id, project_id, policy.as_ref())
                .await
        }
        LocalServerRequest::GetTaskPlacementPolicy {
            connection_id,
            task_id,
        } => sacrum::get_task_placement_policy(state, &connection_id, task_id).await,
        LocalServerRequest::SetTaskPlacementAdditions {
            connection_id,
            task_id,
            additions,
        } => {
            sacrum::set_task_placement_additions(state, &connection_id, task_id, additions.as_ref())
                .await
        }
        LocalServerRequest::PreviewRequirements {
            connection_id,
            draft,
        } => sacrum::preview_requirements(state, &connection_id, &draft).await,
        LocalServerRequest::SaveRequirements {
            connection_id,
            draft,
        } => sacrum::save_requirements(state, &connection_id, &draft).await,
        LocalServerRequest::ChangeProjectRepository {
            connection_id,
            change,
        } => sacrum::change_project_repository(state, &connection_id, &change).await,
        LocalServerRequest::ListCapabilityEvidence { connection_id } => {
            sacrum::list_capability_evidence(state, &connection_id).await
        }
        LocalServerRequest::ReadRemoteWorkspace {
            connection_id,
            target,
            operation,
        } => sacrum::read_remote_workspace(state, &connection_id, target, operation).await,
        LocalServerRequest::ListNotifications {
            after_inserted_at,
            after_id,
            limit,
            unread_only,
        } => {
            sacrum::list_notifications(state, after_inserted_at, after_id, limit, unread_only).await
        }
        LocalServerRequest::MarkNotificationsRead { ids } => {
            sacrum::mark_notifications_read(state, &ids).await
        }
        LocalServerRequest::ResolveWorktreeGithub {
            worktree_path,
            branch,
        } => github::resolve_worktree_github(worktree_path, branch).await,
        LocalServerRequest::PollGithubPrs { requests } => github::poll_github_prs(requests).await,
        LocalServerRequest::GetGithubCiRun { request } => github::get_github_ci_run(request).await,
        LocalServerRequest::RerunGithubPrCheck {
            worktree_path,
            branch,
            repo,
            pr_number,
            check_id,
        } => github::rerun_github_pr_check(worktree_path, branch, repo, pr_number, check_id).await,
        LocalServerRequest::CancelGithubPrCheck {
            worktree_path,
            branch,
            repo,
            pr_number,
            check_id,
        } => github::cancel_github_pr_check(worktree_path, branch, repo, pr_number, check_id).await,
        LocalServerRequest::GetWorktreePublishedHead {
            worktree_path,
            branch,
        } => github::get_worktree_published_head(worktree_path, branch).await,
        LocalServerRequest::GetGithubPrReviewThreads {
            worktree_path,
            branch,
            repo,
            pr_number,
            refresh,
        } => {
            github::get_github_pr_review_threads(
                state,
                github::ReviewThreadTarget {
                    worktree_path,
                    branch,
                    repo,
                    pr_number,
                },
                refresh,
            )
            .await
        }
        LocalServerRequest::WriteGithubPrReviewThread {
            worktree_path,
            branch,
            repo,
            pr_number,
            write,
        } => {
            github::write_github_pr_review_thread(
                state,
                github::ReviewThreadTarget {
                    worktree_path,
                    branch,
                    repo,
                    pr_number,
                },
                write,
            )
            .await
        }
        LocalServerRequest::MapWorktreePrReviewThreads {
            worktree_path,
            request,
        } => github::map_worktree_pr_review_threads(worktree_path, request).await,
        LocalServerRequest::ListReviews { project_id } => reviews::list(state, project_id).await,
        LocalServerRequest::GetReviewTickets {
            project_id,
            review_ids,
        } => reviews::tickets(state, project_id, review_ids).await,
        LocalServerRequest::ListReviewBranches { project_id } => {
            reviews::branches(state, project_id).await
        }
        LocalServerRequest::FetchReviewBranches { project_id } => {
            reviews::fetch_branches(state, project_id).await
        }
        LocalServerRequest::MeasureReviewBranch {
            project_id,
            branch,
            remote,
        } => reviews::measure_branch(state, project_id, branch, remote).await,
        LocalServerRequest::OpenReview {
            project_id,
            request,
        } => reviews::open(state, project_id, request).await,
        LocalServerRequest::GetReview { review_id } => reviews::get(state, review_id).await,
        LocalServerRequest::GetReviewChanges { revision_id } => {
            reviews::changes(state, revision_id).await
        }
        LocalServerRequest::GetReviewIntent { review_id, pr } => {
            reviews::intent(state, review_id, pr).await
        }
        LocalServerRequest::SetChunkReviewed {
            review_id,
            fingerprint,
            reviewed,
        } => reviews::set_reviewed(state, review_id, fingerprint, reviewed).await,
        LocalServerRequest::StartReviewDiscussion {
            review_id,
            anchor,
            question,
        } => reviews::start_discussion(state, review_id, anchor, question).await,
        LocalServerRequest::DeleteReviewDiscussion { discussion_id } => {
            reviews::delete_discussion(state, discussion_id).await
        }
        LocalServerRequest::GetReviewEditChanges { edit_id } => {
            reviews::edit_changes(state, edit_id).await
        }
        LocalServerRequest::UndoReviewEdit { edit_id } => reviews::undo_edit(state, edit_id).await,
        LocalServerRequest::FixReviewFinding {
            review_id,
            finding_id,
        } => reviews::fix_finding(state, review_id, finding_id).await,
        LocalServerRequest::ReportReviewFindings { review_id, report } => {
            reviews::report_findings(state, review_id, report).await
        }
        LocalServerRequest::ResolveReviewFinding {
            review_id,
            source,
            key,
            note,
        } => reviews::resolve_finding(state, review_id, source, key, note).await,
        LocalServerRequest::DismissReviewFinding {
            review_id,
            finding_id,
            reason,
        } => reviews::dismiss_finding(state, review_id, finding_id, reason).await,
        LocalServerRequest::ReopenReviewFinding {
            review_id,
            finding_id,
        } => reviews::reopen_finding(state, review_id, finding_id).await,
        LocalServerRequest::UpdateBranchStory {
            review_id,
            mode,
            model,
        } => reviews::update_story(state, review_id, mode, model).await,
        LocalServerRequest::StopBranchStory { review_id } => {
            reviews::stop_story(state, review_id).await
        }
        LocalServerRequest::DeleteReview { review_id } => reviews::delete(state, review_id).await,
        LocalServerRequest::RemoveReviewWorktree {
            review_id,
            discard_uncommitted,
        } => reviews::remove_worktree(state, review_id, discard_uncommitted).await,
        LocalServerRequest::GetBranchPrs {
            project_id,
            branches,
        } => reviews::branch_prs(state, project_id, branches).await,
        LocalServerRequest::GetBranchStandings {
            project_id,
            branches,
        } => reviews::branch_standings(state, project_id, branches).await,
        LocalServerRequest::FetchReviewBranch { review_id, pr_head } => {
            reviews::fetch_review_branch(state, review_id, pr_head).await
        }
        LocalServerRequest::UpdateReviewBranch { review_id, pr_head } => {
            reviews::update_review_branch(state, review_id, pr_head).await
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
        connected: state.realtime_connected.load(Ordering::Acquire),
        daemon_id: wf.daemon_id().map(ToOwned::to_owned),
    }))
}
