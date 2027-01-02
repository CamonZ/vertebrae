//! ProjectSupervisor - per-project actor for the workflow execution daemon.
//!
//! Pure, zero-I/O execution-tracking state machine (`project_step`) driven by a
//! thin `ractor::Actor` runner that manages `StepExecutor` children, receipts,
//! and Sacrum status reporting.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use ractor::{Actor, ActorProcessingErr, ActorRef, MessagingErr, SupervisionEvent};
use tokio::task::JoinHandle;
use vertebrae_core::error::ServiceError;
use vertebrae_core::execution_service::UpdateExecutionStatusParams;
use vertebrae_core::models::ExecutionStatus;
use vertebrae_sacrum_client::{GraphqlClient, PlacementRequest};

use super::receipts::{Receipt, Receipts};
use crate::actors::step_executor::{
    StepConfig, StepExecutor, StepExecutorConfig, StepExecutorMessage, StepResult, StepSession,
};
use crate::capabilities::{DaemonCapabilities, SharedDaemonCapabilities};
use crate::phoenix::PhoenixMessage;
use crate::prerequisites::{self, UnmetPrerequisite};
use crate::resources::{Reservation, ResourceMonitor, WaitingSteps};
use crate::script_worker::{ScriptCompletion, ScriptScope, ScriptWorker};
use crate::startup_gate::HarnessStartups;

pub use crate::step_dispatch::{
    CancelStepPayload, ExecutionMetadata, ProjectAction, RunStepPayload,
    build_step_config_from_payload, classify_project_event, parse_cancel_step_payload,
    parse_run_step_payload, resolved_execution_metadata, should_dispatch_run_step,
    validate_step_harness_compatibility,
};
pub(crate) use crate::step_dispatch::{
    DeliveryFailure, RemoteExecutionMatch, attach_resolved_metadata, classify_delivery_error,
    evaluate_remote_execution, terminal_update_params,
};

const STEP_EXECUTOR_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(15);

/// How long after one recovery of unfinished receipts the next one starts.
const RECOVERY_INTERVAL: Duration = Duration::from_secs(5);

pub const VERBOSE_LOG_TARGET: &str = "daemon::verbose";
pub const CHECKPOINT_RUN_STEP_PAYLOAD: &str = "run_step_payload";
pub const CHECKPOINT_STEP_CONFIG_BUILT: &str = "step_config_built";

// ---------------------------------------------------------------------------
// Public configuration, messages, and payloads
// ---------------------------------------------------------------------------

pub struct ProjectConfig {
    pub receipt_dir: PathBuf,
    pub project_id: String,
    pub services: Arc<GraphqlClient>,
    pub project_root: PathBuf,
    pub capabilities: SharedDaemonCapabilities,
    pub script_worker: Arc<ScriptWorker>,
    pub harness_startups: Arc<HarnessStartups>,
    pub resources: Arc<ResourceMonitor>,
}

impl std::fmt::Debug for ProjectConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectConfig")
            .field("project_id", &self.project_id)
            .field("project_root", &self.project_root)
            .field("capabilities", &self.capabilities)
            .field("services", &"<GraphqlClient>")
            .finish()
    }
}

#[derive(Debug)]
pub enum ProjectMessage {
    /// Start new steps from this checkout, or from nowhere once the project is
    /// no longer configured here: the actor then stops when running steps are
    /// done and their results delivered. Running steps keep their directory.
    Configure(Option<PathBuf>),
    RecoverReceipts,
    ChannelEvent(PhoenixMessage),
    ExecuteStep {
        execution_id: String,
        task_id: String,
        step_config: Box<StepConfig>,
        worktree: Option<PathBuf>,
    },
    CancelStep {
        step_execution_id: String,
        task_id: String,
    },
    StepFinished {
        execution_id: String,
        task_id: String,
        result: StepResult,
    },
    ProviderResolved {
        execution_id: String,
        metadata: ExecutionMetadata,
    },
    SessionBound {
        execution_id: String,
        native_session_id: String,
    },
    Shutdown,
    /// Answers when every message sent before it has been handled.
    #[cfg(test)]
    Barrier(ractor::RpcReplyPort<()>),
}

// ---------------------------------------------------------------------------
// Pure, zero-I/O project execution-tracking state machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ActiveExecution {
    pub metadata: Option<ExecutionMetadata>,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ProjectModel {
    pub active: HashMap<String, ActiveExecution>,
}

