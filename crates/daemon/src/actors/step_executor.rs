//! StepExecutor - per-attempt actor for provider inference or a Rhai transformation.
//!
//! Spawned by ProjectSupervisor upon receiving a `run_step` event from Sacrum.
//! Each StepExecutor:
//! - Consumes Sacrum's rendered config snapshot and complete typed context
//! - Selects execute before any provider resolution or harness creation
//! - Owns cancellation and joins its bounded blocking script attempt before terminal reporting
//! - Uses StepFinished for ordinary persistence and a shared receipt during supervisor shutdown
//! - Preserves inference harness events, cancellation, and settlement
//!
//! Orchestration (step ordering, parallel vs serial, retry logic) lives entirely
//! in Sacrum/Elixir -- the daemon just executes what it is told.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use vertebrae_sacrum_client::GraphqlClient;

use async_trait::async_trait;
use ractor::{Actor, ActorProcessingErr, ActorRef};
use vertebrae_core::StepHarness;

use vertebrae_core::models::{AgentConfig, ExecuteConfig, PermissionMode};
use vertebrae_core::session::{
    CompletionStatus, ControlDecision, ControlRequest, ControlRequestEnvelope, ControlResolution,
    ControlSink, EventSink, GrantScope, HarnessError, HarnessEventPayloadV1, HarnessEventV1,
    QuestionPresentation, RequestConfig, ResolutionSource, RunHandle, RunOutcome, SendTurnRequest,
    SessionCloseStatus, SessionHandle, SessionMode, SessionUsage, StartSessionRequest, StreamId,
    TurnHandle, TurnId, TurnOutcome,
};
use vertebrae_harness::runtime::interrupt_close_and_await;
use vertebrae_harness::{
    ClaudeMcpPolicy, HarnessFactoryConfig, HarnessRuntimeFactory, HarnessRuntimeInstance,
    HarnessRuntimeOptions,
};

use crate::actors::project_supervisor::{ProjectMessage, VERBOSE_LOG_TARGET};
use crate::capabilities::SharedDaemonCapabilities;
use crate::output_validator::{CompiledSchema, SchemaError, SchemaValidationError};
use crate::script_worker::{ScriptAttempt, ScriptCompletion, ScriptScope, ScriptWorker};
use crate::session_log_event_sink::SessionLogEventSink;
use crate::settings_synthesis::SyntheticSettings;
use crate::startup_gate::{HarnessStartups, StartupSlot};

/// Default model used when agent_config does not specify one.
pub const DEFAULT_MODEL: &str = "claude-sonnet-4-20250514";

pub const CHECKPOINT_CLAUDE_ARGV: &str = "claude_argv";
pub const CHECKPOINT_CLAUDE_STDERR: &str = "claude_stderr";
pub const CHECKPOINT_HARNESS_SESSION_INIT: &str = "harness_session_init";
const CANCELLED_TERMINAL_PERSISTENCE_TIMEOUT: std::time::Duration =
    std::time::Duration::from_millis(250);

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum ExecutionKind {
    LlmInference,
    StructuredInference,
    Execute(ExecuteConfig),
}

impl ExecutionKind {
    pub fn is_structured_inference(&self) -> bool {
        matches!(self, Self::StructuredInference)
    }
}

/// Session dispatch from Sacrum's `run_step` `session` field: start a new
/// provider conversation, continue the bound one, or branch a new one from
/// it. `resume_id` names the existing conversation for both resume and fork.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum StepSession {
    New,
    Resume { resume_id: String },
    Fork { resume_id: String },
}

