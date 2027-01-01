//! StepExecutor - per-attempt actor for provider inference or a Rhai transformation.
//!
//! Pure, zero-I/O lifecycle state machine (`step_transition`) driven by a thin
//! `ractor::Actor` runner that owns the live I/O handles.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ractor::{Actor, ActorProcessingErr, ActorRef};
use vertebrae_core::StepHarness;
use vertebrae_core::models::{AgentConfig, ExecuteConfig, PermissionMode};
use vertebrae_core::session::{
    CompletionStatus, ControlSink, EventSink, HarnessError, RunHandle, RunOutcome, SendTurnRequest,
    SessionHandle, SessionMode, StartSessionRequest, StreamId, TurnHandle, TurnId,
};
use vertebrae_harness::runtime::interrupt_close_and_await;
use vertebrae_harness::{HarnessRuntimeFactory, HarnessRuntimeInstance, HarnessRuntimeOptions};
use vertebrae_sacrum_client::GraphqlClient;

use crate::actors::project_supervisor::{ProjectMessage, VERBOSE_LOG_TARGET};
use crate::capabilities::SharedDaemonCapabilities;
pub(crate) use crate::harness_sinks::step_result_for_schema_error;
use crate::harness_sinks::{
    DaemonControlSink, DaemonHarnessEventSink, HarnessUsageMetrics, build_factory_config,
    build_request_config, persistent_turn_result, prepare_agent_config, report_native_session_id,
    settle_harness_outcome, structured_inference_request,
};
use crate::output_validator::{CompiledSchema, SchemaError, SchemaValidationError};
use crate::resources::Reservation;
use crate::script_worker::{ScriptAttempt, ScriptCompletion, ScriptScope, ScriptWorker};
use crate::session_log_event_sink::SessionLogEventSink;
use crate::settings_synthesis::SyntheticSettings;
use crate::startup_gate::{HarnessStartups, StartupSlot};

pub const DEFAULT_MODEL: &str = "claude-sonnet-4-20250514";
pub const CHECKPOINT_CLAUDE_ARGV: &str = "claude_argv";
pub const CHECKPOINT_CLAUDE_STDERR: &str = "claude_stderr";
pub const CHECKPOINT_HARNESS_SESSION_INIT: &str = "harness_session_init";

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

    pub fn is_execute(&self) -> bool {
        matches!(self, Self::Execute(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum StepSession {
    New,
    Resume { resume_id: String },
    Fork { resume_id: String },
}

impl StepSession {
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
    pub harness: Option<StepHarness>,
    pub prompt: Option<String>,
    pub state: Option<serde_json::Value>,
    pub questions: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    pub execution_kind: ExecutionKind,
    pub agent_config: AgentConfig,
    pub agents: Vec<String>,
    pub skills: Vec<String>,
    pub verbose_daemon_logging: bool,
    pub session: Option<StepSession>,
}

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

pub struct StepExecutorConfig {
    pub execution_id: String,
    pub task_id: String,
    pub step_config: StepConfig,
    pub project_root: PathBuf,
    pub worktree: Option<PathBuf>,
    pub capabilities: SharedDaemonCapabilities,
    pub execution_service: Arc<GraphqlClient>,
    pub script_worker: Arc<ScriptWorker>,
    pub harness_startups: Arc<HarnessStartups>,
    pub script_scope: ScriptScope,
    pub script_completion: Option<Arc<ScriptCompletion>>,
    /// Held until this actor has stopped, and its processes with it.
    pub reservation: Reservation,
}

impl StepExecutorConfig {
    pub(crate) fn working_dir(&self) -> &Path {
        self.worktree.as_deref().unwrap_or(&self.project_root)
    }
}

impl std::fmt::Debug for StepExecutorConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StepExecutorConfig")
            .field("execution_id", &self.execution_id)
            .field("task_id", &self.task_id)
            .finish_non_exhaustive()
    }
}

pub enum StepExecutorMessage {
    Execute,
    Cancel,
    StartupAdmitted(StartupSlot),
    HarnessSettled(Box<Result<RunOutcome, String>>),
    ScriptSettled(StepResult),
}

impl std::fmt::Debug for StepExecutorMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Execute => f.write_str("Execute"),
            Self::Cancel => f.write_str("Cancel"),
            Self::StartupAdmitted(_) => f.write_str("StartupAdmitted"),
            Self::HarnessSettled(r) => f.debug_tuple("HarnessSettled").field(r).finish(),
            Self::ScriptSettled(r) => f.debug_tuple("ScriptSettled").field(r).finish(),
        }
    }
}