impl ProjectModel {
    pub(crate) fn find_busy_session(&self, resume_id: &str) -> Option<&str> {
        self.active.iter().find_map(|(exec_id, entry)| {
            (entry.session_id.as_deref() == Some(resume_id)).then_some(exec_id.as_str())
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProjectEvent {
    ExecutionStarted {
        execution_id: String,
        metadata: Option<ExecutionMetadata>,
        resume_id: Option<String>,
    },
    ProviderResolved {
        execution_id: String,
        metadata: ExecutionMetadata,
    },
    SessionBound {
        execution_id: String,
        native_session_id: String,
    },
    CancelRequested {
        execution_id: String,
    },
    ExecutionFinished {
        execution_id: String,
    },
    ExecutionAborted {
        execution_id: String,
    },
    ShutdownAll,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProjectEffect {
    SendCancelToExecutor {
        execution_id: String,
    },
    JournalCancellation {
        execution_id: String,
    },
    FinalizeExecution {
        execution_id: String,
        metadata: Option<ExecutionMetadata>,
    },
}

/// Pure transition function for `ProjectSupervisor` (zero I/O, exhaustive).
///
/// Owns every mutation to `ProjectModel`; callers query read-only admission
/// checks via `ProjectModel::find_busy_session`.
pub(crate) fn project_step(model: &mut ProjectModel, event: ProjectEvent) -> Vec<ProjectEffect> {
    match event {
        ProjectEvent::ExecutionStarted {
            execution_id,
            metadata,
            resume_id,
        } => {
            model.active.insert(
                execution_id,
                ActiveExecution {
                    metadata,
                    session_id: resume_id,
                },
            );
            Vec::new()
        }
        ProjectEvent::ProviderResolved {
            execution_id,
            metadata,
        } => {
            if let Some(entry) = model.active.get_mut(&execution_id) {
                entry.metadata = Some(metadata);
            }
            Vec::new()
        }
        ProjectEvent::SessionBound {
            execution_id,
            native_session_id,
        } => {
            if let Some(entry) = model.active.get_mut(&execution_id) {
                entry.session_id = Some(native_session_id);
            }
            Vec::new()
        }
        ProjectEvent::CancelRequested { execution_id } => {
            let mut fx = Vec::new();
            if model.active.contains_key(&execution_id) {
                fx.push(ProjectEffect::SendCancelToExecutor {
                    execution_id: execution_id.clone(),
                });
            }
            fx.push(ProjectEffect::JournalCancellation { execution_id });
            fx
        }
        ProjectEvent::ExecutionFinished { execution_id } => {
            let metadata = model.active.remove(&execution_id).and_then(|e| e.metadata);
            vec![ProjectEffect::FinalizeExecution {
                execution_id,
                metadata,
            }]
        }
        ProjectEvent::ExecutionAborted { execution_id } => {
            model.active.remove(&execution_id);
            Vec::new()
        }
        ProjectEvent::ShutdownAll => {
            model.active.clear();
            Vec::new()
        }
    }
}

// ---------------------------------------------------------------------------
// Thin async actor runner
// ---------------------------------------------------------------------------

pub struct ProjectState {
    model: ProjectModel,
    receipts: Receipts,
    project_id: String,
    services: Arc<GraphqlClient>,
    /// Where new steps start; `None` while the actor finishes the steps of a
    /// project that is no longer configured.
    checkout: Option<PathBuf>,
    capabilities: SharedDaemonCapabilities,
    script_worker: Arc<ScriptWorker>,
    harness_startups: Arc<HarnessStartups>,
    resources: Arc<ResourceMonitor>,
    waiting: WaitingSteps,
    running_executors: HashMap<String, ActorRef<StepExecutorMessage>>,
    script_completions: HashMap<String, Arc<ScriptCompletion>>,
    /// The only pending timer, however often recovery is requested.
    next_recovery: Option<JoinHandle<Result<(), MessagingErr<ProjectMessage>>>>,
}

pub struct ProjectSupervisor;

impl Actor for ProjectSupervisor {
    type Msg = ProjectMessage;
    type State = ProjectState;
    type Arguments = ProjectConfig;

    async fn pre_start(
        &self,
        myself: ActorRef<Self::Msg>,
        args: Self::Arguments,
    ) -> Result<Self::State, ActorProcessingErr> {
        tracing::info!(
            "ProjectSupervisor starting for project {} (root: {})",
            args.project_id,
            args.project_root.display()
        );
        let receipts = Receipts::open(args.receipt_dir)?;
        myself.cast(ProjectMessage::RecoverReceipts)?;
        Ok(ProjectState {
            model: ProjectModel::default(),
            receipts,
            project_id: args.project_id,
            services: args.services,
            checkout: Some(args.project_root),
            capabilities: args.capabilities,
            script_worker: args.script_worker,
            harness_startups: args.harness_startups,
            resources: args.resources,
            waiting: WaitingSteps::default(),
            running_executors: HashMap::new(),
            script_completions: HashMap::new(),
            next_recovery: None,
        })
    }

    async fn handle(
        &self,
        myself: ActorRef<Self::Msg>,
        message: Self::Msg,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        match message {
            ProjectMessage::Configure(root) => state.checkout = root,
            ProjectMessage::RecoverReceipts => {
                self.handle_recover_receipts(&myself, state).await?;
            }
            ProjectMessage::ChannelEvent(msg) => {
                self.handle_channel_event(msg, &myself, state).await;
            }
            ProjectMessage::ExecuteStep { execution_id, .. } if state.checkout.is_none() => {
                tracing::warn!(
                    "[project:{}] Ignoring step {execution_id}: the project is no longer configured here",
                    state.project_id
                );
            }
            ProjectMessage::ExecuteStep {
                execution_id,
                task_id,
                step_config,
                worktree,
            } => {
                state
                    .receipts
                    .receive(&execution_id, task_id, step_config, worktree)?;
                self.recover_receipt(&myself, &execution_id, state).await?;
            }
            ProjectMessage::CancelStep {
                step_execution_id,
                task_id,
            } => {
                self.handle_cancel_step(&step_execution_id, &task_id, state)
                    .await;
            }
            ProjectMessage::StepFinished {
                execution_id,
                task_id,
                result,
            } => {
                self.handle_step_finished(&execution_id, &task_id, &result, state)
                    .await;
            }
            ProjectMessage::ProviderResolved { .. } | ProjectMessage::SessionBound { .. } => {
                apply_metadata_or_session_update(state, message);
            }
            ProjectMessage::Shutdown => myself.stop(Some("shutdown requested".to_string())),
            #[cfg(test)]
            ProjectMessage::Barrier(reply) => reply.send(())?,
        }

        if state.checkout.is_none()
            && state.running_executors.is_empty()
            && !state.receipts.has_undelivered_result()?
        {
            myself.stop(Some("project no longer configured".to_string()));
        }
        Ok(())
    }

    async fn handle_supervisor_evt(
        &self,
        _myself: ActorRef<Self::Msg>,
        message: SupervisionEvent,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        match &message {
            SupervisionEvent::ActorStarted(c) => {
                tracing::info!(
                    "[project:{}] Child started: {:?}",
                    state.project_id,
                    c.get_name()
                );
            }
            SupervisionEvent::ActorTerminated(c, _, reason) => {
                tracing::warn!(
                    "[project:{}] Child terminated: {:?} ({reason:?})",
                    state.project_id,
                    c.get_name()
                );
            }
            SupervisionEvent::ActorFailed(c, err) => {
                tracing::error!(
                    "[project:{}] Child failed: {:?} ({err})",
                    state.project_id,
                    c.get_name()
                );
            }
            SupervisionEvent::ProcessGroupChanged(c) => {
                tracing::debug!(
                    "[project:{}] Process group changed: {}",
                    state.project_id,
                    c.get_group()
                );
            }
        }
        Ok(())
    }

    async fn post_stop(
        &self,
        _myself: ActorRef<Self::Msg>,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        let executors = std::mem::take(&mut state.running_executors);
        if !executors.is_empty() {
            tracing::info!(
                "[project:{}] Stopping {} running StepExecutor(s) before project shutdown",
                state.project_id,
                executors.len()
            );
        }
        let results = join_all(executors.into_iter().map(|(id, actor)| async move {
            let res = actor
                .stop_and_wait(
                    Some("project shutdown".into()),
                    Some(STEP_EXECUTOR_SHUTDOWN_TIMEOUT),
                )
                .await;
            (id, res)
        }))
        .await;
        for (execution_id, result) in results {
            if let Err(error) = result {
                tracing::error!(
                    "[project:{}] StepExecutor {execution_id} did not finish shutdown cleanly: {error:?}",
                    state.project_id
                );
            }
            project_step(
                &mut state.model,
                ProjectEvent::ExecutionAborted { execution_id },
            );
        }
        let pending_results: Vec<_> = state
            .script_completions
            .iter()
            .filter_map(|(id, c)| c.result().map(|r| (id.clone(), r)))
            .collect();
        for (execution_id, result) in pending_results {
            self.handle_step_finished(&execution_id, "shutdown", &result, state)
                .await;
        }
        state.script_completions.clear();
        project_step(&mut state.model, ProjectEvent::ShutdownAll);
        tracing::info!("ProjectSupervisor stopped for project {}", state.project_id);
        Ok(())
    }
}

fn apply_metadata_or_session_update(state: &mut ProjectState, msg: ProjectMessage) {
    let event = match msg {
        ProjectMessage::ProviderResolved {
            execution_id,
            metadata,
        } => ProjectEvent::ProviderResolved {
            execution_id,
            metadata,
        },
        ProjectMessage::SessionBound {
            execution_id,
            native_session_id,
        } => ProjectEvent::SessionBound {
            execution_id,
            native_session_id,
        },
        ProjectMessage::Configure(_)
        | ProjectMessage::RecoverReceipts
        | ProjectMessage::ChannelEvent(_)
        | ProjectMessage::ExecuteStep { .. }
        | ProjectMessage::CancelStep { .. }
        | ProjectMessage::StepFinished { .. }
        | ProjectMessage::Shutdown => return,
        #[cfg(test)]
        ProjectMessage::Barrier(_) => return,
    };
    project_step(&mut state.model, event);
}

struct LaunchStepRequest {
    execution_id: String,
    task_id: String,
    step_config: StepConfig,
    project_root: PathBuf,
    worktree: Option<PathBuf>,
}

impl LaunchStepRequest {
    fn working_dir(&self) -> &Path {
        self.worktree.as_deref().unwrap_or(&self.project_root)
    }

    async fn check(
        &self,
        request: &PlacementRequest,
        capabilities: &DaemonCapabilities,
    ) -> Result<(), UnmetPrerequisite> {
        let worktree = self.worktree.as_deref();
        prerequisites::check(
            &self.step_config,
            &self.project_root,
            worktree,
            request,
            capabilities,
        )
        .await
    }

    fn resume_id(&self) -> Option<&str> {
        match &self.step_config.session {
            Some(StepSession::Resume { resume_id }) => Some(resume_id),
            Some(StepSession::New | StepSession::Fork { .. }) | None => None,
        }
    }
}

/// What a step that may start now runs with.
struct Admission {
    capabilities: SharedDaemonCapabilities,
    metadata: Option<ExecutionMetadata>,
    reservation: Reservation,
}

fn build_executor_config(
    req: LaunchStepRequest,
    admission: Admission,
    state: &mut ProjectState,
) -> Result<StepExecutorConfig, ActorProcessingErr> {
    let script_completion = req
        .step_config
        .execution_kind
        .is_execute()
        .then(|| Arc::new(ScriptCompletion::default()));
    if let Some(completion) = &script_completion {
        state
            .script_completions
            .insert(req.execution_id.clone(), Arc::clone(completion));
    }
    let working_dir = req.working_dir().to_path_buf();
    let project_root = req.project_root.clone();
    Ok(StepExecutorConfig {
        execution_id: req.execution_id.clone(),
        task_id: req.task_id.clone(),
        step_config: req.step_config,
        project_root: req.project_root,
        worktree: req.worktree,
        capabilities: admission.capabilities,
        execution_service: state.services.clone(),
        script_worker: Arc::clone(&state.script_worker),
        harness_startups: Arc::clone(&state.harness_startups),
        script_scope: ScriptScope {
            project_id: state.project_id.clone(),
            execution_id: req.execution_id.parse()?,
            task_id: req.task_id.parse()?,
            services: Arc::clone(&state.services),
            project_root,
            working_dir,
            search_path: state.capabilities.shell_path.clone(),
        },
        script_completion,
        reservation: admission.reservation,
    })
}

impl ProjectSupervisor {
    async fn handle_recover_receipts(
        &self,
        myself: &ActorRef<ProjectMessage>,
        state: &mut ProjectState,
    ) -> Result<(), ActorProcessingErr> {
        for id in state.receipts.recovery.clone() {
            self.recover_receipt(myself, &id, state).await?;
        }

        let next = myself.send_after(RECOVERY_INTERVAL, || ProjectMessage::RecoverReceipts);
        if let Some(previous) = state.next_recovery.replace(next) {
            previous.abort();
        }
        Ok(())
    }
    async fn handle_channel_event(
        &self,
        msg: PhoenixMessage,
        myself: &ActorRef<ProjectMessage>,
        state: &mut ProjectState,
    ) {
        match classify_project_event(&msg) {
            ProjectAction::RunStep => {
                self.handle_run_step_event(&msg.payload, myself, state)
                    .await
            }
            ProjectAction::CancelStep => self.handle_cancel_step_event(&msg.payload, myself, state),
            ProjectAction::TaskEvent { event }
            | ProjectAction::WorkflowEvent { event }
            | ProjectAction::StepEvent { event } => {
                tracing::info!(
                    "[project:{}] Event {event}, payload={}",
                    state.project_id,
                    msg.payload
                );
            }
            ProjectAction::Unknown { event } => {
                tracing::debug!(
                    "[project:{}] Unknown event type: {event}, payload={}",
                    state.project_id,
                    msg.payload
                );
            }
        }
    }

    async fn handle_run_step_event(
        &self,
        raw_payload: &serde_json::Value,
        myself: &ActorRef<ProjectMessage>,
        state: &mut ProjectState,
    ) {
        if state.checkout.is_none() {
            tracing::warn!(
                "[project:{}] Ignoring run_step: the project is no longer configured here",
                state.project_id
            );
            return;
        }

        let payload = match parse_run_step_payload(raw_payload) {
            Ok(payload) => payload,
            Err(e) => {
                self.fail_run_step_payload(raw_payload, &e, state).await;
                tracing::error!(
                    "[project:{}] Failed to parse run_step payload: {e}",
                    state.project_id
                );
                return;
            }
        };
        tracing::info!(
            "[project:{}] run_step received: execution_id={}, task_id={}",
            state.project_id,
            payload.id,
            payload.task_id
        );
        if !should_dispatch_run_step(&payload) {
            tracing::warn!(
                "[project:{}] ignoring run_step for server-side finish step: execution_id={}, task_id={}",
                state.project_id,
                payload.id,
                payload.task_id
            );
            return;
        }
        log_verbose_run_step(&payload);
        let step_config = match build_step_config_from_payload(&payload) {
            Ok(config) => config,
            Err(error) => {
                self.fail_run_step_payload(raw_payload, &error, state).await;
                return;
            }
        };
        log_verbose_step_config(&payload, &step_config);
        if let Err(e) = myself.cast(ProjectMessage::ExecuteStep {
            execution_id: payload.id,
            task_id: payload.task_id,
            step_config: Box::new(step_config),
            worktree: payload.worktree.map(PathBuf::from),
        }) {
            tracing::error!(
                "[project:{}] Failed to send ExecuteStep message: {e}",
                state.project_id
            );
        }
    }

    fn handle_cancel_step_event(
        &self,
        raw_payload: &serde_json::Value,
        myself: &ActorRef<ProjectMessage>,
        state: &ProjectState,
    ) {
        match parse_cancel_step_payload(raw_payload) {
            Ok(payload) => {
                tracing::info!(
                    "[project:{}] cancel_step received: execution_id={}, task_id={}",
                    state.project_id,
                    payload.step_execution_id,
                    payload.task_id
                );
                if let Err(e) = myself.cast(ProjectMessage::CancelStep {
                    step_execution_id: payload.step_execution_id,
                    task_id: payload.task_id,
                }) {
                    tracing::error!(
                        "[project:{}] Failed to send CancelStep message: {e}",
                        state.project_id
                    );
                }
            }
            Err(e) => {
                tracing::error!(
                    "[project:{}] Failed to parse cancel_step payload: {e}",
                    state.project_id
                );
            }
        }
    }

    async fn fail_run_step_payload(
        &self,
        payload: &serde_json::Value,
        error: &str,
        state: &mut ProjectState,
    ) {
        let Some(execution_id) = payload.get("id").and_then(serde_json::Value::as_str) else {
            tracing::error!(
                "Cannot report malformed run_step failure without an execution id: {error}"
            );
            return;
        };
        let output = format!("Step dispatch validation failed: {error}");
        match state.receipts.read(execution_id) {
            Ok(None) => {
                let params =
                    UpdateExecutionStatusParams::new(ExecutionStatus::Failed).with_output(output);
                if let Err(error) = self.persist_terminal(execution_id, params, state).await {
                    tracing::error!(execution_id, %error, "Could not journal invalid dispatch");
                }
            }
            Ok(Some(_)) => {}
            Err(error) => tracing::error!(execution_id, %error, "Cannot inspect dispatch receipt"),
        }
    }

    async fn handle_execute_step(
        &self,
        myself: ActorRef<ProjectMessage>,
        req: LaunchStepRequest,
        state: &mut ProjectState,
    ) -> Result<(), ActorProcessingErr> {
        tracing::info!(
            "[project:{}] Executing step: execution_id={}, task_id={}",
            state.project_id,
            req.execution_id,
            req.task_id
        );
        if let Some(resume_id) = req.resume_id()
            && let Some(busy_execution) = state.model.find_busy_session(resume_id)
        {
            let params =
                UpdateExecutionStatusParams::new(ExecutionStatus::Failed).with_output(format!(
                    "Provider session {resume_id} is already running a turn in execution \
                     {busy_execution}; parallel steps must fork the session instead of resuming it"
                ));
            self.persist_terminal(&req.execution_id, params, state)
                .await?;
            return Ok(());
        }
        let Some(admission) = self.prepare_execution_launch(&req, state).await? else {
            return Ok(());
        };
        if !state.receipts.begin(&req.execution_id)? {
            return Ok(());
        }
        self.spawn_step_executor(myself, req, admission, state)
            .await
    }

    async fn prepare_execution_launch(
        &self,
        req: &LaunchStepRequest,
        state: &mut ProjectState,
    ) -> Result<Option<Admission>, ActorProcessingErr> {
        let is_script = req.step_config.execution_kind.is_execute();
        let request_capabilities = match state.capabilities.latest_provider_metadata().await {
            Ok(capabilities) => Arc::new(capabilities),
            Err(_) if is_script => Arc::new(DaemonCapabilities {
                resource_limits: None,
                ..(*state.capabilities).clone()
            }),
            Err(error) => {
                let params = UpdateExecutionStatusParams::new(ExecutionStatus::Failed)
                    .with_output(format!("Provider settings reload failed: {error}"));
                self.persist_terminal(&req.execution_id, params, state)
                    .await?;
                return Ok(None);
            }
        };
        let metadata = (!is_script).then(|| {
            resolved_execution_metadata(
                &req.step_config.agent_config,
                req.step_config.harness,
                &request_capabilities,
            )
        });

        let Some(requirements) = self.placement_requirements(req, state).await else {
            return Ok(None);
        };
        let request = PlacementRequest::parse(&requirements);
        if let Err(unmet) = req.check(&request, &request_capabilities).await {
            self.refuse(req, &unmet, metadata.as_ref(), state).await?;
            return Ok(None);
        }

        let limits = request_capabilities.resource_limits.as_ref();
        let reservation = match state
            .resources
            .reserve(request.resources, req.working_dir(), limits)
            .await
        {
            Ok(reservation) => reservation,
            // The pending receipt is tried again with the next recovery.
            Err(shortage) => {
                if state.waiting.wait(&req.execution_id, &shortage) {
                    let unmet = UnmetPrerequisite::Resources(shortage);
                    self.refuse(req, &unmet, metadata.as_ref(), state).await?;
                }
                return Ok(None);
            }
        };
        state.waiting.forget(&req.execution_id);

        let accepted = self.report_running(req, metadata.as_ref(), state).await?;
        Ok(accepted.then_some(Admission {
            capabilities: request_capabilities,
            metadata,
            reservation,
        }))
    }

    async fn refuse(
        &self,
        req: &LaunchStepRequest,
        unmet: &UnmetPrerequisite,
        metadata: Option<&ExecutionMetadata>,
        state: &mut ProjectState,
    ) -> std::io::Result<()> {
        tracing::warn!(
            execution_id = req.execution_id,
            %unmet,
            "Refusing a step this machine cannot run"
        );
        let result = StepResult::failed(None, unmet.to_string());
        let params = terminal_update_params(&result, metadata);
        self.persist_terminal(&req.execution_id, params, state)
            .await
    }

    /// Whether Sacrum accepted the step as running, so it may launch now.
    async fn report_running(
        &self,
        req: &LaunchStepRequest,
        metadata: Option<&ExecutionMetadata>,
        state: &mut ProjectState,
    ) -> Result<bool, ActorProcessingErr> {
        let mut running_params = UpdateExecutionStatusParams::new(ExecutionStatus::InProgress);
        if let Some(metadata) = metadata {
            running_params = attach_resolved_metadata(running_params, metadata);
        }
        if let Err(e) =
            update_status_by_wire_id(&state.services, &req.execution_id, running_params).await
        {
            if classify_delivery_error(&e) == DeliveryFailure::Rejected
                && let Some(remote_status) = self
                    .acknowledge_if_remote_terminal(&req.execution_id, state)
                    .await?
            {
                tracing::warn!(
                    execution_id = req.execution_id,
                    remote_status = remote_status.as_str(),
                    %e,
                    "Execution already terminal on Sacrum before launch; acknowledging receipt"
                );
                return Ok(false);
            }
            tracing::error!(
                "[project:{}] Failed to update execution {} to running: {e}",
                state.project_id,
                req.execution_id
            );
            return Ok(false);
        }
        Ok(true)
    }

    /// The task's enforced placement requirements, or `None` when Sacrum could
    /// not be reached and the pending receipt should be retried later.
    ///
    /// Sacrum has already admitted the task, so an answer it refuses to give
    /// (an older server lacks these fields) leaves only the local checks.
    async fn placement_requirements(
        &self,
        req: &LaunchStepRequest,
        state: &ProjectState,
    ) -> Option<Vec<String>> {
        let requirements = match req.task_id.parse().map_err(ServiceError::from) {
            Ok(task_id) => {
                state
                    .services
                    .enforced_placement_requirements(task_id)
                    .await
            }
            Err(error) => Err(error),
        };

        match requirements {
            Ok(requirements) => Some(requirements),
            Err(error) if classify_delivery_error(&error) == DeliveryFailure::Transient => {
                tracing::warn!(
                    execution_id = req.execution_id,
                    %error,
                    "Could not read placement requirements; the step will be retried"
                );
                None
            }
            Err(error) => {
                tracing::warn!(
                    execution_id = req.execution_id,
                    %error,
                    "Sacrum did not provide placement requirements; checking local prerequisites only"
                );
                Some(Vec::new())
            }
        }
    }

    async fn spawn_step_executor(
        &self,
        myself: ActorRef<ProjectMessage>,
        req: LaunchStepRequest,
        admission: Admission,
        state: &mut ProjectState,
    ) -> Result<(), ActorProcessingErr> {
        let execution_id = req.execution_id.clone();
        let resume_id = req.resume_id().map(str::to_owned);
        let metadata = admission.metadata.clone();
        let executor_config = build_executor_config(req, admission, state)?;
        match Actor::spawn_linked(
            Some(format!("step-{}-{execution_id}", state.project_id)),
            StepExecutor,
            (executor_config, myself.clone()),
            myself.get_cell(),
        )
        .await
        {
            Ok((executor_ref, _)) => {
                state
                    .running_executors
                    .insert(execution_id.clone(), executor_ref.clone());
                project_step(
                    &mut state.model,
                    ProjectEvent::ExecutionStarted {
                        execution_id: execution_id.clone(),
                        metadata,
                        resume_id,
                    },
                );
                if let Err(e) = executor_ref.cast(StepExecutorMessage::Execute) {
                    tracing::error!(
                        "[project:{}] Failed to send Execute to StepExecutor: {e}",
                        state.project_id
                    );
                    state.running_executors.remove(&execution_id);
                    state.script_completions.remove(&execution_id);
                    project_step(
                        &mut state.model,
                        ProjectEvent::ExecutionAborted {
                            execution_id: execution_id.clone(),
                        },
                    );
                    let params = UpdateExecutionStatusParams::new(ExecutionStatus::Failed)
                        .with_output(format!("Executor could not receive dispatch: {e}"));
                    self.persist_terminal(&execution_id, params, state).await?;
                }
            }
            Err(e) => {
                tracing::error!(
                    "[project:{}] Failed to spawn StepExecutor for execution {execution_id}: {e}",
                    state.project_id
                );
                state.script_completions.remove(&execution_id);
                let mut params = UpdateExecutionStatusParams::new(ExecutionStatus::Failed)
                    .with_output(format!("Failed to spawn executor: {e}"));
                if let Some(metadata) = metadata.as_ref() {
                    params = attach_resolved_metadata(params, metadata);
                }
                self.persist_terminal(&execution_id, params, state).await?;
            }
        }
        Ok(())
    }

    async fn handle_cancel_step(
        &self,
        step_execution_id: &str,
        task_id: &str,
        state: &mut ProjectState,
    ) {
        let effects = project_step(
            &mut state.model,
            ProjectEvent::CancelRequested {
                execution_id: step_execution_id.to_string(),
            },
        );
        for effect in effects {
            match effect {
                ProjectEffect::SendCancelToExecutor { execution_id } => {
                    if let Some(executor_ref) = state.running_executors.get(&execution_id).cloned()
                    {
                        tracing::info!(
                            "[project:{}] Cancelling step execution {execution_id} for task {task_id}",
                            state.project_id
                        );
                        if let Err(e) = executor_ref.cast(StepExecutorMessage::Cancel) {
                            tracing::warn!(
                                "[project:{}] Failed to send Cancel to StepExecutor: {e}",
                                state.project_id
                            );
                        }
                    }
                }
                ProjectEffect::JournalCancellation { execution_id } => {
                    let params = UpdateExecutionStatusParams::new(ExecutionStatus::Cancelled);
                    if let Err(error) = self.persist_terminal(&execution_id, params, state).await {
                        tracing::error!(execution_id, %error, "Could not journal cancellation");
                    }
                }
                ProjectEffect::FinalizeExecution { .. } => {}
            }
        }
    }

    async fn handle_step_finished(
        &self,
        execution_id: &str,
        task_id: &str,
        result: &StepResult,
        state: &mut ProjectState,
    ) {
        state.running_executors.remove(execution_id);
        state.script_completions.remove(execution_id);
        let metadata = project_step(
            &mut state.model,
            ProjectEvent::ExecutionFinished {
                execution_id: execution_id.to_string(),
            },
        )
        .into_iter()
        .find_map(|effect| match effect {
            ProjectEffect::FinalizeExecution { metadata, .. } => metadata,
            ProjectEffect::SendCancelToExecutor { .. }
            | ProjectEffect::JournalCancellation { .. } => None,
        });
        if state.receipts.recovery.contains(execution_id)
            && let Ok(Some(Receipt::Pending(params))) = state.receipts.read(execution_id)
            && params.status == ExecutionStatus::Cancelled
        {
            if let Err(error) = self.deliver(execution_id, params, state).await {
                tracing::error!(execution_id, %error, "Could not settle cancellation");
            }
            return;
        }
        let params = terminal_update_params(result, metadata.as_ref());
        tracing::info!(
            execution_id,
            task_id,
            status = params.status.as_str(),
            "Step executor finished"
        );
        if let Err(error) = self.persist_terminal(execution_id, params, state).await {
            tracing::error!(execution_id, task_id, %error, "Could not journal terminal result");
        }
    }

    async fn persist_terminal(
        &self,
        id: &str,
        params: UpdateExecutionStatusParams,
        state: &mut ProjectState,
    ) -> std::io::Result<()> {
        state.waiting.forget(id);
        if !state.receipts.record(id, &params)? {
            return Ok(());
        }
        self.deliver(id, params, state).await
    }

    async fn deliver(
        &self,
        id: &str,
        params: UpdateExecutionStatusParams,
        state: &mut ProjectState,
    ) -> std::io::Result<()> {
        if params.status == ExecutionStatus::Cancelled {
            if state.running_executors.contains_key(id) {
                return Ok(());
            }
            match self.remote_execution(id, state).await {
                // Sacrum marks an execution cancelling before it sends the
                // cancel. Reading it as active means a concurrent
                // `in_progress` update replaced that, not that it was undone.
                RemoteExecutionMatch::Cancelling | RemoteExecutionMatch::Active => {}
                RemoteExecutionMatch::Terminal(_) => return state.receipts.acknowledge(id),
                RemoteExecutionMatch::Unverified => return Ok(()),
            }
        }
        let local_status = params.status;
        let error = match update_status_by_wire_id(&state.services, id, params).await {
            Ok(()) => return state.receipts.acknowledge(id),
            Err(error) => error,
        };
        if classify_delivery_error(&error) == DeliveryFailure::Rejected
            && let Some(remote_status) = self.acknowledge_if_remote_terminal(id, state).await?
        {
            if remote_status != local_status {
                tracing::warn!(
                    execution_id = id,
                    local_status = local_status.as_str(),
                    remote_status = remote_status.as_str(),
                    %error,
                    "Rejected pending execution update conflicts with terminal remote status; acknowledging receipt"
                );
            } else {
                tracing::info!(
                    execution_id = id,
                    remote_status = remote_status.as_str(),
                    "Execution already terminal on Sacrum; acknowledging receipt"
                );
            }
            return Ok(());
        }
        tracing::warn!(execution_id = id, %error, "Terminal acknowledgment pending");
        Ok(())
    }

    async fn acknowledge_if_remote_terminal(
        &self,
        id: &str,
        state: &mut ProjectState,
    ) -> std::io::Result<Option<ExecutionStatus>> {
        let RemoteExecutionMatch::Terminal(remote_status) = self.remote_execution(id, state).await
        else {
            return Ok(None);
        };
        state.receipts.acknowledge(id)?;
        Ok(Some(remote_status))
    }

    async fn remote_execution(&self, id: &str, state: &ProjectState) -> RemoteExecutionMatch {
        let remote = match id
            .parse()
            .map_err(vertebrae_core::error::ServiceError::from)
        {
            Ok(exec_id) => match state.services.get_execution(exec_id).await {
                Ok(remote) => remote,
                Err(error) => {
                    tracing::debug!(execution_id = id, %error, "Execution reconciliation deferred");
                    return RemoteExecutionMatch::Unverified;
                }
            },
            Err(error) => {
                tracing::debug!(execution_id = id, %error, "Execution reconciliation deferred");
                return RemoteExecutionMatch::Unverified;
            }
        };
        let outcome = evaluate_remote_execution(id, remote.as_ref());
        if outcome == RemoteExecutionMatch::Unverified {
            tracing::warn!(
                execution_id = id,
                "Could not identify execution during reconciliation"
            );
        }
        outcome
    }

    async fn recover_receipt(
        &self,
        myself: &ActorRef<ProjectMessage>,
        id: &str,
        state: &mut ProjectState,
    ) -> Result<(), ActorProcessingErr> {
        match state.receipts.read(id)? {
            Some(Receipt::Received {
                task_id,
                step_config,
                worktree,
            }) => {
                let Some(project_root) = state.checkout.clone() else {
                    return Ok(());
                };
                return self
                    .handle_execute_step(
                        myself.clone(),
                        LaunchStepRequest {
                            execution_id: id.to_string(),
                            task_id,
                            step_config: *step_config,
                            project_root,
                            worktree,
                        },
                        state,
                    )
                    .await;
            }
            Some(Receipt::Pending(params)) => {
                self.deliver(id, params, state).await?;
                return Ok(());
            }
            Some(Receipt::Started) if state.receipts.recovery.contains(id) => {}
            Some(Receipt::Started | Receipt::Acknowledged) | None => return Ok(()),
        }
        self.acknowledge_if_remote_terminal(id, state).await?;
        Ok(())
    }
}

fn format_opt_schema(schema: Option<&serde_json::Value>) -> String {
    schema
        .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "<unserializable>".into()))
        .unwrap_or_else(|| "<absent>".into())
}

fn log_verbose_run_step(payload: &RunStepPayload) {
    if payload.verbose_daemon_logging {
        tracing::info!(
            target: VERBOSE_LOG_TARGET,
            execution_id = %payload.id,
            task_id = %payload.task_id,
            checkpoint = CHECKPOINT_RUN_STEP_PAYLOAD,
            output_schema_present = payload.output_schema.is_some(),
            output_schema = %format_opt_schema(payload.output_schema.as_ref()),
            agents = ?payload.agents,
            skills = ?payload.skills,
            "verbose: parsed run_step payload"
        );
    }
}

fn log_verbose_step_config(payload: &RunStepPayload, step_config: &StepConfig) {
    if !payload.verbose_daemon_logging {
        return;
    }
    tracing::info!(
        target: VERBOSE_LOG_TARGET,
        execution_id = %payload.id,
        task_id = %payload.task_id,
        checkpoint = CHECKPOINT_STEP_CONFIG_BUILT,
        json_schema_present = step_config.agent_config.json_schema.is_some(),
        json_schema = %format_opt_schema(step_config.agent_config.json_schema.as_ref()),
        model = ?step_config.agent_config.model,
        "verbose: resolved agent_config after build_step_config_from_payload"
    );
}

async fn update_status_by_wire_id(
    executions: &GraphqlClient,
    id: &str,
    params: UpdateExecutionStatusParams,
) -> vertebrae_core::ServiceResult<()> {
    executions
        .update_execution_status(id.parse()?, params)
        .await
}

// ---------------------------------------------------------------------------
// Concise pure transition tests + shared integration helpers
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod acp;
    #[cfg(unix)]
    mod checkouts;
    mod lifecycle;
    #[cfg(unix)]
    mod prerequisites;
    mod recovery;
    #[cfg(unix)]
    mod startup;
    mod support;

    use super::*;
    use crate::capabilities::DaemonCapabilities;
    use support::*;
    use vertebrae_core::{AgentConfig, ProviderId, StepHarness};

    #[test]
    fn project_step_tracks_sessions_metadata_cancel_abort_and_finish() {
        let mut model = ProjectModel::default();
        let meta = ExecutionMetadata {
            provider: ProviderId::anthropic(),
            harness: Some(StepHarness::Claude),
            model: Some("claude-sonnet-4".into()),
        };
        let start = |id: &str, m, resume: Option<&str>| ProjectEvent::ExecutionStarted {
            execution_id: id.into(),
            metadata: m,
            resume_id: resume.map(str::to_string),
        };
        assert_eq!(model.find_busy_session("sess-1"), None);
        project_step(&mut model, start("exec-1", Some(meta.clone()), None));
        project_step(
            &mut model,
            ProjectEvent::SessionBound {
                execution_id: "exec-1".into(),
                native_session_id: "sess-1".into(),
            },
        );
        assert_eq!(model.find_busy_session("sess-1"), Some("exec-1"));
        project_step(
            &mut model,
            ProjectEvent::SessionBound {
                execution_id: "missing".into(),
                native_session_id: "sess-x".into(),
            },
        );
        assert_eq!(model.find_busy_session("sess-x"), None);
        assert_eq!(
            project_step(
                &mut model,
                ProjectEvent::CancelRequested {
                    execution_id: "exec-1".into()
                }
            ),
            vec![
                ProjectEffect::SendCancelToExecutor {
                    execution_id: "exec-1".into()
                },
                ProjectEffect::JournalCancellation {
                    execution_id: "exec-1".into()
                },
            ]
        );
        assert_eq!(
            project_step(
                &mut model,
                ProjectEvent::CancelRequested {
                    execution_id: "missing".into()
                }
            ),
            vec![ProjectEffect::JournalCancellation {
                execution_id: "missing".into()
            }]
        );
        assert_eq!(
            project_step(
                &mut model,
                ProjectEvent::ExecutionFinished {
                    execution_id: "exec-1".into()
                }
            ),
            vec![ProjectEffect::FinalizeExecution {
                execution_id: "exec-1".into(),
                metadata: Some(meta)
            }]
        );
        assert_eq!(model.find_busy_session("sess-1"), None);
        project_step(&mut model, start("exec-2", None, Some("sess-2")));
        project_step(
            &mut model,
            ProjectEvent::ExecutionAborted {
                execution_id: "exec-2".into(),
            },
        );
        assert!(model.active.is_empty());
        project_step(&mut model, start("exec-3", None, Some("sess-3")));
        project_step(&mut model, ProjectEvent::ShutdownAll);
        assert!(model.active.is_empty());
    }
}