impl StepSession {
    /// The provider-neutral harness mode for this dispatch.
    fn harness_mode(&self) -> SessionMode {
        match self {
            Self::New => SessionMode::New,
            Self::Resume { resume_id } => SessionMode::Resume(resume_id.clone().into()),
            Self::Fork { resume_id } => SessionMode::Fork(resume_id.clone().into()),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StepConfig {
    /// Explicit workflow-step harness selection. `None` preserves legacy
    /// provider config/default behavior.
    pub harness: Option<StepHarness>,
    pub prompt: Option<String>,
    pub state: Option<serde_json::Value>,
    pub questions: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    pub execution_kind: ExecutionKind,
    /// Full agent configuration (model, allowed_tools, permission_mode, etc.)
    pub agent_config: AgentConfig,
    /// Agent file paths/names to pass as --agent flags.
    pub agents: Vec<String>,
    /// Skill names to pass as --allowedTools flags.
    pub skills: Vec<String>,
    /// When true, the executor emits detailed diagnostic logs at the
    /// build/spawn/stream checkpoints. Defaults to false; toggled per-step
    /// from the Sacrum `run_step` payload.
    pub verbose_daemon_logging: bool,
    /// Present only for `llm_inference` steps dispatched with a session.
    pub session: Option<StepSession>,
}

fn structured_inference_request(
    config: &StepConfig,
    execution_id: &str,
    stream_id: StreamId,
    model: Option<String>,
) -> Result<vertebrae_core::session::StructuredInferenceRequest, String> {
    let state = config
        .state
        .clone()
        .ok_or_else(|| "Structured inference requires resolved state".to_string())?;
    if !(state.is_string() || state.is_object() || state.is_array()) {
        return Err("Structured inference state must be a string, object, or array".to_string());
    }
    let questions = config
        .questions
        .clone()
        .filter(|questions| !questions.is_empty())
        .ok_or_else(|| "Structured inference requires non-empty questions".to_string())?;
    Ok(vertebrae_core::session::StructuredInferenceRequest {
        run_id: vertebrae_core::session::RunId::new(execution_id),
        stream_id,
        state,
        model,
        questions,
    })
}

/// Metrics reported with a completed workflow step.
///
/// Harness runtimes now emit normalized events; this is the daemon's compact
/// result summary and is intentionally independent of any provider wire
/// format.
#[derive(Debug, Clone, PartialEq)]
pub struct StepMetrics {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost_usd: f64,
    pub duration_ms: i64,
}

#[derive(Debug, Clone)]
pub enum StepResult {
    Completed {
        exit_code: i32,
        metrics: Option<StepMetrics>,
        output: Option<String>,
    },
    Failed {
        exit_code: Option<i32>,
        error: String,
        schema_errors: Option<Vec<SchemaValidationError>>,
    },
}

impl StepResult {
    pub(crate) fn failed(exit_code: Option<i32>, error: impl Into<String>) -> Self {
        Self::Failed {
            exit_code,
            error: error.into(),
            schema_errors: None,
        }
    }

    pub(crate) fn failed_schema(
        error: impl Into<String>,
        schema_errors: Vec<SchemaValidationError>,
    ) -> Self {
        Self::Failed {
            exit_code: None,
            error: error.into(),
            schema_errors: Some(schema_errors),
        }
    }
}

/// Configuration for spawning a StepExecutor actor.
pub struct StepExecutorConfig {
    pub execution_id: String,
    pub task_id: String,
    pub step_config: StepConfig,
    pub project_root: PathBuf,
    /// Optional worktree path override. When set, used as current_dir instead of project_root.
    pub worktree: Option<PathBuf>,
    /// Immutable daemon-startup discovery consumed without re-probing.
    pub capabilities: SharedDaemonCapabilities,
    pub execution_service: Arc<GraphqlClient>,
    pub script_worker: Arc<ScriptWorker>,
    /// Daemon-wide provider startup state: the cold-start bound and the
    /// remembered Codex App Server endpoint.
    pub harness_startups: Arc<HarnessStartups>,
    /// Project and services every Rhai host call is scoped to.
    pub script_scope: ScriptScope,
    pub script_completion: Option<Arc<ScriptCompletion>>,
}

impl StepExecutorConfig {
    /// Returns the effective working directory: worktree if set, otherwise project_root.
    pub(crate) fn working_dir(&self) -> &Path {
        self.worktree.as_deref().unwrap_or(&self.project_root)
    }
}

impl std::fmt::Debug for StepExecutorConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StepExecutorConfig")
            .field("execution_id", &self.execution_id)
            .field("task_id", &self.task_id)
            .field("step_config", &self.step_config)
            .field("project_root", &self.project_root)
            .field("worktree", &self.worktree)
            .field("capabilities", &self.capabilities)
            .field("execution_service", &"<GraphqlClient>")
            .finish()
    }
}

pub enum StepExecutorMessage {
    Execute,
    Cancel,
    /// The startup gate let this step's provider process start.
    StartupAdmitted(StartupSlot),
    HarnessSettled(Box<Result<RunOutcome, String>>),
    ScriptSettled(StepResult),
}

/// A provider harness built and ready to start.
struct HarnessLaunch {
    instance: HarnessRuntimeInstance,
    resolved_harness: StepHarness,
    agent_config: AgentConfig,
    settings_guard: Option<SyntheticSettings>,
}

/// A launch queued at the startup gate. Aborting `admission` gives up its
/// place; a slot already granted is freed when its message is dropped.
struct AwaitingStartup {
    launch: HarnessLaunch,
    admission: tokio::task::JoinHandle<()>,
}

impl std::fmt::Debug for StepExecutorMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Execute => write!(f, "Execute"),
            Self::Cancel => write!(f, "Cancel"),
            Self::StartupAdmitted(_) => write!(f, "StartupAdmitted"),
            Self::HarnessSettled(result) => f.debug_tuple("HarnessSettled").field(result).finish(),
            Self::ScriptSettled(result) => f.debug_tuple("ScriptSettled").field(result).finish(),
        }
    }
}

#[derive(Default)]
struct HarnessUsageMetrics {
    input_tokens: u64,
    output_tokens: u64,
    cost_microusd: u64,
    turn_deltas: u64,
    session_snapshot: Option<SessionUsage>,
}

struct DaemonHarnessEventSink {
    persistence: Arc<SessionLogEventSink>,
    root_stream_id: StreamId,
    usage: Arc<std::sync::Mutex<HarnessUsageMetrics>>,
    cancel_rx: tokio::sync::watch::Receiver<bool>,
    execution_id: String,
    task_id: String,
    verbose: bool,
    /// Held while the provider process cold-starts. Dropping the sink frees
    /// it when the process never initializes.
    startup: Option<StartupSlot>,
}

#[async_trait]
impl EventSink for DaemonHarnessEventSink {
    #[expect(
        clippy::too_many_lines,
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn emit(&self, event: HarnessEventV1) -> Result<(), HarnessError> {
        if self.verbose {
            match &event.payload {
                HarnessEventPayloadV1::SessionStarted(started) => tracing::info!(
                    target: VERBOSE_LOG_TARGET,
                    execution_id = %self.execution_id,
                    task_id = %self.task_id,
                    checkpoint = CHECKPOINT_HARNESS_SESSION_INIT,
                    session_id = ?started.provider_resume_id,
                    tools = ?started.tools,
                    structured_output_advertised = started.tools.iter().any(|tool| tool == "StructuredOutput"),
                    "verbose: harness session started"
                ),
                HarnessEventPayloadV1::Warning(diagnostic)
                | HarnessEventPayloadV1::Error(diagnostic)
                    if diagnostic.code.as_deref() == Some("claude_stderr") =>
                {
                    tracing::info!(
                        target: VERBOSE_LOG_TARGET,
                        execution_id = %self.execution_id,
                        task_id = %self.task_id,
                        checkpoint = CHECKPOINT_CLAUDE_STDERR,
                        line = %diagnostic.message,
                        "verbose: Claude harness stderr"
                    );
                }
                _ => {}
            }
        }
        // The provider is up once its session starts; a terminal event ends
        // a startup that never got that far.
        if let Some(startup) = &self.startup
            && (matches!(event.payload, HarnessEventPayloadV1::SessionStarted(_))
                || event.payload.is_lifecycle_terminal())
        {
            startup.release();
        }
        // Only durable normalized events contribute to the daemon's compact
        // StepResult metrics. Terminal RunOutcome.usage is informational and
        // intentionally ignored to avoid counting the same turn twice.
        let normalized_usage = match &event.payload {
            HarnessEventPayloadV1::Usage(usage) if event.stream_id == self.root_stream_id => {
                Some((usage.turn_delta.clone(), usage.session_snapshot.clone()))
            }
            _ => None,
        };
        let mut cancel_rx = self.cancel_rx.clone();
        if *cancel_rx.borrow() {
            if event.payload.is_lifecycle_terminal() {
                return tokio::time::timeout(CANCELLED_TERMINAL_PERSISTENCE_TIMEOUT, async {
                    self.persistence.enqueue(event).await?;
                    self.persistence.flush().await
                })
                .await
                .map_err(|_| {
                    HarnessError::EventSink(
                        "daemon cancelled while persisting the terminal harness event".into(),
                    )
                })?;
            }
            return Err(HarnessError::EventSink(
                "daemon cancelled while persisting a harness event".into(),
            ));
        }
        tokio::select! {
            result = self.persistence.enqueue(event) => result?,
            _ = cancel_rx.changed() => {
                return Err(HarnessError::EventSink(
                    "daemon cancelled while persisting a harness event".into(),
                ));
            }
        }
        if let Some((turn_delta, session_snapshot)) = normalized_usage {
            let mut usage = self
                .usage
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(delta) = turn_delta {
                usage.input_tokens = usage.input_tokens.saturating_add(delta.tokens.input_tokens);
                usage.output_tokens = usage
                    .output_tokens
                    .saturating_add(delta.tokens.output_tokens);
                usage.cost_microusd = usage.cost_microusd.saturating_add(delta.cost_microusd);
                usage.turn_deltas = usage.turn_deltas.saturating_add(1);
            }
            if let Some(snapshot) = session_snapshot {
                usage.session_snapshot = Some(snapshot);
            }
        }
        Ok(())
    }