// ---------------------------------------------------------------------------
// Pure, zero-I/O step lifecycle state machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepPhase {
    Idle,
    RunningScript,
    CancellingScript,
    AwaitingStartup,
    RunningHarness,
    CancellingHarness,
    Terminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepEvent {
    Execute { is_script: bool },
    ScriptStarted,
    StartupQueued,
    StartupAdmitted,
    HarnessStarted,
    LaunchFailed,
    Cancel,
    ScriptSettled,
    HarnessSettled,
    Shutdown { is_script: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepEffect {
    StartScript,
    StartHarness,
    LaunchAdmittedHarness,
    AbortStartupAdmission,
    CancelScript,
    CancelAndSettleScript,
    InterruptHarness,
    CleanupHarness,
    ReportCancelled(&'static str, Option<&'static str>),
    ReportScriptSettled,
    ReportHarnessSettled,
}

/// Pure transition function for `StepExecutor` (zero I/O, exhaustive).
///
/// Owns every `StepPhase` transition; the async runner never mutates `phase`
/// directly and instead feeds follow-up launch outcomes back into `step_transition`.
pub(crate) fn step_transition(phase: StepPhase, event: StepEvent) -> (StepPhase, Vec<StepEffect>) {
    match event {
        StepEvent::Execute { is_script } if phase == StepPhase::Idle => {
            let fx = if is_script {
                StepEffect::StartScript
            } else {
                StepEffect::StartHarness
            };
            (phase, vec![fx])
        }
        StepEvent::ScriptStarted if phase == StepPhase::Idle => {
            (StepPhase::RunningScript, Vec::new())
        }
        StepEvent::StartupQueued if phase == StepPhase::Idle => {
            (StepPhase::AwaitingStartup, Vec::new())
        }
        StepEvent::StartupAdmitted if phase == StepPhase::AwaitingStartup => {
            (phase, vec![StepEffect::LaunchAdmittedHarness])
        }
        StepEvent::HarnessStarted
            if matches!(phase, StepPhase::Idle | StepPhase::AwaitingStartup) =>
        {
            (StepPhase::RunningHarness, Vec::new())
        }
        StepEvent::LaunchFailed
            if matches!(phase, StepPhase::Idle | StepPhase::AwaitingStartup) =>
        {
            (StepPhase::Terminal, Vec::new())
        }
        StepEvent::Cancel => step_cancel(phase),
        StepEvent::ScriptSettled
            if matches!(
                phase,
                StepPhase::RunningScript | StepPhase::CancellingScript
            ) =>
        {
            (StepPhase::Terminal, vec![StepEffect::ReportScriptSettled])
        }
        StepEvent::HarnessSettled
            if matches!(
                phase,
                StepPhase::RunningHarness | StepPhase::CancellingHarness
            ) =>
        {
            (StepPhase::Terminal, vec![StepEffect::ReportHarnessSettled])
        }
        StepEvent::Shutdown { is_script } => step_shutdown(phase, is_script),
        StepEvent::Execute { .. }
        | StepEvent::ScriptStarted
        | StepEvent::StartupQueued
        | StepEvent::StartupAdmitted
        | StepEvent::HarnessStarted
        | StepEvent::LaunchFailed
        | StepEvent::ScriptSettled
        | StepEvent::HarnessSettled => (phase, Vec::new()),
    }
}

fn step_cancel(phase: StepPhase) -> (StepPhase, Vec<StepEffect>) {
    match phase {
        StepPhase::Idle => (
            StepPhase::Terminal,
            vec![StepEffect::ReportCancelled("Cancelled", Some("cancelled"))],
        ),
        StepPhase::RunningScript => (StepPhase::CancellingScript, vec![StepEffect::CancelScript]),
        StepPhase::AwaitingStartup => (
            StepPhase::Terminal,
            vec![
                StepEffect::AbortStartupAdmission,
                StepEffect::ReportCancelled("Cancelled", Some("cancelled")),
            ],
        ),
        StepPhase::RunningHarness => (
            StepPhase::CancellingHarness,
            vec![StepEffect::InterruptHarness],
        ),
        StepPhase::CancellingScript | StepPhase::CancellingHarness | StepPhase::Terminal => {
            (phase, Vec::new())
        }
    }
}

fn step_shutdown(phase: StepPhase, is_script: bool) -> (StepPhase, Vec<StepEffect>) {
    match phase {
        StepPhase::Idle if is_script => (
            StepPhase::Terminal,
            vec![StepEffect::ReportCancelled(
                "Cancelled during executor shutdown",
                None,
            )],
        ),
        StepPhase::RunningScript | StepPhase::CancellingScript => {
            (StepPhase::Terminal, vec![StepEffect::CancelAndSettleScript])
        }
        StepPhase::AwaitingStartup | StepPhase::RunningHarness | StepPhase::CancellingHarness => {
            (StepPhase::Terminal, vec![StepEffect::CleanupHarness])
        }
        StepPhase::Idle | StepPhase::Terminal => (phase, Vec::new()),
    }
}

// ---------------------------------------------------------------------------
// Thin async actor runner
// ---------------------------------------------------------------------------

type LaunchErr = (&'static str, String);

struct HarnessLaunch {
    instance: HarnessRuntimeInstance,
    resolved_harness: StepHarness,
    agent_config: AgentConfig,
    settings_guard: Option<SyntheticSettings>,
}

enum ActiveWork {
    None,
    Script(ScriptAttempt),
    AwaitingStartup {
        launch: Box<HarnessLaunch>,
        admission: tokio::task::JoinHandle<()>,
    },
    Session {
        session: Arc<dyn SessionHandle>,
        turn: Arc<dyn TurnHandle>,
        outcome_handle: tokio::task::JoinHandle<()>,
        _settings_guard: Option<SyntheticSettings>,
    },
    OneShot {
        run: Arc<dyn RunHandle>,
        outcome_handle: tokio::task::JoinHandle<()>,
        _settings_guard: Option<SyntheticSettings>,
    },
}

#[derive(Default)]
struct EffectInputs {
    slot: Option<StartupSlot>,
    script_res: Option<StepResult>,
    harness_res: Option<Result<RunOutcome, String>>,
}

pub struct StepExecutorState {
    phase: StepPhase,
    execution_id: String,
    task_id: String,
    config: StepExecutorConfig,
    parent: ActorRef<ProjectMessage>,
    active: ActiveWork,
    harness_usage: Arc<std::sync::Mutex<HarnessUsageMetrics>>,
    harness_cancel_tx: tokio::sync::watch::Sender<bool>,
    compiled_schema: Option<Result<CompiledSchema, SchemaError>>,
}

pub struct StepExecutor;

impl Actor for StepExecutor {
    type Msg = StepExecutorMessage;
    type State = StepExecutorState;
    type Arguments = (StepExecutorConfig, ActorRef<ProjectMessage>);

    async fn pre_start(
        &self,
        _myself: ActorRef<Self::Msg>,
        (config, parent): Self::Arguments,
    ) -> Result<Self::State, ActorProcessingErr> {
        tracing::info!(
            "StepExecutor starting for execution {}, task {}",
            config.execution_id,
            config.task_id
        );
        let compiled_schema = (!config.step_config.execution_kind.is_execute())
            .then(|| {
                config
                    .step_config
                    .agent_config
                    .json_schema
                    .as_ref()
                    .map(CompiledSchema::compile)
            })
            .flatten();
        if let Some(Err(ref err)) = compiled_schema {
            tracing::error!(
                "Failed to compile output_schema for execution {}: {err}",
                config.execution_id
            );
        }
        let (harness_cancel_tx, _) = tokio::sync::watch::channel(false);
        Ok(StepExecutorState {
            phase: StepPhase::Idle,
            execution_id: config.execution_id.clone(),
            task_id: config.task_id.clone(),
            config,
            parent,
            active: ActiveWork::None,
            harness_usage: Arc::new(std::sync::Mutex::new(HarnessUsageMetrics::default())),
            harness_cancel_tx,
            compiled_schema,
        })
    }

    async fn handle(
        &self,
        myself: ActorRef<Self::Msg>,
        message: Self::Msg,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        let is_script = state.config.step_config.execution_kind.is_execute();
        let mut inputs = EffectInputs::default();
        let event = match message {
            StepExecutorMessage::Execute => StepEvent::Execute { is_script },
            StepExecutorMessage::Cancel => {
                tracing::info!("Cancel requested for execution {}", state.execution_id);
                StepEvent::Cancel
            }
            StepExecutorMessage::StartupAdmitted(s) => {
                inputs.slot = Some(s);
                StepEvent::StartupAdmitted
            }
            StepExecutorMessage::ScriptSettled(r) => {
                inputs.script_res = Some(r);
                StepEvent::ScriptSettled
            }
            StepExecutorMessage::HarnessSettled(r) => {
                inputs.harness_res = Some(*r);
                StepEvent::HarnessSettled
            }
        };
        self.drive(event, &mut inputs, &myself, state).await;
        Ok(())
    }

    async fn post_stop(
        &self,
        myself: ActorRef<Self::Msg>,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        tracing::info!("StepExecutor stopping for execution {}", state.execution_id);
        let is_script = state.config.step_config.execution_kind.is_execute();
        let mut inputs = EffectInputs::default();
        self.drive(
            StepEvent::Shutdown { is_script },
            &mut inputs,
            &myself,
            state,
        )
        .await;
        Ok(())
    }
}

impl StepExecutor {
    async fn drive(
        &self,
        initial: StepEvent,
        inputs: &mut EffectInputs,
        myself: &ActorRef<StepExecutorMessage>,
        state: &mut StepExecutorState,
    ) {
        let mut queue = std::collections::VecDeque::from([initial]);
        while let Some(event) = queue.pop_front() {
            let (next, effects) = step_transition(state.phase, event);
            state.phase = next;
            for effect in effects {
                if let Some(follow_up) = self.dispatch_effect(effect, inputs, myself, state).await {
                    queue.push_back(follow_up);
                }
            }
        }
    }

    async fn dispatch_effect(
        &self,
        effect: StepEffect,
        inputs: &mut EffectInputs,
        myself: &ActorRef<StepExecutorMessage>,
        state: &mut StepExecutorState,
    ) -> Option<StepEvent> {
        match effect {
            StepEffect::StartScript => return Some(self.start_script(myself, state)),
            StepEffect::StartHarness => return Some(self.start_harness(myself, state).await),
            StepEffect::LaunchAdmittedHarness => {
                if let ActiveWork::AwaitingStartup { launch, .. } =
                    std::mem::replace(&mut state.active, ActiveWork::None)
                {
                    return Some(
                        self.launch_and_track(*launch, inputs.slot.take(), myself, state)
                            .await,
                    );
                }
            }
            StepEffect::AbortStartupAdmission => {
                if let ActiveWork::AwaitingStartup { admission, .. } =
                    std::mem::replace(&mut state.active, ActiveWork::None)
                {
                    admission.abort();
                }
            }
            StepEffect::CancelScript => {
                if let ActiveWork::Script(a) = &state.active {
                    a.cancel();
                }
            }
            StepEffect::CancelAndSettleScript => self.cancel_and_settle_script(state).await,
            StepEffect::InterruptHarness => self.interrupt_harness(state).await,
            StepEffect::CleanupHarness => self.cleanup_harness(state).await,
            StepEffect::ReportCancelled(msg, stop) => {
                self.report_terminal(
                    StepResult::failed(None, msg),
                    stop.map(|r| (myself, r)),
                    state,
                );
            }
            StepEffect::ReportScriptSettled => {
                self.finish_script(inputs.script_res.take(), myself, state)
                    .await;
            }
            StepEffect::ReportHarnessSettled => {
                self.finish_harness(inputs.harness_res.take(), myself, state);
            }
        }
        None
    }

    async fn cancel_and_settle_script(&self, state: &mut StepExecutorState) {
        let res = match std::mem::replace(&mut state.active, ActiveWork::None) {
            ActiveWork::Script(a) => {
                a.cancel();
                a.settle().await
            }
            ActiveWork::None
            | ActiveWork::AwaitingStartup { .. }
            | ActiveWork::Session { .. }
            | ActiveWork::OneShot { .. } => {
                StepResult::failed(None, "Cancelled during executor shutdown")
            }
        };
        self.report_terminal(res, None, state);
    }

    async fn finish_script(
        &self,
        res: Option<StepResult>,
        myself: &ActorRef<StepExecutorMessage>,
        state: &mut StepExecutorState,
    ) {
        if let ActiveWork::Script(a) = std::mem::replace(&mut state.active, ActiveWork::None) {
            let _ = a.settle().await;
        }
        if let Some(res) = res {
            self.report_terminal(res, Some((myself, "script settled")), state);
        }
    }

    fn finish_harness(
        &self,
        res: Option<Result<RunOutcome, String>>,
        myself: &ActorRef<StepExecutorMessage>,
        state: &mut StepExecutorState,
    ) {
        state.active = ActiveWork::None;
        if let Some(res) = res {
            let usage = state
                .harness_usage
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let step_res = settle_harness_outcome(
                res,
                state
                    .config
                    .step_config
                    .execution_kind
                    .is_structured_inference(),
                state.compiled_schema.as_ref(),
                &usage,
            );
            drop(usage);
            self.report_terminal(step_res, Some((myself, "harness settled")), state);
        }
    }

    fn start_script(
        &self,
        myself: &ActorRef<StepExecutorMessage>,
        state: &mut StepExecutorState,
    ) -> StepEvent {
        let ExecutionKind::Execute(config) = &state.config.step_config.execution_kind else {
            return StepEvent::LaunchFailed;
        };
        let actor_ref = myself.clone();
        match state.config.script_worker.admit(
            config.clone(),
            state.config.script_scope.clone(),
            move |r| {
                let _ = actor_ref.cast(StepExecutorMessage::ScriptSettled(r));
            },
        ) {
            Ok(attempt) => {
                state.active = ActiveWork::Script(attempt);
                StepEvent::ScriptStarted
            }
            Err(error) => {
                self.report_terminal(
                    StepResult::failed(None, error),
                    Some((myself, "script settled")),
                    state,
                );
                StepEvent::LaunchFailed
            }
        }
    }

    async fn start_harness(
        &self,
        myself: &ActorRef<StepExecutorMessage>,
        state: &mut StepExecutorState,
    ) -> StepEvent {
        let launch = match self.prepare_harness(state).await {
            Ok(l) => l,
            Err((stop, error)) => {
                self.report_terminal(StepResult::failed(None, error), Some((myself, stop)), state);
                return StepEvent::LaunchFailed;
            }
        };
        if launch.resolved_harness == StepHarness::Claude {
            let startups = Arc::clone(&state.config.harness_startups);
            let actor_ref = myself.clone();
            state.active = ActiveWork::AwaitingStartup {
                launch: Box::new(launch),
                admission: tokio::spawn(async move {
                    let _ = actor_ref.cast(StepExecutorMessage::StartupAdmitted(
                        startups.gate.admit().await,
                    ));
                }),
            };
            return StepEvent::StartupQueued;
        }
        self.launch_and_track(launch, None, myself, state).await
    }

    async fn launch_and_track(
        &self,
        launch: HarnessLaunch,
        startup: Option<StartupSlot>,
        myself: &ActorRef<StepExecutorMessage>,
        state: &mut StepExecutorState,
    ) -> StepEvent {
        match launch_harness(launch, startup, myself, state).await {
            Ok(active) => {
                state.active = active;
                StepEvent::HarnessStarted
            }
            Err((stop, error)) => {
                self.report_terminal(StepResult::failed(None, error), Some((myself, stop)), state);
                StepEvent::LaunchFailed
            }
        }
    }

    async fn prepare_harness(
        &self,
        state: &mut StepExecutorState,
    ) -> Result<HarnessLaunch, LaunchErr> {
        let (resolved_harness, is_builtin) = resolve_provider_for_step(state).await?;
        let settings_guard = (resolved_harness == StepHarness::Claude)
            .then(|| SyntheticSettings::create(&state.execution_id))
            .transpose()
            .map_err(|e| {
                (
                    "settings synthesis failed",
                    format!("Failed to synthesize daemon settings: {e}"),
                )
            })?;
        let agent_config =
            prepare_agent_config(&state.config.step_config, is_builtin, resolved_harness);
        let instance = HarnessRuntimeFactory::new(build_factory_config(
            &state.config,
            settings_guard.as_ref(),
        ))
        .create_for_harness_async(
            state.config.step_config.harness,
            HarnessRuntimeOptions {
                agent_config: agent_config.clone(),
                request_config: build_request_config(
                    &state.config,
                    &agent_config,
                    resolved_harness,
                ),
            },
        )
        .await
        .map_err(|e| {
            (
                "provider resolution failed",
                format!("Provider resolution failed: {e}"),
            )
        })?;
        Ok(HarnessLaunch {
            instance,
            resolved_harness,
            agent_config,
            settings_guard,
        })
    }

    async fn interrupt_harness(&self, state: &mut StepExecutorState) {
        if let Err(e) = match &state.active {
            ActiveWork::Session { turn, .. } => turn.interrupt().await,
            ActiveWork::OneShot { run, .. } => run.cancel().await,
            ActiveWork::None | ActiveWork::Script(_) | ActiveWork::AwaitingStartup { .. } => return,
        } {
            tracing::warn!(
                "Failed to interrupt provider harness for {}: {e}",
                state.execution_id
            );
            if matches!(state.active, ActiveWork::OneShot { .. }) {
                return;
            }
        }
        let _ = state.harness_cancel_tx.send(true);
    }

    async fn cleanup_harness(&self, state: &mut StepExecutorState) {
        let _ = state.harness_cancel_tx.send(true);
        match std::mem::replace(&mut state.active, ActiveWork::None) {
            ActiveWork::AwaitingStartup { admission, .. } => admission.abort(),
            ActiveWork::Session {
                session,
                turn,
                outcome_handle,
                ..
            } => {
                let s = interrupt_close_and_await(Some(turn), Some(session)).await;
                if s.interrupt_timed_out
                    || s.close_timed_out
                    || s.outcome_timed_out
                    || matches!(s.close, Some(Err(_)))
                {
                    tracing::error!(
                        execution_id = %state.execution_id,
                        "Provider session cleanup reported error/timeout"
                    );
                }
                outcome_handle.abort();
            }
            ActiveWork::OneShot {
                run,
                outcome_handle,
                ..
            } => {
                let _ = run.cancel().await;
                if tokio::time::timeout(std::time::Duration::from_secs(10), run.await_outcome())
                    .await
                    .is_err()
                {
                    tracing::error!(
                        "Timed out awaiting provider harness cleanup for {}",
                        state.execution_id
                    );
                }
                outcome_handle.abort();
            }
            ActiveWork::None | ActiveWork::Script(_) => {}
        }
    }

    fn report_terminal(
        &self,
        result: StepResult,
        stop: Option<(&ActorRef<StepExecutorMessage>, &'static str)>,
        state: &StepExecutorState,
    ) {
        if state.config.step_config.execution_kind.is_execute()
            && let Some(c) = &state.config.script_completion
        {
            c.record(result.clone());
        }
        let _ = state.parent.cast(ProjectMessage::StepFinished {
            execution_id: state.execution_id.clone(),
            task_id: state.task_id.clone(),
            result,
        });
        if let Some((myself, reason)) = stop {
            myself.stop(Some(reason.to_string()));
        }
    }
}

// ---------------------------------------------------------------------------
// Harness launch helpers
// ---------------------------------------------------------------------------

async fn resolve_provider_for_step(
    state: &mut StepExecutorState,
) -> Result<(StepHarness, bool), LaunchErr> {
    let harness = state.config.step_config.harness;
    let live = state.config.capabilities.provider_config_path.is_some();
    if live {
        let caps = state
            .config
            .capabilities
            .for_request(harness, state.config.step_config.agent_config.clone())
            .await
            .map_err(|e| {
                (
                    "provider settings reload failed",
                    format!("Provider settings reload failed: {e}"),
                )
            })?;
        state.config.capabilities = Arc::new(caps);
    }
    let resolved = crate::provider::resolve_provider(&state.config).map_err(|e| {
        (
            "provider resolution failed",
            format!("Provider resolution failed: {e}"),
        )
    })?;
    if live {
        let _ = state.parent.cast(ProjectMessage::ProviderResolved {
            execution_id: state.execution_id.clone(),
            metadata: crate::actors::project_supervisor::resolved_execution_metadata(
                &state.config.step_config.agent_config,
                harness,
                &state.config.capabilities,
            ),
        });
    }
    Ok((resolved.harness(), resolved.builtin_provider().is_some()))
}

struct LaunchIo {
    launch: HarnessLaunch,
    stream_id: StreamId,
    event_sink: Arc<dyn EventSink>,
    control_sink: Arc<dyn ControlSink>,
}

async fn launch_harness(
    launch: HarnessLaunch,
    startup: Option<StartupSlot>,
    myself: &ActorRef<StepExecutorMessage>,
    state: &StepExecutorState,
) -> Result<ActiveWork, LaunchErr> {
    let stream_id = StreamId::new(state.execution_id.clone());
    if state.config.step_config.verbose_daemon_logging {
        tracing::info!(
            target: VERBOSE_LOG_TARGET,
            execution_id = %state.execution_id,
            task_id = %state.task_id,
            checkpoint = CHECKPOINT_CLAUDE_ARGV,
            provider = %launch.instance.provider,
            "verbose: built provider harness through the shared runtime factory",
        );
    }
    let step_session = state.config.step_config.session.as_ref();
    if !launch.resolved_harness.supports_workflow_sessions() && step_session.is_some() {
        return Err((
            "unsupported harness session",
            format!(
                "The {} harness does not support workflow session routing",
                launch.resolved_harness
            ),
        ));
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
    let control_sink: Arc<dyn ControlSink> = Arc::new(DaemonControlSink(
        launch
            .agent_config
            .permission_mode
            .clone()
            .unwrap_or(PermissionMode::BypassPermissions),
    ));
    let use_session = launch.resolved_harness == StepHarness::Codex || step_session.is_some();
    let io = LaunchIo {
        launch,
        stream_id,
        event_sink,
        control_sink,
    };
    if use_session {
        launch_session(io, myself, state).await
    } else {
        launch_one_shot(io, myself, state).await
    }
}

async fn start_session_and_bind(
    io: LaunchIo,
    state: &StepExecutorState,
) -> Result<
    (
        Arc<dyn SessionHandle>,
        Option<serde_json::Value>,
        Option<SyntheticSettings>,
    ),
    LaunchErr,
> {
    let step_session = state.config.step_config.session.as_ref();
    let output_schema = io.launch.instance.request_config.output_schema.clone();
    let session = io
        .launch
        .instance
        .runtime
        .start_session(
            StartSessionRequest {
                session_id: vertebrae_core::session::SessionId::new(state.execution_id.clone()),
                stream_id: io.stream_id,
                mode: step_session.map_or(SessionMode::New, StepSession::harness_mode),
                config: io.launch.instance.request_config,
            },
            io.event_sink,
            io.control_sink,
        )
        .await
        .map_err(|e| {
            (
                "harness session start failed",
                format!("Failed to start harness session: {e}"),
            )
        })?;
    if step_session == Some(&StepSession::New)
        && let Some(id) = session.provider_resume_id()
    {
        let id = id.as_str().to_string();
        let _ = state.parent.cast(ProjectMessage::SessionBound {
            execution_id: state.execution_id.clone(),
            native_session_id: id.clone(),
        });
        if let Err(err) = report_native_session_id(
            state.config.execution_service.as_ref(),
            &state.execution_id,
            &id,
        )
        .await
        {
            let _ = session.close().await;
            return Err(("native session id report failed", err));
        }
    }
    Ok((session, output_schema, io.launch.settings_guard))
}

async fn launch_session(
    io: LaunchIo,
    myself: &ActorRef<StepExecutorMessage>,
    state: &StepExecutorState,
) -> Result<ActiveWork, LaunchErr> {
    let (session, output_schema, settings_guard) = start_session_and_bind(io, state).await?;
    let prompt = state
        .config
        .step_config
        .prompt
        .clone()
        .unwrap_or_else(|| "Execute step".into());
    let turn = match session
        .send(SendTurnRequest {
            turn_id: TurnId::new(format!("{}:turn", state.execution_id)),
            content: prompt,
            output_schema,
            settings: Default::default(),
        })
        .await
    {
        Ok(t) => t,
        Err(e) => {
            let _ = session.close().await;
            return Err((
                "harness turn start failed",
                format!("Failed to start harness turn: {e}"),
            ));
        }
    };
    let resumed_report = matches!(
        state.config.step_config.session.as_ref(),
        Some(StepSession::Resume { .. } | StepSession::Fork { .. })
    )
    .then(|| {
        (
            Arc::clone(&state.config.execution_service),
            state.execution_id.clone(),
        )
    });
    let outcome_handle = spawn_session_outcome_task(
        Arc::clone(&turn),
        Arc::clone(&session),
        resumed_report,
        myself.clone(),
    );
    Ok(ActiveWork::Session {
        session,
        turn,
        outcome_handle,
        _settings_guard: settings_guard,
    })
}

async fn start_one_shot_run(
    io: LaunchIo,
    state: &StepExecutorState,
) -> Result<(Arc<dyn RunHandle>, Option<SyntheticSettings>), LaunchErr> {
    let instance = io.launch.instance;
    let run_result = if state
        .config
        .step_config
        .execution_kind
        .is_structured_inference()
    {
        let req = structured_inference_request(
            &state.config.step_config,
            &state.execution_id,
            io.stream_id,
            io.launch.agent_config.model,
        )
        .map_err(|e| ("invalid structured inference payload", e))?;
        match instance.runtime.capabilities().await {
            Ok(c) if c.structured_inference => {
                instance
                    .runtime
                    .run_structured_inference(req, io.event_sink)
                    .await
            }
            Ok(_) => Err(HarnessError::Unsupported(
                "provider harness does not support structured inference".into(),
            )),
            Err(e) => Err(e),
        }
    } else {
        let prompt = state
            .config
            .step_config
            .prompt
            .clone()
            .unwrap_or_else(|| "Execute step".into());
        instance
            .runtime
            .run_once(
                vertebrae_core::session::RunRequest {
                    run_id: vertebrae_core::session::RunId::new(state.execution_id.clone()),
                    stream_id: io.stream_id,
                    prompt,
                    config: instance.request_config,
                },
                io.event_sink,
                io.control_sink,
            )
            .await
    };
    run_result
        .map(|run| (run, io.launch.settings_guard))
        .map_err(|e| {
            (
                "harness start failed",
                format!("Failed to start harness: {e}"),
            )
        })
}

async fn launch_one_shot(
    io: LaunchIo,
    myself: &ActorRef<StepExecutorMessage>,
    state: &StepExecutorState,
) -> Result<ActiveWork, LaunchErr> {
    let (run, settings_guard) = start_one_shot_run(io, state).await?;
    let actor_ref = myself.clone();
    let run_for_task = Arc::clone(&run);
    let outcome_handle = tokio::spawn(async move {
        let res = run_for_task
            .await_outcome()
            .await
            .map_err(|e| e.to_string());
        let _ = actor_ref.cast(StepExecutorMessage::HarnessSettled(Box::new(res)));
    });
    Ok(ActiveWork::OneShot {
        run,
        outcome_handle,
        _settings_guard: settings_guard,
    })
}

fn spawn_session_outcome_task(
    turn: Arc<dyn TurnHandle>,
    session: Arc<dyn SessionHandle>,
    resumed_report: Option<(Arc<GraphqlClient>, String)>,
    actor_ref: ActorRef<StepExecutorMessage>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut result = persistent_turn_result(turn.await_outcome().await, session.close().await);
        if let Some((svc, exec_id)) = resumed_report
            && result
                .as_ref()
                .is_ok_and(|o| o.status == CompletionStatus::Completed)
        {
            let reported = match session.provider_resume_id() {
                Some(id) => report_native_session_id(svc.as_ref(), &exec_id, id.as_str()).await,
                None => Err("Harness did not report a provider session id".into()),
            };
            if let Err(err) = reported {
                result = Err(err);
            }
        }
        let _ = actor_ref.cast(StepExecutorMessage::HarnessSettled(Box::new(result)));
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_transition_covers_script_harness_cancel_shutdown_and_launch_outcomes() {
        use StepEffect as Fx;
        use StepEvent as Ev;
        use StepPhase as Ph;

        for (phase, event, expected_phase, expected_fx) in [
            (
                Ph::Idle,
                Ev::Execute { is_script: true },
                Ph::Idle,
                vec![Fx::StartScript],
            ),
            (
                Ph::Idle,
                Ev::Execute { is_script: false },
                Ph::Idle,
                vec![Fx::StartHarness],
            ),
            (Ph::Idle, Ev::ScriptStarted, Ph::RunningScript, vec![]),
            (Ph::Idle, Ev::StartupQueued, Ph::AwaitingStartup, vec![]),
            (
                Ph::AwaitingStartup,
                Ev::HarnessStarted,
                Ph::RunningHarness,
                vec![],
            ),
            (Ph::AwaitingStartup, Ev::LaunchFailed, Ph::Terminal, vec![]),
            (
                Ph::RunningScript,
                Ev::Cancel,
                Ph::CancellingScript,
                vec![Fx::CancelScript],
            ),
            (
                Ph::CancellingScript,
                Ev::ScriptSettled,
                Ph::Terminal,
                vec![Fx::ReportScriptSettled],
            ),
            (
                Ph::AwaitingStartup,
                Ev::Cancel,
                Ph::Terminal,
                vec![
                    Fx::AbortStartupAdmission,
                    Fx::ReportCancelled("Cancelled", Some("cancelled")),
                ],
            ),
            (
                Ph::RunningHarness,
                Ev::Cancel,
                Ph::CancellingHarness,
                vec![Fx::InterruptHarness],
            ),
            (
                Ph::CancellingHarness,
                Ev::HarnessSettled,
                Ph::Terminal,
                vec![Fx::ReportHarnessSettled],
            ),
            (
                Ph::Idle,
                Ev::Shutdown { is_script: true },
                Ph::Terminal,
                vec![Fx::ReportCancelled(
                    "Cancelled during executor shutdown",
                    None,
                )],
            ),
            (
                Ph::RunningScript,
                Ev::Shutdown { is_script: true },
                Ph::Terminal,
                vec![Fx::CancelAndSettleScript],
            ),
            (
                Ph::RunningHarness,
                Ev::Shutdown { is_script: false },
                Ph::Terminal,
                vec![Fx::CleanupHarness],
            ),
        ] {
            assert_eq!(step_transition(phase, event), (expected_phase, expected_fx));
        }
    }

    #[test]
    fn step_transition_ignores_duplicate_stale_and_terminal_events() {
        for (phase, event) in [
            (StepPhase::CancellingScript, StepEvent::Cancel),
            (StepPhase::CancellingHarness, StepEvent::Cancel),
            (StepPhase::RunningScript, StepEvent::HarnessSettled),
            (StepPhase::RunningHarness, StepEvent::ScriptSettled),
            (StepPhase::RunningHarness, StepEvent::StartupAdmitted),
            (StepPhase::Terminal, StepEvent::Execute { is_script: false }),
            (StepPhase::Terminal, StepEvent::Cancel),
            (StepPhase::Terminal, StepEvent::HarnessSettled),
            (StepPhase::Terminal, StepEvent::Shutdown { is_script: true }),
        ] {
            assert_eq!(step_transition(phase, event), (phase, Vec::new()));
        }
    }
}