    async fn flush(&self) -> Result<(), HarnessError> {
        let mut cancel_rx = self.cancel_rx.clone();
        if *cancel_rx.borrow() {
            return tokio::time::timeout(
                CANCELLED_TERMINAL_PERSISTENCE_TIMEOUT,
                self.persistence.flush(),
            )
            .await
            .map_err(|_| {
                HarnessError::EventSink(
                    "daemon cancelled while draining terminal harness events".into(),
                )
            })?;
        }
        tokio::select! {
            result = self.persistence.flush() => result,
            _ = cancel_rx.changed() => Err(HarnessError::EventSink(
                "daemon cancelled while draining harness events".into(),
            )),
        }
    }
}

#[derive(Debug)]
struct DaemonControlSink {
    permission_mode: PermissionMode,
}

impl DaemonControlSink {
    fn from_agent_config(agent_config: &AgentConfig) -> Self {
        Self {
            permission_mode: agent_config
                .permission_mode
                .clone()
                .unwrap_or(PermissionMode::BypassPermissions),
        }
    }
}

#[async_trait]
impl ControlSink for DaemonControlSink {
    async fn request(
        &self,
        request: ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError> {
        let approval = request
            .presentation
            .as_ref()
            .and_then(|presentation| presentation.question_presentation)
            == Some(QuestionPresentation::Approval);
        if matches!(request.request, ControlRequest::UserQuestion { .. }) && !approval {
            return Err(HarnessError::Control(
                "daemon workflow runs cannot answer interactive agent questions".into(),
            ));
        }
        let decision = request.automatic_resolution.unwrap_or_else(|| {
            match (&self.permission_mode, &request.request) {
                (PermissionMode::BypassPermissions, ControlRequest::PermissionGrant(grant)) => {
                    ControlDecision::PermissionsGranted {
                        permissions: grant.permissions.clone(),
                        scope: GrantScope::Turn,
                    }
                }
                (PermissionMode::BypassPermissions, _) => ControlDecision::AllowOnce,
                _ => ControlDecision::Deny,
            }
        });
        let message = if matches!(decision, ControlDecision::Deny) {
            "denied by daemon permission mode"
        } else {
            "resolved by daemon automatic control policy"
        };
        Ok(ControlResolution {
            request_id: request.request_id,
            source: ResolutionSource::Consumer,
            decision: Some(decision),
            message: Some(message.into()),
        })
    }
}

pub struct StepExecutorState {
    execution_id: String,
    task_id: String,
    config: StepExecutorConfig,
    parent: ActorRef<ProjectMessage>,
    harness_run: Option<Arc<dyn RunHandle>>,
    harness_session: Option<Arc<dyn SessionHandle>>,
    harness_turn: Option<Arc<dyn TurnHandle>>,
    harness_outcome_handle: Option<tokio::task::JoinHandle<()>>,
    awaiting_startup: Option<AwaitingStartup>,
    harness_usage: Arc<std::sync::Mutex<HarnessUsageMetrics>>,
    harness_cancel_tx: tokio::sync::watch::Sender<bool>,
    compiled_schema: Option<Result<CompiledSchema, SchemaError>>,
    /// Owns the temp dir for this execution's `--settings` bundle; dropped on stop.
    settings_guard: Option<SyntheticSettings>,
    script_attempt: Option<ScriptAttempt>,
    terminal_reported: bool,
}

pub struct StepExecutor;

impl Actor for StepExecutor {
    type Msg = StepExecutorMessage;
    type State = StepExecutorState;
    type Arguments = (StepExecutorConfig, ActorRef<ProjectMessage>);

    async fn pre_start(
        &self,
        _myself: ActorRef<Self::Msg>,
        args: Self::Arguments,
    ) -> Result<Self::State, ActorProcessingErr> {
        let (config, parent) = args;

        tracing::info!(
            "StepExecutor starting for execution {}, task {}",
            config.execution_id,
            config.task_id
        );

        let compiled_schema =
            if matches!(config.step_config.execution_kind, ExecutionKind::Execute(_)) {
                None
            } else {
                config
                    .step_config
                    .agent_config
                    .json_schema
                    .as_ref()
                    .map(CompiledSchema::compile)
            };

        if let Some(Err(ref err)) = compiled_schema {
            tracing::error!(
                "Failed to compile output_schema for execution {}: {}",
                config.execution_id,
                err
            );
        }

        let (harness_cancel_tx, _harness_cancel_rx) = tokio::sync::watch::channel(false);
        Ok(StepExecutorState {
            execution_id: config.execution_id.clone(),
            task_id: config.task_id.clone(),
            config,
            parent,
            harness_run: None,
            harness_session: None,
            harness_turn: None,
            harness_outcome_handle: None,
            awaiting_startup: None,
            harness_usage: Arc::new(std::sync::Mutex::new(HarnessUsageMetrics::default())),
            harness_cancel_tx,
            compiled_schema,
            settings_guard: None,
            script_attempt: None,
            terminal_reported: false,
        })
    }

    async fn handle(
        &self,
        myself: ActorRef<Self::Msg>,
        message: Self::Msg,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        match message {
            StepExecutorMessage::Execute => {
                self.handle_execute(myself, state).await?;
            }
            StepExecutorMessage::Cancel => {
                self.handle_cancel(myself, state).await;
            }
            StepExecutorMessage::StartupAdmitted(slot) => {
                if let Some(awaiting) = state.awaiting_startup.take() {
                    self.launch_harness(myself, state, awaiting.launch, Some(slot))
                        .await?;
                }
            }
            StepExecutorMessage::HarnessSettled(result) => {
                self.handle_harness_settled(*result, myself, state).await;
            }
            StepExecutorMessage::ScriptSettled(result) => {
                if let Some(attempt) = state.script_attempt.take() {
                    let _ = attempt.settle().await;
                }
                self.report_script_result(result, &myself, state);
            }
        }
        Ok(())
    }

    #[expect(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn post_stop(
        &self,
        _myself: ActorRef<Self::Msg>,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        tracing::info!("StepExecutor stopping for execution {}", state.execution_id);

        if matches!(
            state.config.step_config.execution_kind,
            ExecutionKind::Execute(_)
        ) {
            let result = if let Some(attempt) = state.script_attempt.take() {
                attempt.cancel();
                attempt.settle().await
            } else {
                StepResult::failed(None, "Cancelled during executor shutdown")
            };
            if !state.terminal_reported {
                // Leave the joined result available if the parent is already stopping.
                if let Some(completion) = &state.config.script_completion {
                    completion.record(result.clone());
                }
                state.terminal_reported = true;
                let _ = state.parent.cast(ProjectMessage::StepFinished {
                    task_id: state.task_id.clone(),
                    result,
                    execution_id: state.execution_id.clone(),
                });
            }
        }

        let _ = state.harness_cancel_tx.send(true);
        if let Some(awaiting) = state.awaiting_startup.take() {
            awaiting.admission.abort();
        }
        let turn = state.harness_turn.take();
        let session = state.harness_session.take();
        let shutdown = interrupt_close_and_await(turn, session).await;
        if shutdown.interrupt_timed_out {
            tracing::error!(
                "Timed out interrupting provider turn for execution {}",
                state.execution_id
            );
        }
        if shutdown.close_timed_out {
            tracing::error!(
                "Timed out closing provider session for execution {}",
                state.execution_id
            );
        }
        if shutdown.outcome_timed_out {
            tracing::error!(
                "Timed out awaiting provider turn cleanup for execution {}",
                state.execution_id
            );
        }
        if let Some(Err(error)) = shutdown.close {
            tracing::error!(
                "Failed closing provider session for execution {}: {error}",
                state.execution_id
            );
        }
        if let Some(run) = state.harness_run.take() {
            let _ = run.cancel().await;
            if tokio::time::timeout(std::time::Duration::from_secs(10), run.await_outcome())
                .await
                .is_err()
            {
                tracing::error!(
                    "Timed out awaiting provider harness cleanup for execution {}",
                    state.execution_id
                );
            }
        }
        if let Some(handle) = state.harness_outcome_handle.take() {
            handle.abort();
        }

        // Drop the settings guard after the harness has finished cleaning up.
        state.settings_guard.take();

        Ok(())
    }
}

/// Map an output-schema validation error onto the failed `StepResult`
/// variant -- preserving structured violation entries when available.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(crate) fn step_result_for_schema_error(err: SchemaError) -> StepResult {
    let summary = err.summary();
    match err {
        SchemaError::SchemaViolation(errors) => StepResult::failed_schema(summary, errors),
        _ => StepResult::failed(None, summary),
    }
}

fn persistent_turn_result(
    turn_result: Result<TurnOutcome, HarnessError>,
    close_result: Result<vertebrae_core::session::SessionCloseOutcome, HarnessError>,
) -> Result<RunOutcome, String> {
    let turn = turn_result.map_err(|error| error.to_string())?;
    let close = close_result.map_err(|error| error.to_string())?;
    if close.status != SessionCloseStatus::Closed {
        return Err(close
            .error
            .unwrap_or_else(|| format!("Provider session closed with status {:?}", close.status)));
    }
    Ok(RunOutcome {
        status: turn.status,
        result_text: turn.result_text,
        structured_output: turn.structured_output,
        usage: turn.usage,
        metrics: turn.metrics,
        error: turn.error,
    })
}

/// Records the provider conversation a session step started or resumed, so
/// Sacrum can bind it. Without the id a later step could not resume this
/// conversation, so failing to report it fails the step.
async fn report_native_session_id(
    execution_service: &GraphqlClient,
    execution_id: &str,
    native_session_id: &str,
) -> Result<(), String> {
    let params = vertebrae_core::execution_service::UpdateExecutionStatusParams::new(
        vertebrae_core::models::ExecutionStatus::InProgress,
    )
    .with_native_session_id(native_session_id);
    let report = async {
        execution_service
            .update_execution_status(execution_id.parse()?, params)
            .await
    };
    report
        .await
        .map_err(|error| format!("Failed to report provider session id: {error}"))
}

impl StepExecutor {
    fn validate_output(
        &self,
        state: &StepExecutorState,
        structured_output: Option<&serde_json::Value>,
        output: Option<&str>,
    ) -> Result<(), SchemaError> {
        match &state.compiled_schema {
            None => Ok(()),
            Some(Err(compile_err)) => Err(compile_err.clone()),
            Some(Ok(schema)) => schema.validate_output(structured_output, output),
        }
    }

    #[expect(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn handle_execute(
        &self,
        myself: ActorRef<StepExecutorMessage>,
        state: &mut StepExecutorState,
    ) -> Result<(), ActorProcessingErr> {
        if state.script_attempt.is_some() || state.terminal_reported {
            return Ok(());
        }
        if let ExecutionKind::Execute(config) = &state.config.step_config.execution_kind {
            let actor_ref = myself.clone();
            match state.config.script_worker.admit(
                config.clone(),
                state.config.script_scope.clone(),
                move |result| {
                    let _ = actor_ref.cast(StepExecutorMessage::ScriptSettled(result));
                },
            ) {
                Ok(attempt) => state.script_attempt = Some(attempt),
                Err(error) => {
                    self.report_script_result(StepResult::failed(None, error), &myself, state)
                }
            }
            return Ok(());
        }
        if state.harness_run.is_some()
            || state.harness_session.is_some()
            || state.awaiting_startup.is_some()
        {
            tracing::warn!(
                "Execute received but harness already running for execution {}",
                state.execution_id
            );
            return Ok(());
        }

        tracing::info!(
            "Spawning provider CLI for execution {}, provider={:?}, model={:?}, working_dir={}",
            state.execution_id,
            state.config.step_config.agent_config.provider,
            state.config.step_config.agent_config.model,
            state.config.working_dir().display()
        );

        let harness = state.config.step_config.harness;
        let live_provider_settings = state.config.capabilities.provider_config_path.is_some();
        if live_provider_settings {
            match state
                .config
                .capabilities
                .for_request(harness, state.config.step_config.agent_config.clone())
                .await
            {
                Ok(capabilities) => state.config.capabilities = Arc::new(capabilities),
                Err(error) => {
                    let _ = state.parent.cast(ProjectMessage::StepFinished {
                        execution_id: state.execution_id.clone(),
                        task_id: state.task_id.clone(),
                        result: StepResult::failed(
                            None,
                            format!("Provider settings reload failed: {error}"),
                        ),
                    });
                    myself.stop(Some("provider settings reload failed".into()));
                    return Ok(());
                }
            }
        }
        let resolved = match crate::provider::resolve_provider(&state.config) {
            Ok(resolved) => resolved,
            Err(error) => {
                let _ = state.parent.cast(ProjectMessage::StepFinished {
                    execution_id: state.execution_id.clone(),
                    task_id: state.task_id.clone(),
                    result: StepResult::failed(
                        None,
                        format!("Provider resolution failed: {error}"),
                    ),
                });
                myself.stop(Some("provider resolution failed".into()));
                return Ok(());
            }
        };
        if live_provider_settings {
            let _ = state.parent.cast(ProjectMessage::ProviderResolved {
                execution_id: state.execution_id.clone(),
                metadata: crate::actors::project_supervisor::resolved_execution_metadata(
                    &state.config.step_config.agent_config,
                    harness,
                    &state.config.capabilities,
                ),
            });
        }
        let resolved_harness = resolved.harness();
        let settings_guard = if resolved_harness == StepHarness::Claude {
            match SyntheticSettings::create(&state.execution_id) {
                Ok(guard) => Some(guard),
                Err(err) => {
                    tracing::error!(
                        "Failed to synthesize daemon settings for execution {}: {}",
                        state.execution_id,
                        err
                    );
                    let _ = state.parent.cast(ProjectMessage::StepFinished {
                        execution_id: state.execution_id.clone(),
                        task_id: state.task_id.clone(),
                        result: StepResult::failed(
                            None,
                            format!("Failed to synthesize daemon settings: {err}"),
                        ),
                    });
                    myself.stop(Some("settings synthesis failed".to_string()));
                    return Ok(());
                }
            }
        } else {
            None
        };

        let mut agent_config = state.config.step_config.agent_config.clone();
        // Custom providers pick their model from their configured list.
        if resolved.builtin_provider().is_some()
            && resolved_harness == StepHarness::Claude
            && agent_config.model.is_none()
        {
            agent_config.model = Some(DEFAULT_MODEL.into());
        }
        if resolved_harness.supports_workflow_tool_overrides() {
            for skill in &state.config.step_config.skills {
                if !agent_config.allowed_tools.contains(skill) {
                    agent_config.allowed_tools.push(skill.clone());
                }
            }
            for tool in crate::settings_synthesis::SELF_TRANSITION_DENY_TOOLS {
                if !agent_config
                    .disallowed_tools
                    .iter()
                    .any(|configured| configured == tool)
                {
                    agent_config.disallowed_tools.push((*tool).into());
                }
            }
        }

        let capabilities = &state.config.capabilities;
        let snapshot = |harness, path, provider| {
            vertebrae_harness::ExecutableState::snapshot(
                path,
                capabilities
                    .harnesses
                    .get(&harness)
                    .and_then(|capability| capability.discovery_diagnostic.clone()),
                provider,
            )
        };
        let mut factory_config = HarnessFactoryConfig {
            claude: vertebrae_harness::ClaudeSettings {
                executable: snapshot(
                    StepHarness::Claude,
                    capabilities.provider_binaries.anthropic.clone(),
                    "Anthropic",
                ),
                mcp_policy: ClaudeMcpPolicy::DeclaredOnly,
                managed_plugin_root: state
                    .config
                    .capabilities
                    .claude_plugin_dir
                    .plugin_root
                    .clone(),
                settings_path: settings_guard
                    .as_ref()
                    .map(SyntheticSettings::settings_path),
                agent_paths: state
                    .config
                    .step_config
                    .agents
                    .iter()
                    .map(PathBuf::from)
                    .collect(),
                root_locator_resolver: Some(Arc::new(
                    vertebrae_harness::daemon_opaque_claude_locator,
                )),
                ..Default::default()
            },
            codex: vertebrae_harness::CodexSettings {
                executable: snapshot(
                    StepHarness::Codex,
                    capabilities.provider_binaries.openai.clone(),
                    "OpenAI",
                ),
                endpoints: Arc::clone(&state.config.harness_startups.codex_endpoints),
            },
            search_path: Some(state.config.capabilities.shell_path.clone().into()),
            installed_skills_roots: state.config.capabilities.installed_skills_roots.clone(),
            default_permission_mode: Some(PermissionMode::BypassPermissions),
            ..HarnessFactoryConfig::default()
        };
        state
            .config
            .capabilities
            .configure_provider_harnesses(&mut factory_config);
        let request_config = RequestConfig {
            read_only: false,
            working_directory: resolved_harness
                .uses_local_process()
                .then(|| state.config.working_dir().to_path_buf()),
            model: agent_config.model.clone(),
            reasoning_effort: agent_config.reasoning_effort.clone(),
            speed_tier: agent_config.speed_tier,
            personality: agent_config.personality.clone(),
            verbosity: agent_config.verbosity,
            output_schema: agent_config.json_schema.clone(),
            developer_instructions: None,
            environment: if !resolved_harness.uses_local_process() {
                Default::default()
            } else {
                std::iter::once(("PATH".into(), state.config.capabilities.shell_path.clone()))
                    .collect()
            },
        };
        let instance = match HarnessRuntimeFactory::new(factory_config)
            .create_for_harness_async(
                harness,
                HarnessRuntimeOptions {
                    agent_config: agent_config.clone(),
                    request_config,
                },
            )
            .await
        {
            Ok(instance) => instance,
            Err(error) => {
                let _ = state.parent.cast(ProjectMessage::StepFinished {
                    execution_id: state.execution_id.clone(),
                    task_id: state.task_id.clone(),
                    result: StepResult::failed(
                        None,
                        format!("Provider resolution failed: {error}"),
                    ),
                });
                myself.stop(Some("provider resolution failed".into()));
                return Ok(());
            }
        };
        let launch = HarnessLaunch {
            instance,
            resolved_harness,
            agent_config,
            settings_guard,
        };
        // Only Claude cold-starts a process per step; Codex steps attach to
        // the shared App Server. The wait runs off the mailbox so a queued
        // step still hears Cancel.
        if resolved_harness == StepHarness::Claude {
            let startups = Arc::clone(&state.config.harness_startups);
            let actor_ref = myself.clone();
            state.awaiting_startup = Some(AwaitingStartup {
                launch,
                admission: tokio::spawn(async move {
                    let slot = startups.gate.admit().await;
                    let _ = actor_ref.cast(StepExecutorMessage::StartupAdmitted(slot));
                }),
            });
            return Ok(());
        }
        self.launch_harness(myself, state, launch, None).await
    }

    #[expect(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn launch_harness(
        &self,
        myself: ActorRef<StepExecutorMessage>,
        state: &mut StepExecutorState,
        launch: HarnessLaunch,
        startup: Option<StartupSlot>,
    ) -> Result<(), ActorProcessingErr> {
        let HarnessLaunch {
            instance,
            resolved_harness,
            agent_config,
            settings_guard,
        } = launch;
        let stream_id = vertebrae_core::session::StreamId::new(state.execution_id.clone());
        let request_config = instance.request_config;
        if state.config.step_config.verbose_daemon_logging {
            tracing::info!(
                target: VERBOSE_LOG_TARGET,
                execution_id = %state.execution_id,
                task_id = %state.task_id,
                checkpoint = CHECKPOINT_CLAUDE_ARGV,
                provider = %instance.provider,
                "verbose: built provider harness through the shared runtime factory",
            );
        }

        let event_sink: Arc<dyn EventSink> = Arc::new(DaemonHarnessEventSink {
            persistence: Arc::new(SessionLogEventSink::new(
                &state.execution_id,
                state.config.execution_service.clone(),
            )),
            root_stream_id: stream_id.clone(),
            usage: Arc::clone(&state.harness_usage),
            cancel_rx: state.harness_cancel_tx.subscribe(),
            execution_id: state.execution_id.clone(),
            task_id: state.task_id.clone(),
            verbose: state.config.step_config.verbose_daemon_logging,
            startup,
        });
        let control_sink: Arc<dyn ControlSink> =
            Arc::new(DaemonControlSink::from_agent_config(&agent_config));
        let prompt = state
            .config
            .step_config
            .prompt
            .clone()
            .unwrap_or_else(|| "Execute step".to_string());
        let actor_ref = myself.clone();
        let step_session = state.config.step_config.session.clone();
        if !resolved_harness.supports_workflow_sessions() && step_session.is_some() {
            let _ = state.parent.cast(ProjectMessage::StepFinished {
                execution_id: state.execution_id.clone(),
                task_id: state.task_id.clone(),
                result: StepResult::failed(
                    None,
                    format!(
                        "The {resolved_harness} harness does not support workflow session routing"
                    ),
                ),
            });
            myself.stop(Some("unsupported harness session".into()));
            return Ok(());
        }
        // Codex always runs a single-turn session; any harness runs one when
        // the step names a session to start, resume or fork.
        if resolved_harness == StepHarness::Codex || step_session.is_some() {
            let session = match instance
                .runtime
                .start_session(
                    StartSessionRequest {
                        session_id: vertebrae_core::session::SessionId::new(
                            state.execution_id.clone(),
                        ),
                        stream_id,
                        mode: step_session
                            .as_ref()
                            .map_or(SessionMode::New, StepSession::harness_mode),
                        config: request_config.clone(),
                    },
                    event_sink,
                    control_sink,
                )
                .await
            {
                Ok(session) => session,
                Err(error) => {
                    let _ = state.parent.cast(ProjectMessage::StepFinished {
                        execution_id: state.execution_id.clone(),
                        task_id: state.task_id.clone(),
                        result: StepResult::failed(
                            None,
                            format!("Failed to start harness session: {error}"),
                        ),
                    });
                    myself.stop(Some("harness session start failed".into()));
                    return Ok(());
                }
            };
            // A new conversation exists once its session starts: bind it in
            // the supervisor's busy-session guard, then report it before the
            // turn so Sacrum knows it before completion. A resumed or forked
            // id is reported only after its turn succeeds, because Claude
            // confirms a resume or fork source only when the turn runs.
            if step_session == Some(StepSession::New)
                && let Some(native_session_id) = session.provider_resume_id()
            {
                let native_session_id = native_session_id.as_str().to_string();
                let _ = state.parent.cast(ProjectMessage::SessionBound {
                    execution_id: state.execution_id.clone(),
                    native_session_id: native_session_id.clone(),
                });
                let bound = report_native_session_id(
                    state.config.execution_service.as_ref(),
                    &state.execution_id,
                    &native_session_id,
                )
                .await;
                if let Err(error) = bound {
                    let _ = session.close().await;
                    let _ = state.parent.cast(ProjectMessage::StepFinished {
                        execution_id: state.execution_id.clone(),
                        task_id: state.task_id.clone(),
                        result: StepResult::failed(None, error),
                    });
                    myself.stop(Some("native session id report failed".into()));
                    return Ok(());
                }
            }
            let turn = match session
                .send(SendTurnRequest {
                    turn_id: TurnId::new(format!("{}:turn", state.execution_id)),
                    content: prompt,
                    output_schema: request_config.output_schema.clone(),
                    settings: Default::default(),
                })
                .await
            {
                Ok(turn) => turn,
                Err(error) => {
                    let _ = session.close().await;
                    let _ = state.parent.cast(ProjectMessage::StepFinished {
                        execution_id: state.execution_id.clone(),
                        task_id: state.task_id.clone(),
                        result: StepResult::failed(
                            None,
                            format!("Failed to start harness turn: {error}"),
                        ),
                    });
                    myself.stop(Some("harness turn start failed".into()));
                    return Ok(());
                }
            };
            state.settings_guard = settings_guard;
            state.harness_session = Some(Arc::clone(&session));
            state.harness_turn = Some(Arc::clone(&turn));
            let resumed_report = matches!(
                step_session,
                Some(StepSession::Resume { .. } | StepSession::Fork { .. })
            )
            .then(|| {
                (
                    Arc::clone(&state.config.execution_service),
                    state.execution_id.clone(),
                )
            });
            state.harness_outcome_handle = Some(tokio::spawn(async move {
                let turn_result = turn.await_outcome().await;
                let close_result = session.close().await;
                let mut result = persistent_turn_result(turn_result, close_result);
                if let Some((execution_service, execution_id)) = resumed_report
                    && result
                        .as_ref()
                        .is_ok_and(|outcome| outcome.status == CompletionStatus::Completed)
                {
                    let reported = match session.provider_resume_id() {
                        Some(native_session_id) => {
                            report_native_session_id(
                                execution_service.as_ref(),
                                &execution_id,
                                native_session_id.as_str(),
                            )
                            .await
                        }
                        None => Err("Harness did not report a provider session id".to_string()),
                    };
                    if let Err(error) = reported {
                        result = Err(error);
                    }
                }
                let _ = actor_ref.cast(StepExecutorMessage::HarnessSettled(Box::new(result)));
            }));
            return Ok(());
        }

        let run_request = if state
            .config
            .step_config
            .execution_kind
            .is_structured_inference()
        {
            let request = match structured_inference_request(
                &state.config.step_config,
                &state.execution_id,
                stream_id,
                agent_config.model.clone(),
            ) {
                Ok(request) => request,
                Err(error) => {
                    let _ = state.parent.cast(ProjectMessage::StepFinished {
                        execution_id: state.execution_id.clone(),
                        task_id: state.task_id.clone(),
                        result: StepResult::failed(None, error),
                    });
                    myself.stop(Some("invalid structured inference payload".into()));
                    return Ok(());
                }
            };
            let capabilities = instance.runtime.capabilities().await;
            match capabilities {
                Ok(capabilities) if capabilities.structured_inference => {
                    instance
                        .runtime
                        .run_structured_inference(request, event_sink)
                        .await
                }
                Ok(_) => Err(HarnessError::Unsupported(
                    "provider harness does not support structured inference".into(),
                )),
                Err(error) => Err(error),
            }
        } else {
            instance
                .runtime
                .run_once(
                    vertebrae_core::session::RunRequest {
                        run_id: vertebrae_core::session::RunId::new(state.execution_id.clone()),
                        stream_id,
                        prompt,
                        config: request_config,
                    },
                    event_sink,
                    control_sink,
                )
                .await
        };
        let run = match run_request {
            Ok(run) => run,
            Err(error) => {
                let _ = state.parent.cast(ProjectMessage::StepFinished {
                    execution_id: state.execution_id.clone(),
                    task_id: state.task_id.clone(),
                    result: StepResult::failed(None, format!("Failed to start harness: {error}")),
                });
                myself.stop(Some("harness start failed".into()));
                return Ok(());
            }
        };
        state.settings_guard = settings_guard;
        state.harness_run = Some(Arc::clone(&run));
        state.harness_outcome_handle = Some(tokio::spawn(async move {
            let result = run.await_outcome().await.map_err(|error| error.to_string());
            let _ = actor_ref.cast(StepExecutorMessage::HarnessSettled(Box::new(result)));
        }));
        Ok(())
    }

    async fn handle_cancel(
        &self,
        myself: ActorRef<StepExecutorMessage>,
        state: &mut StepExecutorState,
    ) {
        tracing::info!("Cancel requested for execution {}", state.execution_id);

        if matches!(
            state.config.step_config.execution_kind,
            ExecutionKind::Execute(_)
        ) {
            if let Some(attempt) = &state.script_attempt {
                attempt.cancel();
            } else {
                self.report_script_result(StepResult::failed(None, "Cancelled"), &myself, state);
            }
            return;
        }

        // Nothing was spawned yet: leave the queue and report below.
        if let Some(awaiting) = state.awaiting_startup.take() {
            awaiting.admission.abort();
        }

        if let Some(turn) = state.harness_turn.as_ref() {
            if let Err(error) = turn.interrupt().await {
                tracing::warn!(
                    "Failed to interrupt provider turn for execution {}: {}",
                    state.execution_id,
                    error
                );
            }
            let _ = state.harness_cancel_tx.send(true);
            return;
        }

        if let Some(run) = state.harness_run.as_ref() {
            match run.cancel().await {
                Ok(()) => {
                    // Interrupt persistence waits, but leave terminal status
                    // ownership to the harness RunOutcome.
                    let _ = state.harness_cancel_tx.send(true);
                }
                Err(error) => {
                    tracing::warn!(
                        "Failed to cancel provider harness for execution {}: {}",
                        state.execution_id,
                        error
                    );
                }
            }
            // HarnessSettled is the single terminal boundary. The runtime
            // reaps the process and settles controls before publishing it.
            return;
        }

        let _ = state.parent.cast(ProjectMessage::StepFinished {
            execution_id: state.execution_id.clone(),
            task_id: state.task_id.clone(),
            result: StepResult::failed(None, "Cancelled"),
        });

        myself.stop(Some("cancelled".to_string()));
    }

    #[expect(
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn handle_harness_settled(
        &self,
        result: Result<RunOutcome, String>,
        myself: ActorRef<StepExecutorMessage>,
        state: &mut StepExecutorState,
    ) {
        state.harness_run.take();
        state.harness_session.take();
        state.harness_turn.take();
        state.harness_outcome_handle.take();

        let step_result = match result {
            Err(error) => StepResult::failed(None, error),
            Ok(outcome) => match outcome.status {
                CompletionStatus::Completed => {
                    let validation = if state
                        .config
                        .step_config
                        .execution_kind
                        .is_structured_inference()
                    {
                        Ok(())
                    } else {
                        self.validate_output(
                            state,
                            outcome.structured_output.as_ref(),
                            outcome.result_text.as_deref(),
                        )
                    };
                    match validation {
                        Err(error) => step_result_for_schema_error(error),
                        Ok(()) => {
                            let usage = state
                                .harness_usage
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            let normalized = if usage.turn_deltas > 0 {
                                Some((usage.input_tokens, usage.output_tokens, usage.cost_microusd))
                            } else {
                                usage.session_snapshot.as_ref().map(|snapshot| {
                                    (
                                        snapshot.tokens.input_tokens,
                                        snapshot.tokens.output_tokens,
                                        snapshot.cost_microusd,
                                    )
                                })
                            };
                            let metrics = normalized.map(|(input, output, cost)| StepMetrics {
                                input_tokens: i64::try_from(input).unwrap_or(i64::MAX),
                                output_tokens: i64::try_from(output).unwrap_or(i64::MAX),
                                cost_usd: outcome
                                    .metrics
                                    .total_cost_usd
                                    .unwrap_or(cost as f64 / 1_000_000.0),
                                duration_ms: outcome
                                    .metrics
                                    .duration_ms
                                    .map(|value| i64::try_from(value).unwrap_or(i64::MAX))
                                    .unwrap_or_default(),
                            });
                            drop(usage);
                            let output = outcome
                                .structured_output
                                .as_ref()
                                .and_then(|value| serde_json::to_string_pretty(value).ok())
                                .or(outcome.result_text);
                            StepResult::Completed {
                                exit_code: 0,
                                metrics,
                                output,
                            }
                        }
                    }
                }
                CompletionStatus::Cancelled => StepResult::failed(None, "Cancelled"),
                CompletionStatus::Interrupted => StepResult::failed(None, "Interrupted"),
                CompletionStatus::Failed => StepResult::failed(
                    None,
                    outcome
                        .error
                        .or(outcome.result_text)
                        .unwrap_or_else(|| "Claude harness failed".into()),
                ),
            },
        };

        let _ = state.parent.cast(ProjectMessage::StepFinished {
            execution_id: state.execution_id.clone(),
            task_id: state.task_id.clone(),
            result: step_result,
        });
        myself.stop(Some("harness settled".into()));
    }

    fn report_script_result(
        &self,
        result: StepResult,
        myself: &ActorRef<StepExecutorMessage>,
        state: &mut StepExecutorState,
    ) {
        if state.terminal_reported {
            return;
        }
        state.terminal_reported = true;
        if let Some(completion) = &state.config.script_completion {
            completion.record(result.clone());
        }
        let _ = state.parent.cast(ProjectMessage::StepFinished {
            execution_id: state.execution_id.clone(),
            task_id: state.task_id.clone(),
            result,
        });
        myself.stop(Some("script settled".into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vertebrae_core::session::{ControlPresentation, ControlRequestId, UserQuestion};

    #[tokio::test]
    async fn workflow_permission_questions_follow_the_step_permission_mode() {
        let modes = [
            None,
            Some(PermissionMode::BypassPermissions),
            Some(PermissionMode::Default),
            Some(PermissionMode::Plan),
        ];
        let presentations = [
            None,
            Some(QuestionPresentation::Approval),
            Some(QuestionPresentation::FixedChoice),
        ];

        for mode in modes {
            for presentation in presentations {
                let agent_config = AgentConfig {
                    permission_mode: mode.clone(),
                    ..AgentConfig::default()
                };
                let sink = DaemonControlSink::from_agent_config(&agent_config);
                let request = ControlRequestEnvelope {
                    request_id: ControlRequestId::new("permission"),
                    session_id: None,
                    turn_id: None,
                    thread_id: None,
                    is_root: Some(true),
                    request: ControlRequest::UserQuestion {
                        questions: vec![UserQuestion {
                            id: "permission".into(),
                            prompt: "MCP Tool StructuredOutput".into(),
                            header: None,
                            options: Vec::new(),
                            multiple: false,
                            free_form: false,
                        }],
                    },
                    presentation: presentation.map(|presentation| ControlPresentation {
                        question_presentation: Some(presentation),
                        ..ControlPresentation::default()
                    }),
                    timeout_ms: None,
                    automatic_resolution: None,
                };

                let decision = sink
                    .request(request)
                    .await
                    .ok()
                    .and_then(|resolution| resolution.decision);
                let bypass = matches!(mode, None | Some(PermissionMode::BypassPermissions));
                let expected = match presentation {
                    Some(QuestionPresentation::Approval) if bypass => {
                        Some(ControlDecision::AllowOnce)
                    }
                    Some(QuestionPresentation::Approval) => Some(ControlDecision::Deny),
                    _ => None,
                };

                assert_eq!(decision, expected, "{mode:?} {presentation:?}");
            }
        }
    }

    #[test]
    fn structured_inference_request_rejects_missing_state_or_questions() {
        let base = StepConfig {
            harness: None,
            prompt: None,
            state: None,
            questions: None,
            execution_kind: ExecutionKind::StructuredInference,
            agent_config: AgentConfig::default(),
            agents: Vec::new(),
            skills: Vec::new(),
            verbose_daemon_logging: false,
            session: None,
        };
        assert!(
            structured_inference_request(&base, "exec", StreamId::new("stream"), None)
                .unwrap_err()
                .contains("resolved state")
        );

        let base = StepConfig {
            state: Some(serde_json::json!({"title": "resolved"})),
            questions: Some(Default::default()),
            ..base
        };
        assert!(
            structured_inference_request(&base, "exec", StreamId::new("stream"), None)
                .unwrap_err()
                .contains("non-empty questions")
        );
    }

    #[test]
    fn persistent_turn_result_maps_turn_and_requires_clean_session_close() {
        let result = persistent_turn_result(
            Ok(TurnOutcome {
                status: CompletionStatus::Failed,
                result_text: Some("turn output".into()),
                structured_output: None,
                usage: None,
                metrics: Default::default(),
                error: Some("turn failed".into()),
            }),
            Ok(vertebrae_core::session::SessionCloseOutcome {
                status: SessionCloseStatus::Closed,
                error: None,
            }),
        )
        .expect("a cleanly closed session should map its turn outcome");
        assert_eq!(result.status, CompletionStatus::Failed);
        assert_eq!(result.result_text.as_deref(), Some("turn output"));
        assert_eq!(result.error.as_deref(), Some("turn failed"));

        let error = persistent_turn_result(
            Ok(TurnOutcome {
                status: CompletionStatus::Completed,
                result_text: Some("output".into()),
                structured_output: None,
                usage: None,
                metrics: Default::default(),
                error: None,
            }),
            Ok(vertebrae_core::session::SessionCloseOutcome {
                status: SessionCloseStatus::ProcessLost,
                error: Some("transport lost".into()),
            }),
        )
        .expect_err("a lost session must fail the daemon execution");
        assert_eq!(error, "transport lost");
    }
}
