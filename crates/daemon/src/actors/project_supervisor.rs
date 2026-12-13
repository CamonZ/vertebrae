//! ProjectSupervisor - per-project actor for the workflow execution daemon.
//!
//! Each ProjectSupervisor manages a single project's lifecycle:
//! - Receives demuxed channel events from the DaemonSupervisor
//! - Classifies incoming events and dispatches domain-specific handling
//! - Tracks running StepExecutors by execution ID for cancel support
//! - Reports execution status changes back to Sacrum via GraphQL
//! - Shares daemon-wide script admission and drains settled results on shutdown

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use vertebrae_sacrum_client::GraphqlClient;

use futures::future::join_all;
use ractor::{Actor, ActorProcessingErr, ActorRef, SupervisionEvent};
use vertebrae_core::error::ServiceError;
use vertebrae_core::execution_service::UpdateExecutionStatusParams;
use vertebrae_core::models::{AgentConfig, ExecutionStatus};
use vertebrae_core::{ProviderId, StepHarness};

use super::receipts::{Receipt, Receipts};
use crate::actors::step_executor::{
    ExecutionKind, StepConfig, StepExecutor, StepExecutorConfig, StepExecutorMessage, StepResult,
    StepSession,
};
use crate::capabilities::{DaemonCapabilities, SharedDaemonCapabilities};
use crate::output_validator::SchemaValidationError;
use crate::phoenix::PhoenixMessage;
use crate::script_worker::{ScriptCompletion, ScriptScope, ScriptWorker, validate_context};
use crate::startup_gate::HarnessStartups;

const STEP_EXECUTOR_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(15);

#[expect(
    clippy::expect_used,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(crate) fn build_failure_output_payload(
    error: &str,
    schema_errors: Option<&[SchemaValidationError]>,
) -> String {
    match schema_errors {
        Some(errors) => {
            let payload = serde_json::json!({
                "kind": "schema_validation_failure",
                "error": error,
                "schema_errors": errors,
            });
            serde_json::to_string(&payload)
                .expect("failure payload is composed of serializable primitives")
        }
        None => error.to_string(),
    }
}

/// Configuration needed to start a ProjectSupervisor.
pub struct ProjectConfig {
    pub receipt_dir: PathBuf,
    /// The Sacrum project ID (UUID string).
    pub project_id: String,
    /// Per-project Sacrum-backed services (tasks, workflows, executions, steps).
    pub services: Arc<GraphqlClient>,
    /// Project root directory (for running Claude Code CLI).
    pub project_root: PathBuf,
    /// Immutable daemon-startup discovery shared with every step executor.
    pub capabilities: SharedDaemonCapabilities,
    pub script_worker: Arc<ScriptWorker>,
    /// Daemon-wide bound on provider processes cold-starting at once.
    pub harness_startups: Arc<HarnessStartups>,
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

pub enum ProjectMessage {
    RecoverReceipts,
    ChannelEvent(PhoenixMessage),
    /// Spawn a StepExecutor to run a workflow step.
    ExecuteStep {
        execution_id: String,
        task_id: String,
        step_config: Box<StepConfig>,
        worktree: Option<PathBuf>,
    },
    /// Cancel a running StepExecutor.
    CancelStep {
        step_execution_id: String,
        task_id: String,
    },
    StepFinished {
        execution_id: String,
        task_id: String,
        result: StepResult,
    },
    /// The executor captured its live provider snapshot. No credentials cross
    /// the actor boundary; this corrects metadata if settings changed at launch.
    ProviderResolved {
        execution_id: String,
        metadata: ExecutionMetadata,
    },
    /// A session step started a new provider conversation. Sent before the
    /// id reaches Sacrum, so a resume of it is dispatched only afterwards.
    SessionBound {
        execution_id: String,
        native_session_id: String,
    },
    Shutdown,
}

impl std::fmt::Debug for ProjectMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RecoverReceipts => f.write_str("RecoverReceipts"),
            Self::ChannelEvent(msg) => f
                .debug_struct("ChannelEvent")
                .field("topic", &msg.topic)
                .field("event", &msg.event)
                .finish(),
            Self::ExecuteStep {
                execution_id,
                task_id,
                step_config,
                worktree,
            } => f
                .debug_struct("ExecuteStep")
                .field("execution_id", execution_id)
                .field("task_id", task_id)
                .field("step_config", step_config)
                .field("worktree", worktree)
                .finish(),
            Self::CancelStep {
                step_execution_id,
                task_id,
            } => f
                .debug_struct("CancelStep")
                .field("step_execution_id", step_execution_id)
                .field("task_id", task_id)
                .finish(),
            Self::StepFinished {
                execution_id,
                task_id,
                result,
            } => f
                .debug_struct("StepFinished")
                .field("execution_id", execution_id)
                .field("task_id", task_id)
                .field("result", result)
                .finish(),
            Self::ProviderResolved {
                execution_id,
                metadata,
            } => f
                .debug_struct("ProviderResolved")
                .field("execution_id", execution_id)
                .field("metadata", metadata)
                .finish(),
            Self::SessionBound {
                execution_id,
                native_session_id,
            } => f
                .debug_struct("SessionBound")
                .field("execution_id", execution_id)
                .field("native_session_id", native_session_id)
                .finish(),
            Self::Shutdown => write!(f, "Shutdown"),
        }
    }
}

/// Result of classifying an incoming daemon-channel event routed to a project.
#[derive(Debug, PartialEq)]
pub enum ProjectAction {
    /// Sacrum is requesting the daemon to run a workflow step.
    RunStep,
    /// Sacrum is requesting the daemon to cancel a running step.
    CancelStep,
    /// A task-related event (e.g. task_created, task_updated, task_deleted).
    TaskEvent { event: String },
    /// A workflow-related event (e.g. workflow_updated, workflow_assigned).
    WorkflowEvent { event: String },
    /// A step execution event (e.g. step_started, step_completed).
    StepEvent { event: String },
    /// An unrecognized event type -- log and skip.
    Unknown { event: String },
}

/// Classify an incoming daemon-channel event into a domain action.
///
/// This is a pure function so it can be tested without an actor.
/// Daemon-channel clients only receive `run_step` and `cancel_step` events
/// from Sacrum, but we classify all event types for completeness.
pub fn classify_project_event(msg: &PhoenixMessage) -> ProjectAction {
    let event = &msg.event;
    match event.as_str() {
        "run_step" => ProjectAction::RunStep,
        "cancel_step" => ProjectAction::CancelStep,
        _ if event.starts_with("task_") => ProjectAction::TaskEvent {
            event: event.clone(),
        },
        _ if event.starts_with("workflow_") => ProjectAction::WorkflowEvent {
            event: event.clone(),
        },
        _ if event.starts_with("step_") => ProjectAction::StepEvent {
            event: event.clone(),
        },
        _ => ProjectAction::Unknown {
            event: event.clone(),
        },
    }
}

/// Parsed payload for a `run_step` channel event from Sacrum.
///
/// Sacrum sends this when it wants the daemon to execute a workflow step.
/// The daemon creates a StepExecution record and spawns a StepExecutor to run it.
#[derive(Debug, Clone, serde::Deserialize, PartialEq)]
pub struct RunStepPayload {
    /// The project whose configured local checkout should execute this step.
    /// Daemon-channel deliveries must carry this explicitly because the topic
    /// is shared by all projects assigned to a daemon.
    #[serde(default)]
    pub project_id: String,
    /// The StepExecution ID (pre-created by Sacrum).
    pub id: String,
    /// The task this step belongs to.
    pub task_id: String,
    #[serde(default)]
    pub version: Option<serde_json::Value>,
    #[serde(default)]
    pub script: Option<serde_json::Value>,
    /// Immutable canonical context resolved and recorded by Sacrum for execute.
    #[serde(default, deserialize_with = "deserialize_present_json_value")]
    pub context: Option<serde_json::Value>,
    /// The composed prompt for this step execution (built by Sacrum).
    #[serde(default)]
    pub prompt: Option<String>,
    /// Sacrum-resolved structured inference input, when dispatching that step type.
    #[serde(default)]
    pub state: Option<serde_json::Value>,
    /// Sacrum-validated System One question map, when dispatching structured inference.
    #[serde(default)]
    pub questions: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    /// Agent names to use for this step.
    #[serde(default)]
    pub agents: Vec<String>,
    /// Skill names available for this step.
    #[serde(default)]
    pub skills: Vec<String>,
    /// Additional agent configuration.
    #[serde(default)]
    pub agent_config: serde_json::Value,
    /// Wire step type. Finish steps are completed by Sacrum and must never be
    /// handed to the daemon's provider executor, even if a stale or malformed
    /// channel event reaches the daemon.
    #[serde(default)]
    pub step_type: Option<String>,
    /// Runtime harness selected on the workflow step. Absence preserves the
    /// server's default/backfilled provider behavior on older payloads.
    #[serde(default, deserialize_with = "deserialize_present_json_value")]
    pub harness: Option<serde_json::Value>,
    /// Optional worktree path override for the execution directory.
    /// When present, the daemon uses this instead of the project root.
    #[serde(default)]
    pub worktree: Option<String>,
    /// Optional JSON Schema for structured output.
    /// When present, overrides `agent_config.json_schema` (step-level contract).
    #[serde(default)]
    pub output_schema: Option<serde_json::Value>,
    /// When true, the daemon emits detailed diagnostic logs for this step
    /// execution at well-known checkpoints (raw payload, resolved agent_config,
    /// final provider argv, provider stderr, harness session init).
    ///
    /// Defaults to false. Sacrum omits this field from the broadcast payload
    /// when false, so older daemons (and the non-verbose path) see no change.
    #[serde(default)]
    pub verbose_daemon_logging: bool,
    /// Session for `llm_inference` steps: `{mode: "new"}`,
    /// `{mode: "resume", resume_id}` or `{mode: "fork", resume_id}`. Absent
    /// for steps without a session.
    #[serde(default)]
    pub session: Option<StepSession>,
}

/// Parsed payload for a `cancel_step` channel event from Sacrum.
#[derive(Debug, Clone, serde::Deserialize, PartialEq)]
pub struct CancelStepPayload {
    /// The project owning the execution.
    #[serde(default)]
    pub project_id: String,
    /// The StepExecution ID to cancel.
    pub step_execution_id: String,
    /// The task this step belongs to.
    pub task_id: String,
}

/// Parse a `run_step` event payload into a strongly-typed struct.
///
/// This is a pure function so it can be tested without an actor.
pub fn parse_run_step_payload(payload: &serde_json::Value) -> Result<RunStepPayload, String> {
    if payload.get("step_type").and_then(serde_json::Value::as_str) != Some("execute")
        && ["version", "script", "input"]
            .iter()
            .any(|field| payload.get(field).is_some())
    {
        return Err("execute fields require explicit step_type='execute'".into());
    }
    if payload.get("step_type").and_then(serde_json::Value::as_str) == Some("execute") {
        for forbidden in [
            "harness",
            "agent_config",
            "provider",
            "model",
            "input",
            "session",
        ] {
            if payload.get(forbidden).is_some() {
                return Err(format!("execute run_step must omit {forbidden}"));
            }
        }
    }
    serde_json::from_value(payload.clone())
        .map_err(|e| format!("Failed to parse run_step payload: {e}"))
}

/// Preserve the distinction between a missing harness key and an explicit
/// `null` while retaining malformed values for project-scoped validation.
fn deserialize_present_json_value<'de, D>(
    deserializer: D,
) -> Result<Option<serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    <serde_json::Value as serde::Deserialize>::deserialize(deserializer).map(Some)
}

/// Keep step type authoritative for runtime capabilities. TypeSafe only
/// supports structured inference, while Claude, Codex and ACP handle the regular
/// `llm_inference` path.
#[expect(
    clippy::unwrap_used,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub fn validate_step_harness_compatibility(
    step_type: Option<&str>,
    harness: Option<StepHarness>,
) -> Result<(), String> {
    match (step_type, harness) {
        (
            Some("structured_inference"),
            Some(StepHarness::Claude | StepHarness::Codex | StepHarness::Acp),
        ) => Err(format!(
            "step type 'structured_inference' is unsupported by the selected '{}' harness",
            harness.unwrap()
        )),
        (Some("llm_inference"), Some(StepHarness::Typesafe)) => {
            Err("step harness 'typesafe' only supports step type 'structured_inference'".into())
        }
        _ => Ok(()),
    }
}

fn parse_payload_harness(
    harness: Option<&serde_json::Value>,
) -> Result<Option<StepHarness>, String> {
    match harness {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(value)) => match value.as_str() {
            "claude" => Ok(Some(StepHarness::Claude)),
            "codex" => Ok(Some(StepHarness::Codex)),
            "typesafe" => Ok(Some(StepHarness::Typesafe)),
            "acp" => Ok(Some(StepHarness::Acp)),
            unsupported => Err(format!(
                "unsupported step harness '{unsupported}'; expected 'claude', 'codex', 'typesafe', or 'acp'"
            )),
        },
        Some(value) => Err(format!(
            "invalid step harness selector: expected a string, got {}",
            match value {
                serde_json::Value::Bool(_) => "boolean",
                serde_json::Value::Number(_) => "number",
                serde_json::Value::Array(_) => "array",
                serde_json::Value::Object(_) => "object",
                serde_json::Value::Null | serde_json::Value::String(_) => unreachable!(),
            }
        )),
    }
}

/// Whether a parsed run-step payload represents a server-side finish step.
///
/// Sacrum normally never broadcasts `run_step` for finish steps. Keeping this
/// guard in the daemon makes that invariant defensive across rolling upgrades
/// and prevents a promptless finish from being turned into provider work.
pub fn should_dispatch_run_step(payload: &RunStepPayload) -> bool {
    !matches!(payload.step_type.as_deref(), Some("finish"))
}

/// Parse a `cancel_step` event payload into a strongly-typed struct.
///
/// This is a pure function so it can be tested without an actor.
pub fn parse_cancel_step_payload(payload: &serde_json::Value) -> Result<CancelStepPayload, String> {
    serde_json::from_value(payload.clone())
        .map_err(|e| format!("Failed to parse cancel_step payload: {e}"))
}

/// Build a `StepConfig` from a parsed `RunStepPayload`.
///
/// This is a pure function so it can be tested without an actor.
/// - Carries the `prompt` only when Sacrum supplied it; structured inference has no prompt.
/// - Parses `agent_config` JSON into an `AgentConfig` struct.
/// - Carries `agents` and `skills` from the payload into the config.
#[expect(
    clippy::too_many_lines,
    clippy::wildcard_enum_match_arm,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub fn build_step_config_from_payload(payload: &RunStepPayload) -> Result<StepConfig, String> {
    if payload.step_type.as_deref() != Some("execute")
        && (payload.version.is_some() || payload.script.is_some())
    {
        return Err("execute fields require explicit step_type='execute'".into());
    }
    if payload.step_type.as_deref() == Some("execute") {
        if payload.harness.is_some() || !payload.agent_config.is_null() {
            return Err("execute requires no harness or agent_config".into());
        }
        let version = payload
            .version
            .as_ref()
            .and_then(serde_json::Value::as_i64)
            .filter(|version| *version == 1)
            .ok_or_else(|| "execute version must be 1".to_string())?;
        let script = payload
            .script
            .as_ref()
            .and_then(serde_json::Value::as_str)
            .filter(|script| !script.trim().is_empty())
            .ok_or_else(|| "execute requires a non-empty script string".to_string())?;
        let config = vertebrae_core::models::ExecuteConfig {
            version: version as i32,
            script: script.to_string(),
            context: Some(
                payload
                    .context
                    .clone()
                    .ok_or_else(|| "execute requires resolved context".to_string())?,
            ),
            output_schema: payload
                .output_schema
                .clone()
                .ok_or_else(|| "execute requires output_schema".to_string())?,
        };
        validate_context(&config)?;
        config
            .validate_structure()
            .map_err(|error| error.to_string())?;
        return Ok(StepConfig {
            execution_kind: ExecutionKind::Execute(config),
            harness: None,
            prompt: None,
            state: None,
            questions: None,
            agent_config: AgentConfig::default(),
            agents: Vec::new(),
            skills: Vec::new(),
            verbose_daemon_logging: payload.verbose_daemon_logging,
            session: None,
        });
    }
    if let Some(kind) = payload.step_type.as_deref()
        && !matches!(kind, "llm_inference" | "structured_inference")
    {
        return Err(format!("unsupported daemon step type '{kind}'"));
    }
    let harness = parse_payload_harness(payload.harness.as_ref())?;
    validate_step_harness_compatibility(payload.step_type.as_deref(), harness)?;
    // A null/absent agent_config means "use defaults"; anything else must
    // parse. Silently defaulting would run an unknown provider or a malformed
    // configuration on the wrong runtime.
    let mut agent_config: AgentConfig = if payload.agent_config.is_null() {
        AgentConfig::default()
    } else {
        serde_json::from_value(payload.agent_config.clone())
            .map_err(|error| format!("invalid agent_config in run_step payload: {error}"))?
    };
    let structured_inference = match payload.step_type.as_deref() {
        Some("structured_inference") => true,
        Some(_) => false,
        None => {
            payload.state.is_some()
                || payload.questions.is_some()
                || agent_config.provider == Some(ProviderId::typesafe())
        }
    };

    if let Some(session) = &payload.session {
        if structured_inference {
            return Err("structured_inference steps cannot use a named session".into());
        }
        match session {
            StepSession::Resume { resume_id } if resume_id.trim().is_empty() => {
                return Err("session mode 'resume' requires a non-empty resume_id".into());
            }
            StepSession::Fork { resume_id } if resume_id.trim().is_empty() => {
                return Err("session mode 'fork' requires a non-empty resume_id".into());
            }
            _ => {}
        }
    }

    // Step-level contract from Sacrum overrides agent_config.
    if let Some(schema) = payload.output_schema.as_ref().filter(|v| !v.is_null()) {
        agent_config = agent_config.with_json_schema(schema.clone());
    }

    Ok(StepConfig {
        harness,
        prompt: payload.prompt.clone(),
        state: payload.state.clone(),
        questions: payload.questions.clone(),
        execution_kind: if structured_inference {
            ExecutionKind::StructuredInference
        } else {
            ExecutionKind::LlmInference
        },
        agent_config,
        agents: payload.agents.clone(),
        skills: payload.skills.clone(),
        verbose_daemon_logging: payload.verbose_daemon_logging,
        session: payload.session.clone(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionMetadata {
    pub provider: ProviderId,
    pub harness: Option<StepHarness>,
    pub model: Option<String>,
}

/// Resolve the metadata the daemon reports for an execution. The provider is
/// the real provider ID (built-in or custom) and the harness is the one that
/// runs it, resolved against the supplied provider snapshot; the
/// model is never inferred from the model string.
pub fn resolved_execution_metadata(
    agent_config: &AgentConfig,
    harness: Option<StepHarness>,
    capabilities: &DaemonCapabilities,
) -> ExecutionMetadata {
    let (provider, harness) =
        crate::provider::reported_provider_and_harness(harness, agent_config, capabilities);
    let model = agent_config
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| m.to_string());
    ExecutionMetadata {
        provider,
        harness,
        model,
    }
}

fn attach_resolved_metadata(
    params: UpdateExecutionStatusParams,
    metadata: &ExecutionMetadata,
) -> UpdateExecutionStatusParams {
    let mut params = params.with_model_provider(metadata.provider.as_str());
    if let Some(harness) = metadata.harness {
        params = params.with_harness(harness.as_str());
    }
    if let Some(model) = &metadata.model {
        params = params.with_model(model.clone());
    }
    params
}

fn completed_update_params(
    output: Option<&String>,
    metadata: Option<&ExecutionMetadata>,
) -> UpdateExecutionStatusParams {
    let mut params = UpdateExecutionStatusParams::new(ExecutionStatus::Completed);

    if let Some(text) = output {
        params = params.with_output(text);
    }

    if let Some(metadata) = metadata {
        params = attach_resolved_metadata(params, metadata);
    }

    params
}

fn terminal_update_params(
    result: &StepResult,
    metadata: Option<&ExecutionMetadata>,
) -> UpdateExecutionStatusParams {
    match result {
        StepResult::Completed { output, .. } => completed_update_params(output.as_ref(), metadata),
        StepResult::Failed {
            error,
            schema_errors,
            ..
        } => {
            let output = build_failure_output_payload(error, schema_errors.as_deref());
            let params =
                UpdateExecutionStatusParams::new(ExecutionStatus::Failed).with_output(output);
            match metadata {
                Some(metadata) => attach_resolved_metadata(params, metadata),
                None => params,
            }
        }
    }
}

/// Stable tracing target for verbose daemon diagnostics.
///
/// Lines emitted under this target are gated behind a step's
/// `verbose_daemon_logging` flag and intentionally include full schema /
/// argv / stderr content. Greppable from logs as `daemon::verbose`.
pub const VERBOSE_LOG_TARGET: &str = "daemon::verbose";

pub const CHECKPOINT_RUN_STEP_PAYLOAD: &str = "run_step_payload";
pub const CHECKPOINT_STEP_CONFIG_BUILT: &str = "step_config_built";

/// Runtime state held by the ProjectSupervisor actor.
pub struct ProjectState {
    receipts: Receipts,
    /// The project ID this actor manages.
    project_id: String,
    /// Per-project Sacrum-backed services.
    services: Arc<GraphqlClient>,
    /// Project root directory (for running Claude Code CLI).
    project_root: PathBuf,
    /// Immutable daemon-startup discovery shared with every step executor.
    capabilities: SharedDaemonCapabilities,
    script_worker: Arc<ScriptWorker>,
    harness_startups: Arc<HarnessStartups>,
    /// Map from execution_id to the running StepExecutor actor ref.
    /// Used to route cancel_step events to the correct executor.
    running_executors: HashMap<String, ActorRef<StepExecutorMessage>>,
    /// AgentConfig captured at spawn time, keyed by execution_id, so terminal
    /// status updates can re-attach provider/model metadata after the
    /// StepExecutor (which owned the original) has stopped.
    pending_metadata: HashMap<String, ExecutionMetadata>,
    script_completions: HashMap<String, Arc<ScriptCompletion>>,
    /// Provider session each running session step started or resumed,
    /// keyed by execution id. One native session must never run two turns at
    /// once: Claude silently forks the transcript and Codex rejects the
    /// second writer.
    active_sessions: HashMap<String, String>,
}

/// Per-project supervisor actor.
///
/// Handles all channel events routed from the `DaemonSupervisor`.
/// Future child actors (e.g. per-workflow-run executors) would be supervised here.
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
            receipts,
            project_id: args.project_id,
            services: args.services,
            project_root: args.project_root,
            capabilities: args.capabilities,
            script_worker: args.script_worker,
            harness_startups: args.harness_startups,
            running_executors: HashMap::new(),
            pending_metadata: HashMap::new(),
            script_completions: HashMap::new(),
            active_sessions: HashMap::new(),
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn handle(
        &self,
        myself: ActorRef<Self::Msg>,
        message: Self::Msg,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        match message {
            ProjectMessage::RecoverReceipts => {
                for id in state.receipts.recovery.clone() {
                    self.recover_receipt(&myself, &id, state).await?;
                }
                myself.send_after(Duration::from_secs(5), || ProjectMessage::RecoverReceipts);
            }
            ProjectMessage::ChannelEvent(msg) => {
                self.handle_channel_event(msg, &myself, state).await;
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
            ProjectMessage::ProviderResolved {
                execution_id,
                metadata,
            } => {
                if state.running_executors.contains_key(&execution_id) {
                    state.pending_metadata.insert(execution_id, metadata);
                }
            }
            ProjectMessage::SessionBound {
                execution_id,
                native_session_id,
            } => {
                if state.running_executors.contains_key(&execution_id) {
                    state
                        .active_sessions
                        .insert(execution_id, native_session_id);
                }
            }
            ProjectMessage::Shutdown => {
                self.handle_shutdown(myself, state);
            }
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
            SupervisionEvent::ActorStarted(cell) => {
                tracing::info!(
                    "[project:{}] Child actor started: {:?} (id={})",
                    state.project_id,
                    cell.get_name(),
                    cell.get_id()
                );
            }
            SupervisionEvent::ActorTerminated(cell, _state, reason) => {
                tracing::warn!(
                    "[project:{}] Child actor terminated: {:?} (id={}), reason: {:?}",
                    state.project_id,
                    cell.get_name(),
                    cell.get_id(),
                    reason
                );
            }
            SupervisionEvent::ActorFailed(cell, err) => {
                tracing::error!(
                    "[project:{}] Child actor failed: {:?} (id={}), error: {}",
                    state.project_id,
                    cell.get_name(),
                    cell.get_id(),
                    err
                );
            }
            SupervisionEvent::ProcessGroupChanged(change) => {
                tracing::debug!(
                    "[project:{}] Process group changed: {} in scope {}",
                    state.project_id,
                    change.get_group(),
                    change.get_scope()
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

        let results = join_all(executors.into_iter().map(
            |(execution_id, executor_ref)| async move {
                let result = executor_ref
                    .stop_and_wait(
                        Some("project shutdown".to_string()),
                        Some(STEP_EXECUTOR_SHUTDOWN_TIMEOUT),
                    )
                    .await;
                (execution_id, result)
            },
        ))
        .await;
        for (execution_id, result) in results {
            if let Err(error) = result {
                tracing::error!(
                    "[project:{}] StepExecutor {} did not finish shutdown cleanly: {:?}",
                    state.project_id,
                    execution_id,
                    error
                );
            }
            state.pending_metadata.remove(&execution_id);
        }
        let pending_results: Vec<_> = state
            .script_completions
            .iter()
            .filter_map(|(id, completion)| completion.result().map(|result| (id.clone(), result)))
            .collect();
        for (execution_id, result) in pending_results {
            self.handle_step_finished(&execution_id, "shutdown", &result, state)
                .await;
        }
        state.script_completions.clear();
        state.pending_metadata.clear();
        tracing::info!("ProjectSupervisor stopped for project {}", state.project_id);
        Ok(())
    }
}

impl ProjectSupervisor {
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
            Ok(Some(_)) => (),
            Err(error) => tracing::error!(execution_id, %error, "Cannot inspect dispatch receipt"),
        }
    }

    /// Handle an incoming channel event by classifying and dispatching it.
    #[expect(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn handle_channel_event(
        &self,
        msg: PhoenixMessage,
        myself: &ActorRef<ProjectMessage>,
        state: &mut ProjectState,
    ) {
        let action = classify_project_event(&msg);

        match action {
            ProjectAction::RunStep => match parse_run_step_payload(&msg.payload) {
                Ok(payload) => {
                    tracing::info!(
                        "[project:{}] run_step received: execution_id={}, task_id={}",
                        state.project_id,
                        payload.id,
                        payload.task_id,
                    );

                    if !should_dispatch_run_step(&payload) {
                        tracing::warn!(
                            "[project:{}] ignoring run_step for server-side finish step: execution_id={}, task_id={}",
                            state.project_id,
                            payload.id,
                            payload.task_id,
                        );
                        return;
                    }

                    let verbose = payload.verbose_daemon_logging;

                    // Verbose checkpoint 1: raw RunStepPayload — confirms whether
                    // output_schema arrived from Sacrum at all (and what shape it has).
                    if verbose {
                        let output_schema_json = payload
                            .output_schema
                            .as_ref()
                            .map(|v| {
                                serde_json::to_string(v)
                                    .unwrap_or_else(|_| "<unserializable>".to_string())
                            })
                            .unwrap_or_else(|| "<absent>".to_string());
                        tracing::info!(
                            target: VERBOSE_LOG_TARGET,
                            execution_id = %payload.id,
                            task_id = %payload.task_id,
                            checkpoint = CHECKPOINT_RUN_STEP_PAYLOAD,
                            output_schema_present = payload.output_schema.is_some(),
                            output_schema = %output_schema_json,
                            agents = ?payload.agents,
                            skills = ?payload.skills,
                            "verbose: parsed run_step payload"
                        );
                    }

                    let step_config = match build_step_config_from_payload(&payload) {
                        Ok(config) => config,
                        Err(error) => {
                            self.fail_run_step_payload(&msg.payload, &error, state)
                                .await;
                            return;
                        }
                    };

                    // Verbose checkpoint 2: post build_step_config_from_payload —
                    // confirms whether output_schema merged into agent_config.json_schema.
                    if verbose {
                        let json_schema_json = step_config
                            .agent_config
                            .json_schema
                            .as_ref()
                            .map(|v| {
                                serde_json::to_string(v)
                                    .unwrap_or_else(|_| "<unserializable>".to_string())
                            })
                            .unwrap_or_else(|| "<absent>".to_string());
                        tracing::info!(
                            target: VERBOSE_LOG_TARGET,
                            execution_id = %payload.id,
                            task_id = %payload.task_id,
                            checkpoint = CHECKPOINT_STEP_CONFIG_BUILT,
                            json_schema_present = step_config.agent_config.json_schema.is_some(),
                            json_schema = %json_schema_json,
                            model = ?step_config.agent_config.model,
                            "verbose: resolved agent_config after build_step_config_from_payload"
                        );
                    }

                    let worktree = payload.worktree.map(PathBuf::from);

                    if let Err(e) = myself.cast(ProjectMessage::ExecuteStep {
                        execution_id: payload.id,
                        task_id: payload.task_id,
                        step_config: Box::new(step_config),
                        worktree,
                    }) {
                        tracing::error!(
                            "[project:{}] Failed to send ExecuteStep message: {}",
                            state.project_id,
                            e
                        );
                    }
                }
                Err(e) => {
                    self.fail_run_step_payload(&msg.payload, &e, state).await;
                    tracing::error!(
                        "[project:{}] Failed to parse run_step payload: {}",
                        state.project_id,
                        e
                    );
                }
            },
            ProjectAction::CancelStep => match parse_cancel_step_payload(&msg.payload) {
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
                            "[project:{}] Failed to send CancelStep message: {}",
                            state.project_id,
                            e
                        );
                    }
                }
                Err(e) => {
                    tracing::error!(
                        "[project:{}] Failed to parse cancel_step payload: {}",
                        state.project_id,
                        e
                    );
                }
            },
            ProjectAction::TaskEvent { event } => {
                tracing::info!(
                    "[project:{}] Task event: {}, payload={}",
                    state.project_id,
                    event,
                    msg.payload
                );
            }
            ProjectAction::WorkflowEvent { event } => {
                tracing::info!(
                    "[project:{}] Workflow event: {}, payload={}",
                    state.project_id,
                    event,
                    msg.payload
                );
            }
            ProjectAction::StepEvent { event } => {
                tracing::info!(
                    "[project:{}] Step event: {}, payload={}",
                    state.project_id,
                    event,
                    msg.payload
                );
            }
            ProjectAction::Unknown { event } => {
                tracing::debug!(
                    "[project:{}] Unknown event type: {}, payload={}",
                    state.project_id,
                    event,
                    msg.payload
                );
            }
        }
    }

    /// Spawn a StepExecutor child actor, reporting status to Sacrum via GraphQL.
    ///
    /// 1. Updates the execution status to "running" in Sacrum
    /// 2. Spawns a StepExecutor actor to run Claude Code CLI
    /// 3. Tracks the executor in `running_executors` for cancel support
    #[expect(
        clippy::cognitive_complexity,
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn handle_execute_step(
        &self,
        myself: ActorRef<ProjectMessage>,
        execution_id: &str,
        task_id: &str,
        step_config: StepConfig,
        worktree: Option<PathBuf>,
        state: &mut ProjectState,
    ) -> Result<(), ActorProcessingErr> {
        tracing::info!(
            "[project:{}] Executing step: execution_id={}, task_id={}",
            state.project_id,
            execution_id,
            task_id
        );

        // A fork never writes to its source, so it neither waits for nor
        // claims it; its own id is reported only after its turn.
        let resume_id = match &step_config.session {
            Some(StepSession::Resume { resume_id }) => Some(resume_id.clone()),
            Some(StepSession::New | StepSession::Fork { .. }) | None => None,
        };
        if let Some(resume_id) = &resume_id
            && let Some((busy_execution, _)) =
                state.active_sessions.iter().find(|(execution, session)| {
                    *session == resume_id && state.running_executors.contains_key(*execution)
                })
        {
            let params =
                UpdateExecutionStatusParams::new(ExecutionStatus::Failed).with_output(format!(
                    "Provider session {resume_id} is already running a turn in execution \
                     {busy_execution}; parallel steps must fork the session instead of resuming it"
                ));
            self.persist_terminal(execution_id, params, state).await?;
            return Ok(());
        }
        let request_capabilities =
            if matches!(step_config.execution_kind, ExecutionKind::Execute(_)) {
                state.capabilities.clone()
            } else {
                match state.capabilities.latest_provider_metadata().await {
                    Ok(capabilities) => Arc::new(capabilities),
                    Err(error) => {
                        let params = UpdateExecutionStatusParams::new(ExecutionStatus::Failed)
                            .with_output(format!("Provider settings reload failed: {error}"));
                        self.persist_terminal(execution_id, params, state).await?;
                        return Ok(());
                    }
                }
            };
        let metadata = if matches!(step_config.execution_kind, ExecutionKind::Execute(_)) {
            None
        } else {
            Some(resolved_execution_metadata(
                &step_config.agent_config,
                step_config.harness,
                &request_capabilities,
            ))
        };
        let mut running_params = UpdateExecutionStatusParams::new(ExecutionStatus::InProgress);
        if let Some(metadata) = &metadata {
            running_params = attach_resolved_metadata(running_params, metadata);
        }

        if let Err(e) =
            update_status_by_wire_id(&state.services, execution_id, running_params).await
        {
            if classify_delivery_error(&e) == DeliveryFailure::Rejected
                && let Some(remote_status) = self
                    .acknowledge_if_remote_terminal(execution_id, state)
                    .await?
            {
                tracing::warn!(
                    execution_id,
                    remote_status = remote_status.as_str(),
                    %e,
                    "Execution already terminal on Sacrum before launch; acknowledging receipt"
                );
                return Ok(());
            }

            tracing::error!(
                "[project:{}] Failed to update execution {} to running: {}",
                state.project_id,
                execution_id,
                e
            );
            return Ok(());
        }

        if !state.receipts.begin(execution_id)? {
            return Ok(());
        }
        if let Some(metadata) = metadata {
            state
                .pending_metadata
                .insert(execution_id.to_string(), metadata);
        }

        let script_completion = matches!(step_config.execution_kind, ExecutionKind::Execute(_))
            .then(|| Arc::new(ScriptCompletion::default()));
        if let Some(completion) = &script_completion {
            state
                .script_completions
                .insert(execution_id.to_string(), Arc::clone(completion));
        }
        let working_dir = worktree
            .clone()
            .unwrap_or_else(|| state.project_root.clone());
        let executor_config = StepExecutorConfig {
            execution_id: execution_id.to_string(),
            task_id: task_id.to_string(),
            step_config,
            project_root: state.project_root.clone(),
            worktree,
            capabilities: request_capabilities,
            execution_service: state.services.clone(),
            script_worker: Arc::clone(&state.script_worker),
            harness_startups: Arc::clone(&state.harness_startups),
            script_scope: ScriptScope {
                project_id: state.project_id.clone(),
                execution_id: execution_id.parse()?,
                task_id: task_id.parse()?,
                services: Arc::clone(&state.services),
                working_dir,
                search_path: state.capabilities.shell_path.clone(),
            },
            script_completion,
        };

        let actor_name = format!("step-{}-{}", state.project_id, execution_id);

        match Actor::spawn_linked(
            Some(actor_name),
            StepExecutor,
            (executor_config, myself.clone()),
            myself.get_cell(),
        )
        .await
        {
            Ok((executor_ref, _handle)) => {
                // Track the executor for cancel support.
                state
                    .running_executors
                    .insert(execution_id.to_string(), executor_ref.clone());
                if let Some(resume_id) = resume_id {
                    state
                        .active_sessions
                        .insert(execution_id.to_string(), resume_id);
                }

                if let Err(e) = executor_ref.cast(StepExecutorMessage::Execute) {
                    tracing::error!(
                        "[project:{}] Failed to send Execute to StepExecutor: {}",
                        state.project_id,
                        e
                    );
                    state.running_executors.remove(execution_id);
                    state.pending_metadata.remove(execution_id);
                    state.script_completions.remove(execution_id);
                    let params = UpdateExecutionStatusParams::new(ExecutionStatus::Failed)
                        .with_output(format!("Executor could not receive dispatch: {e}"));
                    self.persist_terminal(execution_id, params, state).await?;
                }
            }
            Err(e) => {
                tracing::error!(
                    "[project:{}] Failed to spawn StepExecutor for execution {}: {}",
                    state.project_id,
                    execution_id,
                    e
                );

                let metadata = state.pending_metadata.remove(execution_id);
                state.script_completions.remove(execution_id);
                let mut failure_params = UpdateExecutionStatusParams::new(ExecutionStatus::Failed)
                    .with_output(format!("Failed to spawn executor: {e}"));
                if let Some(metadata) = metadata.as_ref() {
                    failure_params = attach_resolved_metadata(failure_params, metadata);
                }
                self.persist_terminal(execution_id, failure_params, state)
                    .await?;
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
        if let Some(executor_ref) = state.running_executors.get(step_execution_id).cloned() {
            tracing::info!(
                "[project:{}] Cancelling step execution {} for task {}",
                state.project_id,
                step_execution_id,
                task_id
            );

            if let Err(e) = executor_ref.cast(StepExecutorMessage::Cancel) {
                tracing::warn!(
                    "[project:{}] Failed to send Cancel to StepExecutor: {} (may have already stopped)",
                    state.project_id,
                    e
                );
            }
        }

        // Both whole-run stops and individual cancellations send cancel_step.
        // Journal intent before any queued executor result can overwrite it.
        let cancellation = UpdateExecutionStatusParams::new(ExecutionStatus::Cancelled);
        if let Err(error) = self
            .persist_terminal(step_execution_id, cancellation, state)
            .await
        {
            tracing::error!(execution_id = step_execution_id, %error, "Could not journal cancellation");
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
        state.active_sessions.remove(execution_id);
        let metadata = state.pending_metadata.remove(execution_id);
        state.script_completions.remove(execution_id);
        // A cancellation journaled while the executor was running can now
        // be finalized. StepFinished follows provider or script cleanup.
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
            // A recovery tick can race with the executor shutting down.
            if state.running_executors.contains_key(id) {
                return Ok(());
            }
            match self.remote_execution(id, state).await {
                RemoteExecutionMatch::Cancelling => (),
                RemoteExecutionMatch::Terminal(_) => return state.receipts.acknowledge(id),
                RemoteExecutionMatch::Active | RemoteExecutionMatch::Unverified => return Ok(()),
            }
        }

        let local_status = params.status;
        let error = match update_status_by_wire_id(&state.services, id, params).await {
            Ok(()) => {
                state.receipts.acknowledge(id)?;
                return Ok(());
            }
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
        let remote = match execution_by_wire_id(&state.services, id).await {
            Ok(remote) => remote,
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
                return self
                    .handle_execute_step(
                        myself.clone(),
                        id,
                        &task_id,
                        *step_config,
                        worktree,
                        state,
                    )
                    .await;
            }
            Some(Receipt::Pending(params)) => {
                self.deliver(id, params, state).await?;
                return Ok(());
            }
            Some(Receipt::Started) if state.receipts.recovery.contains(id) => (),
            _ => return Ok(()),
        }

        self.acknowledge_if_remote_terminal(id, state).await?;

        Ok(())
    }

    /// Handle graceful shutdown: stop self.
    fn handle_shutdown(&self, myself: ActorRef<ProjectMessage>, state: &mut ProjectState) {
        tracing::info!(
            "ProjectSupervisor shutdown requested for project {}",
            state.project_id
        );
        myself.stop(Some("shutdown requested".to_string()));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeliveryFailure {
    Transient,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteExecutionMatch {
    Terminal(ExecutionStatus),
    Cancelling,
    Active,
    Unverified,
}

pub(crate) fn classify_delivery_error(error: &ServiceError) -> DeliveryFailure {
    match error {
        ServiceError::NetworkError(_) => DeliveryFailure::Transient,
        ServiceError::ApiError { status, .. }
            if *status == 408 || *status == 429 || *status >= 500 =>
        {
            DeliveryFailure::Transient
        }
        ServiceError::ApiError { .. }
        | ServiceError::TaskNotFound { .. }
        | ServiceError::WorkflowNotFound { .. }
        | ServiceError::ArtifactNotFound { .. }
        | ServiceError::InvalidTransition { .. }
        | ServiceError::TaskBlocked { .. }
        | ServiceError::ValidationFailed { .. }
        | ServiceError::ParentNotFound { .. }
        | ServiceError::DependencyNotFound { .. }
        | ServiceError::CyclicDependency
        | ServiceError::InvalidInput(_)
        | ServiceError::ConfigError(_)
        | ServiceError::HumanInputRejected(_) => DeliveryFailure::Rejected,
    }
}

pub(crate) fn evaluate_remote_execution(
    expected_id: &str,
    remote: Option<&vertebrae_core::StepExecution>,
) -> RemoteExecutionMatch {
    let Some(execution) = remote else {
        return RemoteExecutionMatch::Unverified;
    };

    if !execution
        .id
        .is_some_and(|remote_id| remote_id.to_string() == expected_id)
    {
        return RemoteExecutionMatch::Unverified;
    }

    if execution.status.is_terminal() {
        RemoteExecutionMatch::Terminal(execution.status)
    } else if execution.status == ExecutionStatus::Cancelling {
        RemoteExecutionMatch::Cancelling
    } else {
        RemoteExecutionMatch::Active
    }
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

async fn execution_by_wire_id(
    executions: &GraphqlClient,
    id: &str,
) -> vertebrae_core::ServiceResult<Option<vertebrae_core::StepExecution>> {
    executions.get_execution(id.parse()?).await
}

#[cfg(test)]
mod tests {
    mod recovery;
    use super::*;

    fn execute_payload() -> serde_json::Value {
        serde_json::json!({"id":vertebrae_core::fixture_id("execute-attempt"),"task_id":vertebrae_core::fixture_id("execute-task"),"project_id":vertebrae_core::fixture_id("execute-project"),"step_type":"execute","version":1,"script":"#{ name: execution.previous_output.name, total: execution.previous_output.quantity * execution.previous_output.unit_price }","context":{"task":{},"execution":{"previous_output":{"name":"example","quantity":3,"unit_price":12}},"inputs":{},"steps":{},"workflow":{},"artifacts":{}},"output_schema":{"type":"object","required":["name","total"]}})
    }

    #[test]
    fn execute_dispatch_preserves_data_and_rejects_missing_or_provider_fields() {
        let payload = parse_run_step_payload(&execute_payload()).unwrap();
        let config = build_step_config_from_payload(&payload).unwrap();
        match config.execution_kind {
            ExecutionKind::Execute(execute) => {
                assert_eq!(execute.version, 1);
                assert_eq!(
                    execute.context.as_ref().unwrap()["execution"]["previous_output"],
                    serde_json::json!({"name":"example","quantity":3,"unit_price":12})
                );
                assert!(execute.script.contains(
                    "execution.previous_output.quantity * execution.previous_output.unit_price"
                ));
            }
            kind => panic!("wrong runtime: {kind:?}"),
        }
        assert_eq!(config.harness, None);
        assert!(config.agent_config.is_empty());
        for key in ["version", "script", "context", "output_schema"] {
            let mut malformed = execute_payload();
            malformed.as_object_mut().unwrap().remove(key);
            let parsed = parse_run_step_payload(&malformed).unwrap();
            let error = build_step_config_from_payload(&parsed).unwrap_err();
            assert!(error.contains(key), "missing {key}: {error}");
        }
        for (key, value) in [
            ("version", serde_json::json!(2)),
            ("script", serde_json::json!(" ")),
            ("script", serde_json::json!(7)),
            ("output_schema", serde_json::json!([])),
        ] {
            let mut malformed = execute_payload();
            malformed[key] = value;
            let parsed = parse_run_step_payload(&malformed).unwrap();
            assert!(
                build_step_config_from_payload(&parsed)
                    .unwrap_err()
                    .contains(key)
            );
        }
        for key in ["provider", "model", "harness", "agent_config", "input"] {
            let mut malformed = execute_payload();
            malformed[key] = serde_json::Value::Null;
            assert!(
                parse_run_step_payload(&malformed)
                    .unwrap_err()
                    .contains(key)
            );
        }
        for value in [
            serde_json::Value::Null,
            serde_json::json!([]),
            serde_json::json!({}),
        ] {
            let mut malformed = execute_payload();
            malformed["context"] = value;
            let parsed = parse_run_step_payload(&malformed).unwrap();
            assert!(
                build_step_config_from_payload(&parsed)
                    .unwrap_err()
                    .contains("context")
            );
        }
        let mut unknown = execute_payload();
        unknown["step_type"] = serde_json::json!("unknown");
        assert!(
            parse_run_step_payload(&unknown)
                .unwrap_err()
                .contains("explicit step_type")
        );
        let mut missing_kind = execute_payload();
        missing_kind.as_object_mut().unwrap().remove("step_type");
        assert!(
            parse_run_step_payload(&missing_kind)
                .unwrap_err()
                .contains("explicit step_type")
        );
    }

    #[tokio::test]
    async fn execute_dispatch_defers_invalid_schema_to_the_bounded_worker() {
        let mut payload = execute_payload();
        payload["output_schema"] = serde_json::json!({"type":"invalid"});
        let parsed = parse_run_step_payload(&payload).unwrap();
        let config = build_step_config_from_payload(&parsed).unwrap();
        assert_eq!(config.harness, None);
        let ExecutionKind::Execute(config) = config.execution_kind else {
            panic!("invalid execute schema must not select an inference provider");
        };
        let result = ScriptWorker::default()
            .admit(config, crate::script_worker::test_support::scope(), |_| {})
            .unwrap()
            .settle()
            .await;
        assert!(
            matches!(result, StepResult::Failed { error, .. } if error.contains("output_schema"))
        );
    }

    fn test_execute_config(
        server: &wiremock::MockServer,
        worker: Arc<ScriptWorker>,
        receipt_dir: PathBuf,
    ) -> ProjectConfig {
        use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};
        let services = Arc::new(GraphqlClient::new(SacrumConfig::new(
            server.uri(),
            "token".into(),
            vertebrae_core::fixture_id("execute-project"),
        )));
        let capabilities = Arc::new(DaemonCapabilities {
            harnesses: HashMap::new(),
            provider_binaries: crate::helpers::ProviderBinaries {
                anthropic: None,
                openai: None,
            },
            shell_path: String::new(),
            installed_skills_roots: Vec::new(),
            installed_skills_diagnostic: None,
            claude_plugin_dir: vertebrae_installer::ClaudePluginDirResolution {
                plugin_root: None,
                warning: None,
            },
            typesafe_api_key: None,
            typesafe_api_key_secret: None,
            typesafe_base_url: None,
            typesafe_url: None,
            provider_config_path: None,
            provider_profiles: Default::default(),
        });
        ProjectConfig {
            receipt_dir,
            project_id: format!("execute-project-{}", uuid::Uuid::new_v4()),
            services,
            project_root: PathBuf::from("/nonexistent/provider/root"),
            capabilities,
            script_worker: worker,
            harness_startups: Arc::default(),
        }
    }

    async fn test_execute_project(
        server: &wiremock::MockServer,
        worker: Arc<ScriptWorker>,
    ) -> (
        ActorRef<ProjectMessage>,
        ractor::concurrency::JoinHandle<()>,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let config = test_execute_config(server, worker, temp.path().into());
        let (actor, handle) = Actor::spawn(None, ProjectSupervisor, config).await.unwrap();
        (
            actor,
            tokio::spawn(async move {
                handle.await.unwrap();
                drop(temp);
            }),
        )
    }

    async fn execution_requests(
        server: &wiremock::MockServer,
        count: usize,
    ) -> Vec<serde_json::Value> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let requests: Vec<_> = server
                    .received_requests()
                    .await
                    .unwrap()
                    .into_iter()
                    .filter_map(|request| {
                        let body =
                            serde_json::from_slice::<serde_json::Value>(&request.body).unwrap();
                        body["query"]
                            .as_str()
                            .is_some_and(|query| query.contains("update_step_execution"))
                            .then(|| body["variables"].clone())
                    })
                    .collect();
                if requests.len() >= count {
                    return requests;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap()
    }

    fn acknowledge_execution(request: &wiremock::Request) -> wiremock::ResponseTemplate {
        let body: serde_json::Value = request.body_json().unwrap();
        wiremock::ResponseTemplate::new(200).set_body_json(
            serde_json::json!({"data":{"update_step_execution":{"id":body["variables"]["id"],"status":body["variables"]["status"]}}}),
        )
    }

    async fn execution_server() -> wiremock::MockServer {
        use wiremock::{
            Mock, MockServer,
            matchers::{method, path},
        };
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(acknowledge_execution)
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn execute_success_persists_once_without_provider_resolution_or_metadata() {
        let server = execution_server().await;
        let (project, handle) =
            test_execute_project(&server, Arc::new(ScriptWorker::default())).await;
        project
            .cast(ProjectMessage::ChannelEvent(msg(
                "daemon:test",
                "run_step",
                execute_payload(),
            )))
            .unwrap();
        let requests = execution_requests(&server, 2).await;
        project
            .stop_and_wait(None, Some(Duration::from_secs(5)))
            .await
            .unwrap();
        handle.await.unwrap();
        assert_eq!(requests[0]["status"], "in_progress");
        assert_eq!(requests[1]["status"], "completed");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(requests[1]["output"].as_str().unwrap())
                .unwrap(),
            serde_json::json!({"name":"example","total":36})
        );
        let requests = execution_requests(&server, 2).await;
        assert_eq!(requests.len(), 2, "one terminal persistence");
        for request in requests {
            for key in [
                "model",
                "model_provider",
                "harness",
                "input_tokens",
                "output_tokens",
                "cost",
            ] {
                assert!(request.get(key).is_none(), "unexpected {key}: {request}");
            }
        }
    }

    #[tokio::test]
    async fn execute_cancel_reconciles_and_project_shutdown_reports_one_failure() {
        // A busy script and a hung host call must both stop on cancellation;
        // the actor stays responsive to CancelStep while either runs.
        for (shutdown, script) in [
            (false, "loop {}"),
            (true, "loop {}"),
            (false, "test::hang()"),
            (true, "test::hang()"),
        ] {
            let server = execution_server().await;
            let worker = Arc::new(ScriptWorker::with_host_api(
                crate::script_worker::test_support::hanging_host_api(),
            ));
            let (project, handle) = test_execute_project(&server, Arc::clone(&worker)).await;
            let mut payload = execute_payload();
            payload["script"] = serde_json::json!(script);
            project
                .cast(ProjectMessage::ChannelEvent(msg(
                    "daemon:test",
                    "run_step",
                    payload,
                )))
                .unwrap();
            execution_requests(&server, 1).await;
            if shutdown {
                project
                    .stop_and_wait(
                        Some("test project shutdown".into()),
                        Some(Duration::from_secs(5)),
                    )
                    .await
                    .unwrap();
            } else {
                project
                    .cast(ProjectMessage::CancelStep {
                        step_execution_id: vertebrae_core::fixture_id("execute-attempt"),
                        task_id: vertebrae_core::fixture_id("execute-task"),
                    })
                    .unwrap();
                wait_for_cancellation_read(&server).await;
                project
                    .stop_and_wait(None, Some(Duration::from_secs(5)))
                    .await
                    .unwrap();
            }
            handle.await.unwrap();
            let requests = execution_requests(&server, 1).await;
            assert_eq!(requests.len(), if shutdown { 2 } else { 1 }, "{script}");
            if shutdown {
                assert_eq!(requests[1]["status"], "failed");
                assert!(
                    requests[1]["output"]
                        .as_str()
                        .unwrap()
                        .contains("Cancelled"),
                    "{requests:?}"
                );
                assert!(requests[1].get("model_provider").is_none());
            }
            let recovered = worker
                .admit(
                    vertebrae_core::models::ExecuteConfig {
                        version: 1,
                        script: "42".into(),
                        context: Some(execute_payload()["context"].clone()),
                        output_schema: serde_json::json!({}),
                    },
                    crate::script_worker::test_support::scope(),
                    |_| {},
                )
                .unwrap()
                .settle()
                .await;
            assert!(
                matches!(recovered, StepResult::Completed { output: Some(ref output), .. } if output == "42")
            );
        }
    }

    #[tokio::test]
    async fn project_shutdown_drains_a_settled_result_queued_behind_stop_once() {
        let server = execution_server().await;
        let worker = Arc::new(ScriptWorker::default());
        let (project, handle) = test_execute_project(&server, Arc::clone(&worker)).await;
        let temp = tempfile::tempdir().unwrap();
        let mut state = ProjectSupervisor
            .pre_start(
                project.clone(),
                test_execute_config(&server, worker, temp.path().into()),
            )
            .await
            .unwrap();
        let completion = Arc::new(ScriptCompletion::default());
        // This is the exact handoff milestone before StepFinished can be
        // consumed: the child has joined and recorded its terminal result.
        completion.record(StepResult::Completed {
            exit_code: 0,
            metrics: None,
            output: Some("42".into()),
        });
        state.script_completions.insert(
            vertebrae_core::fixture_id("queued-completion"),
            Arc::clone(&completion),
        );
        ProjectSupervisor
            .post_stop(project.clone(), &mut state)
            .await
            .unwrap();
        let requests = execution_requests(&server, 1).await;
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0]["id"],
            vertebrae_core::fixture_id("queued-completion").as_str()
        );
        assert_eq!(requests[0]["status"], "completed");
        assert_eq!(requests[0]["output"], "42");
        // A duplicate shutdown handoff observes the acknowledged receipt.
        state
            .script_completions
            .insert(vertebrae_core::fixture_id("queued-completion"), completion);
        ProjectSupervisor
            .post_stop(project.clone(), &mut state)
            .await
            .unwrap();
        assert_eq!(execution_requests(&server, 1).await.len(), 1);
        assert!(state.script_completions.is_empty());
        project
            .stop_and_wait(None, Some(Duration::from_secs(5)))
            .await
            .unwrap();
        handle.await.unwrap();
    }

    // ===== Test helpers =====

    /// Build a PhoenixMessage for testing.
    #[test]
    fn run_step_session_parses_new_resume_and_absent() {
        let base = serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-1"),
            "task_id": vertebrae_core::fixture_id("task-1"),
            "step_type": "llm_inference",
            "prompt": "work",
        });
        let config =
            build_step_config_from_payload(&parse_run_step_payload(&base).unwrap()).unwrap();
        assert_eq!(config.session, None);

        let mut new = base.clone();
        new["session"] = serde_json::json!({"mode": "new"});
        let config =
            build_step_config_from_payload(&parse_run_step_payload(&new).unwrap()).unwrap();
        assert_eq!(config.session, Some(StepSession::New));

        let mut resume = base.clone();
        resume["session"] = serde_json::json!({"mode": "resume", "resume_id": "native-1"});
        let config =
            build_step_config_from_payload(&parse_run_step_payload(&resume).unwrap()).unwrap();
        assert_eq!(
            config.session,
            Some(StepSession::Resume {
                resume_id: "native-1".into()
            })
        );

        let mut fork = base.clone();
        fork["session"] = serde_json::json!({"mode": "fork", "resume_id": "native-1"});
        let config =
            build_step_config_from_payload(&parse_run_step_payload(&fork).unwrap()).unwrap();
        assert_eq!(
            config.session,
            Some(StepSession::Fork {
                resume_id: "native-1".into()
            })
        );
    }

    #[test]
    fn run_step_session_rejects_malformed_or_misplaced_sessions() {
        let base = serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-1"),
            "task_id": vertebrae_core::fixture_id("task-1"),
            "step_type": "llm_inference",
            "prompt": "work",
        });
        for session in [
            serde_json::json!({"mode": "fork"}),
            serde_json::json!({"mode": "resume"}),
            serde_json::json!({"resume_id": "native-1"}),
        ] {
            let mut payload = base.clone();
            payload["session"] = session.clone();
            assert!(
                parse_run_step_payload(&payload).is_err(),
                "session {session} must not parse"
            );
        }

        for mode in ["resume", "fork"] {
            let mut blank = base.clone();
            blank["session"] = serde_json::json!({"mode": mode, "resume_id": " "});
            assert!(
                build_step_config_from_payload(&parse_run_step_payload(&blank).unwrap())
                    .unwrap_err()
                    .contains(&format!(
                        "session mode '{mode}' requires a non-empty resume_id"
                    ))
            );
        }

        let mut structured = base.clone();
        structured["step_type"] = serde_json::json!("structured_inference");
        structured["session"] = serde_json::json!({"mode": "new"});
        assert!(
            build_step_config_from_payload(&parse_run_step_payload(&structured).unwrap())
                .unwrap_err()
                .contains("named session")
        );

        let mut execute = execute_payload();
        execute["session"] = serde_json::json!({"mode": "new"});
        assert!(
            parse_run_step_payload(&execute)
                .unwrap_err()
                .contains("omit session")
        );
    }

    /// Fake Claude Code CLI: records its argv, then answers like the real
    /// one in one-shot or stream-json mode. The conversation id is the
    /// `--session-id` or `--resume=` value it was launched with. While a
    /// `hold` file exists in `dir`, a stream-json turn marks `turn-started`
    /// and waits for the test to remove `hold`.
    fn fake_claude(dir: &std::path::Path, args_file: &std::path::Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("claude");
        std::fs::write(
            &path,
            format!(
                r#"#!/bin/sh
printf '%s\n' "$@" > '{args}'
sid=one-shot-session
source=
persistent=0
prev=
for arg in "$@"; do
  case "$arg" in
    --resume=*) source="${{arg#--resume=}}"; sid="$source" ;;
    --input-format) persistent=1 ;;
  esac
  if [ "$prev" = "--session-id" ]; then sid="$arg"; fi
  prev="$arg"
done
if [ "$source" = missing-conversation ]; then
  printf '%s\n' '{{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["No conversation found with session ID: missing-conversation"]}}'
  exit 1
fi
init='{{"type":"system","subtype":"init","session_id":"'"$sid"'","model":"sonnet"}}'
result='{{"type":"result","subtype":"success","result":"done"}}'
if [ "$persistent" -eq 0 ]; then
  printf '%s\n%s\n' "$init" "$result"
  exit 0
fi
initialized=0
while IFS= read -r _; do
  if [ "$initialized" -eq 0 ]; then printf '%s\n' "$init"; initialized=1; fi
  if [ -f '{hold}' ]; then
    : > '{started}'
    while [ -f '{hold}' ]; do sleep 0.02; done
  fi
  printf '%s\n' "$result"
done
"#,
                args = args_file.display(),
                hold = dir.join("hold").display(),
                started = dir.join("turn-started").display(),
            ),
        )
        .unwrap();
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).unwrap();
        path
    }

    async fn provider_execution_server() -> wiremock::MockServer {
        provider_execution_server_with_logs(|_| {}).await
    }

    async fn provider_execution_server_with_logs(
        on_log: impl Fn(&wiremock::Request) + Send + Sync + 'static,
    ) -> wiremock::MockServer {
        use wiremock::{
            Mock,
            matchers::{method, path},
        };

        let server = session_log_server(on_log).await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(acknowledge_execution)
            .with_priority(2)
            .mount(&server)
            .await;
        server
    }

    async fn session_log_server(
        on_log: impl Fn(&wiremock::Request) + Send + Sync + 'static,
    ) -> wiremock::MockServer {
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{body_string_contains, method, path},
        };
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("create_session_log"))
            .respond_with(move |request: &wiremock::Request| {
                on_log(request);
                ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({"data":{"create_session_log":{"id":vertebrae_core::fixture_id("log-1")}}}),
                )
            })
            .with_priority(1)
            .mount(&server)
            .await;
        server
    }

    /// Spawns a project whose Claude binary is the fake CLI.
    async fn fake_claude_project(
        temp: &tempfile::TempDir,
        server: &wiremock::MockServer,
    ) -> (
        ActorRef<ProjectMessage>,
        ractor::concurrency::JoinHandle<()>,
    ) {
        let executable = fake_claude(temp.path(), &temp.path().join("args.txt"));
        let mut config = test_execute_config(
            server,
            Arc::new(ScriptWorker::default()),
            temp.path().join("receipts"),
        );
        let mut capabilities = (*config.capabilities).clone();
        capabilities.provider_binaries.anthropic = Some(executable);
        capabilities.shell_path = std::env::var("PATH").unwrap_or_default();
        config.capabilities = Arc::new(capabilities);
        config.project_root = temp.path().to_path_buf();
        Actor::spawn(None, ProjectSupervisor, config).await.unwrap()
    }

    fn claude_step_payload(id: &str, session: Option<serde_json::Value>) -> serde_json::Value {
        let mut payload = serde_json::json!({
            "id": vertebrae_core::fixture_id(id),
            "task_id": vertebrae_core::fixture_id("session-task"),
            "project_id": vertebrae_core::fixture_id("execute-project"),
            "step_type": "llm_inference",
            "harness": "claude",
            "prompt": "do the work",
        });
        if let Some(session) = session {
            payload["session"] = session;
        }
        payload
    }

    async fn wait_for_cancellation_read(server: &wiremock::MockServer) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if server
                    .received_requests()
                    .await
                    .unwrap()
                    .iter()
                    .any(|request| {
                        let body: serde_json::Value = request.body_json().unwrap();
                        body["query"].as_str().unwrap().contains("GetExecution")
                    })
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("cancellation was not reconciled");
    }

    /// Ordered `updateStepExecution` variables, once `done` accepts them.
    async fn execution_updates(
        server: &wiremock::MockServer,
        done: impl Fn(&[serde_json::Value]) -> bool,
    ) -> Vec<serde_json::Value> {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let updates: Vec<serde_json::Value> = server
                    .received_requests()
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|request| {
                        serde_json::from_slice::<serde_json::Value>(&request.body).unwrap()
                    })
                    .filter(|body| {
                        body["query"]
                            .as_str()
                            .is_some_and(|query| query.contains("update_step_execution"))
                    })
                    .map(|body| body["variables"].clone())
                    .collect();
                if done(&updates) {
                    return updates;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("expected execution updates did not arrive")
    }

    /// Runs one Claude `llm_inference` step against the fake CLI and returns
    /// the ordered `updateStepExecution` variables and the CLI's argv.
    async fn run_claude_step(
        session: Option<serde_json::Value>,
    ) -> (Vec<serde_json::Value>, String) {
        let temp = tempfile::TempDir::new().unwrap();
        let server = provider_execution_server().await;
        let (project, handle) = fake_claude_project(&temp, &server).await;
        project
            .cast(ProjectMessage::ChannelEvent(msg(
                "daemon:test",
                "run_step",
                claude_step_payload("session-attempt", session),
            )))
            .unwrap();
        let updates = execution_updates(&server, |updates| {
            updates
                .iter()
                .any(|update| update["status"] != "in_progress")
        })
        .await;
        project
            .stop_and_wait(None, Some(Duration::from_secs(5)))
            .await
            .unwrap();
        handle.await.unwrap();
        let args = std::fs::read_to_string(temp.path().join("args.txt")).unwrap();
        (updates, args)
    }

    #[cfg(unix)]
    mod acp;
    #[cfg(unix)]
    mod startup;

    async fn wait_for_file(path: &std::path::Path) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !path.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{} was not created", path.display()));
    }

    /// With the first step's turn held open, dispatches a resume of
    /// `resume_id` and returns the second step's updates once it settles.
    async fn resume_while_held(
        temp: &tempfile::TempDir,
        server: &wiremock::MockServer,
        project: &ActorRef<ProjectMessage>,
        resume_id: &str,
    ) -> Vec<serde_json::Value> {
        project
            .cast(ProjectMessage::ChannelEvent(msg(
                "daemon:test",
                "run_step",
                claude_step_payload(
                    "second-attempt",
                    Some(serde_json::json!({"mode": "resume", "resume_id": resume_id})),
                ),
            )))
            .unwrap();
        execution_updates(server, |updates| {
            updates
                .iter()
                .any(|update| update["id"] == vertebrae_core::fixture_id("second-attempt").as_str())
        })
        .await;
        std::fs::remove_file(temp.path().join("hold")).unwrap();
        let updates = execution_updates(server, |updates| {
            updates.iter().any(|update| {
                update["id"] == vertebrae_core::fixture_id("first-attempt").as_str()
                    && update["status"] == "completed"
            })
        })
        .await;
        updates
            .into_iter()
            .filter(|update| update["id"] == vertebrae_core::fixture_id("second-attempt").as_str())
            .collect()
    }

    fn assert_rejected_as_busy(second: &[serde_json::Value]) {
        assert_eq!(second.len(), 1, "{second:?}");
        assert_eq!(second[0]["status"], "failed");
        assert!(
            second[0]["output"]
                .as_str()
                .is_some_and(|output| output.contains(&format!(
                    "already running a turn in execution {}",
                    vertebrae_core::fixture_id("first-attempt")
                ))),
            "{second:?}"
        );
    }

    #[tokio::test]
    async fn concurrent_resume_of_a_busy_session_fails_without_starting_a_turn() {
        let temp = tempfile::TempDir::new().unwrap();
        let server = provider_execution_server().await;
        let (project, handle) = fake_claude_project(&temp, &server).await;
        std::fs::write(temp.path().join("hold"), "").unwrap();
        project
            .cast(ProjectMessage::ChannelEvent(msg(
                "daemon:test",
                "run_step",
                claude_step_payload(
                    "first-attempt",
                    Some(serde_json::json!({"mode": "resume", "resume_id": "held-conversation"})),
                ),
            )))
            .unwrap();
        wait_for_file(&temp.path().join("turn-started")).await;
        let second = resume_while_held(&temp, &server, &project, "held-conversation").await;
        project
            .stop_and_wait(None, Some(Duration::from_secs(5)))
            .await
            .unwrap();
        handle.await.unwrap();
        assert_rejected_as_busy(&second);
    }

    #[tokio::test]
    async fn resume_of_a_session_whose_creator_is_still_running_fails() {
        let temp = tempfile::TempDir::new().unwrap();
        let server = provider_execution_server().await;
        let (project, handle) = fake_claude_project(&temp, &server).await;
        std::fs::write(temp.path().join("hold"), "").unwrap();
        project
            .cast(ProjectMessage::ChannelEvent(msg(
                "daemon:test",
                "run_step",
                claude_step_payload("first-attempt", Some(serde_json::json!({"mode": "new"}))),
            )))
            .unwrap();
        let updates = execution_updates(&server, |updates| {
            updates
                .iter()
                .any(|update| update["native_session_id"].is_string())
        })
        .await;
        let native_id = native_session_ids(&updates)[0].to_string();
        wait_for_file(&temp.path().join("turn-started")).await;
        let second = resume_while_held(&temp, &server, &project, &native_id).await;
        project
            .stop_and_wait(None, Some(Duration::from_secs(5)))
            .await
            .unwrap();
        handle.await.unwrap();
        assert_rejected_as_busy(&second);
    }

    fn native_session_ids(updates: &[serde_json::Value]) -> Vec<&str> {
        updates
            .iter()
            .filter_map(|update| update["native_session_id"].as_str())
            .collect()
    }

    #[tokio::test]
    async fn step_without_a_session_keeps_the_one_shot_launch() {
        let (updates, args) = run_claude_step(None).await;
        assert_eq!(
            updates.last().unwrap()["status"],
            "completed",
            "{updates:?}"
        );
        assert!(native_session_ids(&updates).is_empty(), "{updates:?}");
        assert!(args.contains("--print\ndo the work\n"), "{args}");
        assert!(!args.contains("--session-id"), "{args}");
        assert!(!args.contains("--resume="), "{args}");
    }

    #[tokio::test]
    async fn new_session_step_reports_its_engine_chosen_id_before_completion() {
        let (updates, args) = run_claude_step(Some(serde_json::json!({"mode": "new"}))).await;
        let completed = updates
            .iter()
            .position(|update| update["status"] == "completed")
            .unwrap_or_else(|| panic!("step must complete: {updates:?}"));
        let reported = updates
            .iter()
            .position(|update| update["native_session_id"].is_string())
            .unwrap_or_else(|| panic!("native id must be reported: {updates:?}"));
        assert!(reported < completed, "{updates:?}");
        assert_eq!(updates[reported]["status"], "in_progress");
        let native_id = updates[reported]["native_session_id"].as_str().unwrap();
        assert!(uuid::Uuid::parse_str(native_id).is_ok(), "{native_id}");
        assert!(
            args.contains(&format!("--session-id\n{native_id}\n")),
            "{args}"
        );
        assert!(args.contains("--input-format\nstream-json\n"), "{args}");
    }

    #[tokio::test]
    async fn resume_session_step_continues_and_reports_the_bound_id() {
        let (updates, args) = run_claude_step(Some(
            serde_json::json!({"mode": "resume", "resume_id": "bound-conversation"}),
        ))
        .await;
        assert_eq!(
            updates.last().unwrap()["status"],
            "completed",
            "{updates:?}"
        );
        assert_eq!(native_session_ids(&updates), vec!["bound-conversation"]);
        assert!(args.contains("--resume=bound-conversation\n"), "{args}");
        assert!(!args.contains("--session-id"), "{args}");
        assert!(!args.contains("--append-system-prompt"), "{args}");
    }

    #[tokio::test]
    async fn resume_of_an_unknown_session_fails_instead_of_starting_fresh() {
        let (updates, args) = run_claude_step(Some(
            serde_json::json!({"mode": "resume", "resume_id": "missing-conversation"}),
        ))
        .await;
        let terminal = updates.last().unwrap();
        assert_eq!(terminal["status"], "failed", "{updates:?}");
        assert!(
            terminal["output"].as_str().is_some_and(|output| {
                output.contains("provider session not found")
                    && output.contains("No conversation found")
            }),
            "{terminal}"
        );
        assert!(native_session_ids(&updates).is_empty(), "{updates:?}");
        assert!(args.contains("--resume=missing-conversation\n"), "{args}");
        assert!(!args.contains("--session-id"), "{args}");
    }

    #[tokio::test]
    async fn fork_session_step_branches_the_source_and_reports_its_new_id() {
        let (updates, args) = run_claude_step(Some(
            serde_json::json!({"mode": "fork", "resume_id": "source-conversation"}),
        ))
        .await;
        assert_eq!(
            updates.last().unwrap()["status"],
            "completed",
            "{updates:?}"
        );
        let native_ids = native_session_ids(&updates);
        assert_eq!(native_ids.len(), 1, "{updates:?}");
        let forked = native_ids[0];
        assert!(uuid::Uuid::parse_str(forked).is_ok(), "{forked}");
        assert!(
            args.contains(&format!(
                "--resume=source-conversation\n--fork-session\n--session-id\n{forked}\n"
            )),
            "{args}"
        );
        assert!(!args.contains("--append-system-prompt"), "{args}");
    }

    #[tokio::test]
    async fn fork_of_an_unknown_session_fails_instead_of_starting_fresh() {
        let (updates, args) = run_claude_step(Some(
            serde_json::json!({"mode": "fork", "resume_id": "missing-conversation"}),
        ))
        .await;
        let terminal = updates.last().unwrap();
        assert_eq!(terminal["status"], "failed", "{updates:?}");
        assert!(
            terminal["output"].as_str().is_some_and(|output| {
                output.contains("provider session not found")
                    && output.contains("No conversation found")
            }),
            "{terminal}"
        );
        assert!(native_session_ids(&updates).is_empty(), "{updates:?}");
        assert!(
            args.contains("--resume=missing-conversation\n--fork-session\n"),
            "{args}"
        );
    }

    #[tokio::test]
    async fn two_forks_of_one_source_run_concurrently() {
        let temp = tempfile::TempDir::new().unwrap();
        let server = provider_execution_server().await;
        let (project, handle) = fake_claude_project(&temp, &server).await;
        let fork = serde_json::json!({"mode": "fork", "resume_id": "source-conversation"});
        std::fs::write(temp.path().join("hold"), "").unwrap();
        let started = temp.path().join("turn-started");
        for id in ["first-fork", "second-fork"] {
            project
                .cast(ProjectMessage::ChannelEvent(msg(
                    "daemon:test",
                    "run_step",
                    claude_step_payload(id, Some(fork.clone())),
                )))
                .unwrap();
            // Each fork's turn is in flight before the next is dispatched.
            wait_for_file(&started).await;
            std::fs::remove_file(&started).unwrap();
        }
        std::fs::remove_file(temp.path().join("hold")).unwrap();
        let updates = execution_updates(&server, |updates| {
            ["first-fork", "second-fork"].iter().all(|id| {
                updates.iter().any(|update| {
                    update["id"] == vertebrae_core::fixture_id(id).as_str()
                        && update["status"] == "completed"
                })
            })
        })
        .await;
        project
            .stop_and_wait(None, Some(Duration::from_secs(5)))
            .await
            .unwrap();
        handle.await.unwrap();
        assert!(
            updates.iter().all(|update| update["status"] != "failed"),
            "{updates:?}"
        );
        let mut native_ids = native_session_ids(&updates);
        native_ids.sort_unstable();
        native_ids.dedup();
        assert_eq!(native_ids.len(), 2, "{updates:?}");
        assert!(!native_ids.contains(&"source-conversation"), "{updates:?}");
    }

    fn msg(topic: &str, event: &str, payload: serde_json::Value) -> PhoenixMessage {
        PhoenixMessage {
            join_ref: None,
            msg_ref: None,
            topic: topic.to_string(),
            event: event.to_string(),
            payload,
        }
    }

    // ===== classify_project_event tests =====

    #[test]
    fn classify_task_created() {
        let m = msg(
            "project:proj-1",
            "task_created",
            serde_json::json!({"id": vertebrae_core::fixture_id("t1")}),
        );
        assert_eq!(
            classify_project_event(&m),
            ProjectAction::TaskEvent {
                event: "task_created".to_string()
            }
        );
    }

    #[test]
    fn classify_task_updated() {
        let m = msg(
            "project:proj-1",
            "task_updated",
            serde_json::json!({"id": vertebrae_core::fixture_id("t1")}),
        );
        assert_eq!(
            classify_project_event(&m),
            ProjectAction::TaskEvent {
                event: "task_updated".to_string()
            }
        );
    }

    #[test]
    fn classify_task_deleted() {
        let m = msg(
            "project:proj-1",
            "task_deleted",
            serde_json::json!({"id": vertebrae_core::fixture_id("t1")}),
        );
        assert_eq!(
            classify_project_event(&m),
            ProjectAction::TaskEvent {
                event: "task_deleted".to_string()
            }
        );
    }

    #[test]
    fn classify_workflow_updated() {
        let m = msg(
            "project:proj-1",
            "workflow_updated",
            serde_json::json!({"id": vertebrae_core::fixture_id("w1")}),
        );
        assert_eq!(
            classify_project_event(&m),
            ProjectAction::WorkflowEvent {
                event: "workflow_updated".to_string()
            }
        );
    }

    #[test]
    fn classify_workflow_assigned() {
        let m = msg(
            "project:proj-1",
            "workflow_assigned",
            serde_json::json!({"task_id": vertebrae_core::fixture_id("t1")}),
        );
        assert_eq!(
            classify_project_event(&m),
            ProjectAction::WorkflowEvent {
                event: "workflow_assigned".to_string()
            }
        );
    }

    #[test]
    fn classify_step_started() {
        let m = msg(
            "project:proj-1",
            "step_started",
            serde_json::json!({"step_id": vertebrae_core::fixture_id("s1")}),
        );
        assert_eq!(
            classify_project_event(&m),
            ProjectAction::StepEvent {
                event: "step_started".to_string()
            }
        );
    }

    #[test]
    fn classify_step_completed() {
        let m = msg(
            "project:proj-1",
            "step_completed",
            serde_json::json!({"step_id": vertebrae_core::fixture_id("s1")}),
        );
        assert_eq!(
            classify_project_event(&m),
            ProjectAction::StepEvent {
                event: "step_completed".to_string()
            }
        );
    }

    #[test]
    fn classify_unknown_event() {
        let m = msg("project:proj-1", "custom_event", serde_json::json!({}));
        assert_eq!(
            classify_project_event(&m),
            ProjectAction::Unknown {
                event: "custom_event".to_string()
            }
        );
    }

    #[test]
    fn classify_empty_event_name() {
        let m = msg("project:proj-1", "", serde_json::json!({}));
        assert_eq!(
            classify_project_event(&m),
            ProjectAction::Unknown {
                event: "".to_string()
            }
        );
    }

    // ===== ProjectConfig tests =====

    fn test_services() -> Arc<GraphqlClient> {
        use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};

        let config = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "test-token".to_string(),
            "test-project".to_string(),
        );
        let client = Arc::new(GraphqlClient::new(config));
        client
    }

    #[test]
    fn project_config_debug_format() {
        let config = ProjectConfig {
            receipt_dir: PathBuf::new(),
            script_worker: Arc::new(ScriptWorker::default()),
            harness_startups: Arc::default(),
            project_id: "proj-123".to_string(),
            services: test_services(),
            project_root: PathBuf::from("/home/user/project"),
            capabilities: Arc::new(crate::capabilities::DaemonCapabilities {
                harnesses: HashMap::new(),
                provider_binaries: crate::helpers::ProviderBinaries {
                    anthropic: Some(PathBuf::from("/usr/local/bin/claude")),
                    openai: Some(PathBuf::from("/usr/local/bin/codex")),
                },
                shell_path: "/usr/local/bin:/usr/bin:/bin".to_string(),
                installed_skills_roots: Vec::new(),
                installed_skills_diagnostic: None,
                claude_plugin_dir: vertebrae_installer::ClaudePluginDirResolution {
                    plugin_root: None,
                    warning: None,
                },
                typesafe_api_key: None,
                typesafe_api_key_secret: None,
                typesafe_base_url: None,
                typesafe_url: None,
                provider_config_path: None,
                provider_profiles: Default::default(),
            }),
        };
        let debug = format!("{:?}", config);
        assert!(debug.contains("proj-123"));
        assert!(debug.contains("GraphqlClient"));
        assert!(debug.contains("/home/user/project"));
    }

    // ===== ProjectMessage debug tests =====

    #[test]
    fn project_message_debug_channel_event() {
        let m = msg("project:proj-1", "task_created", serde_json::json!({}));
        let pm = ProjectMessage::ChannelEvent(m);
        let debug = format!("{:?}", pm);
        assert!(debug.contains("ChannelEvent"));
        assert!(debug.contains("project:proj-1"));
        assert!(debug.contains("task_created"));
    }

    #[test]
    fn project_message_debug_execute_step() {
        let pm = ProjectMessage::ExecuteStep {
            execution_id: "exec-789".to_string(),
            task_id: "task-xyz".to_string(),
            step_config: Box::new(StepConfig {
                harness: None,
                prompt: Some("Implement feature".to_string()),
                state: None,
                questions: None,
                execution_kind: ExecutionKind::LlmInference,
                agent_config: AgentConfig::new().with_model("claude-sonnet-4-20250514"),
                agents: Vec::new(),
                skills: Vec::new(),
                verbose_daemon_logging: false,
                session: None,
            }),
            worktree: None,
        };
        let debug = format!("{:?}", pm);
        assert!(debug.contains("ExecuteStep"));
        assert!(debug.contains("exec-789"));
        assert!(debug.contains("task-xyz"));
        assert!(debug.contains("Implement feature"));
    }

    #[test]
    fn project_message_debug_cancel_step() {
        let pm = ProjectMessage::CancelStep {
            step_execution_id: "exec-cancel-1".to_string(),
            task_id: "task-abc".to_string(),
        };
        let debug = format!("{:?}", pm);
        assert!(debug.contains("CancelStep"));
        assert!(debug.contains("exec-cancel-1"));
        assert!(debug.contains("task-abc"));
    }

    #[test]
    fn project_message_debug_step_finished_completed() {
        let pm = ProjectMessage::StepFinished {
            execution_id: "exec-123".to_string(),
            task_id: "task-abc".to_string(),
            result: StepResult::Completed {
                exit_code: 0,
                metrics: None,
                output: None,
            },
        };
        let debug = format!("{:?}", pm);
        assert!(debug.contains("StepFinished"));
        assert!(debug.contains("exec-123"));
        assert!(debug.contains("task-abc"));
        assert!(debug.contains("Completed"));
    }

    #[test]
    fn project_message_debug_step_finished_completed_with_output() {
        let pm = ProjectMessage::StepFinished {
            execution_id: "exec-out-1".to_string(),
            task_id: "task-out-1".to_string(),
            result: StepResult::Completed {
                exit_code: 0,
                metrics: None,
                output: Some("Task completed successfully".to_string()),
            },
        };
        let debug = format!("{:?}", pm);
        assert!(debug.contains("Completed"));
        assert!(debug.contains("Task completed successfully"));
    }

    #[test]
    fn project_message_debug_step_finished_failed() {
        let pm = ProjectMessage::StepFinished {
            execution_id: "exec-456".to_string(),
            task_id: "task-def".to_string(),
            result: StepResult::failed(Some(1), "process crashed"),
        };
        let debug = format!("{:?}", pm);
        assert!(debug.contains("StepFinished"));
        assert!(debug.contains("exec-456"));
        assert!(debug.contains("task-def"));
        assert!(debug.contains("Failed"));
        assert!(debug.contains("process crashed"));
    }

    #[test]
    fn project_message_debug_shutdown() {
        let pm = ProjectMessage::Shutdown;
        let debug = format!("{:?}", pm);
        assert_eq!(debug, "Shutdown");
    }

    // ===== RunStepPayload tests =====

    #[test]
    fn parse_run_step_full_payload() {
        let payload = serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-uuid-1"),
            "task_id": vertebrae_core::fixture_id("task-uuid-1"),
            "prompt": "Implement the feature",
            "agents": ["agent1"],
            "skills": ["skill1", "skill2"],
            "agent_config": {"model": "claude-opus-4-20250514"}
        });

        let result = parse_run_step_payload(&payload).unwrap();
        assert_eq!(result.id, vertebrae_core::fixture_id("exec-uuid-1"));
        assert_eq!(result.task_id, vertebrae_core::fixture_id("task-uuid-1"));
        assert_eq!(result.prompt.as_deref(), Some("Implement the feature"));
        assert_eq!(result.agents, vec!["agent1"]);
        assert_eq!(result.skills, vec!["skill1", "skill2"]);
        assert_eq!(
            result.agent_config.get("model").and_then(|v| v.as_str()),
            Some("claude-opus-4-20250514")
        );
        assert_eq!(result.harness, None);
    }

    #[test]
    fn run_step_harness_accepts_exact_values_and_preserves_missing_default() {
        assert_eq!(parse_payload_harness(None).unwrap(), None);
        assert_eq!(
            parse_payload_harness(Some(&serde_json::Value::Null)).unwrap(),
            None
        );
        let absent = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-no-harness"),
            "task_id": vertebrae_core::fixture_id("task-1")
        }))
        .unwrap();
        assert_eq!(absent.harness, None);
        let explicit_null = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-null-harness"),
            "task_id": vertebrae_core::fixture_id("task-1"),
            "harness": null
        }))
        .unwrap();
        assert_eq!(explicit_null.harness, Some(serde_json::Value::Null));
        for (wire, harness) in [
            ("claude", StepHarness::Claude),
            ("codex", StepHarness::Codex),
            ("typesafe", StepHarness::Typesafe),
            ("acp", StepHarness::Acp),
        ] {
            assert_eq!(
                parse_payload_harness(Some(&serde_json::json!(wire))).unwrap(),
                Some(harness)
            );
        }
    }

    #[test]
    fn run_step_unknown_or_malformed_harness_is_decoded_then_rejected() {
        // The daemon supervisor must be able to route unknown selector strings
        // to the project supervisor so it can fail the execution explicitly.
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-invalid-harness"),
            "task_id": vertebrae_core::fixture_id("task-1"),
            "harness": "openai"
        }))
        .expect("raw harness selectors must survive daemon routing");
        let error = parse_payload_harness(payload.harness.as_ref()).unwrap_err();
        assert!(
            error.contains("unsupported step harness 'openai'"),
            "{error}"
        );
        assert!(
            error.contains("'claude', 'codex', 'typesafe', or 'acp'"),
            "{error}"
        );

        let error =
            parse_payload_harness(Some(&serde_json::json!({"name": "claude"}))).unwrap_err();
        assert!(error.contains("expected a string, got object"), "{error}");
    }

    #[test]
    fn step_type_remains_authoritative_for_harness_capabilities() {
        assert!(
            validate_step_harness_compatibility(Some("llm_inference"), Some(StepHarness::Typesafe))
                .unwrap_err()
                .contains("only supports step type 'structured_inference'")
        );
        assert!(
            validate_step_harness_compatibility(
                Some("structured_inference"),
                Some(StepHarness::Claude)
            )
            .unwrap_err()
            .contains("selected 'claude' harness")
        );
        assert!(
            validate_step_harness_compatibility(
                Some("structured_inference"),
                Some(StepHarness::Typesafe)
            )
            .is_ok()
        );

        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-mode"),
            "task_id": vertebrae_core::fixture_id("task-1"),
            "step_type": "llm_inference",
            "harness": "claude"
        }))
        .unwrap();
        let config = build_step_config_from_payload(&payload).unwrap();
        assert!(!config.execution_kind.is_structured_inference());
        assert_eq!(config.harness, Some(StepHarness::Claude));

        let unsupported = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-mode-unsupported"),
            "task_id": vertebrae_core::fixture_id("task-1"),
            "step_type": "llm_inference",
            "harness": "typesafe"
        }))
        .unwrap();
        assert!(
            build_step_config_from_payload(&unsupported)
                .unwrap_err()
                .contains("only supports step type 'structured_inference'")
        );

        let structured = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-mode-structured"),
            "task_id": vertebrae_core::fixture_id("task-1"),
            "step_type": "structured_inference",
            "harness": "typesafe",
            "state": {"title": "resolved"},
            "questions": {"ready": {"type": "noul", "instructions": "Ready?"}}
        }))
        .unwrap();
        let config = build_step_config_from_payload(&structured).unwrap();
        assert!(config.execution_kind.is_structured_inference());
        assert_eq!(config.harness, Some(StepHarness::Typesafe));
    }

    #[test]
    fn parse_run_step_minimal_payload() {
        let payload = serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-uuid-2"),
            "task_id": vertebrae_core::fixture_id("task-uuid-2")
        });

        let result = parse_run_step_payload(&payload).unwrap();
        assert_eq!(result.id, vertebrae_core::fixture_id("exec-uuid-2"));
        assert_eq!(result.task_id, vertebrae_core::fixture_id("task-uuid-2"));
        assert!(result.prompt.is_none());
        assert!(result.agents.is_empty());
        assert!(result.skills.is_empty());
        assert_eq!(result.agent_config, serde_json::Value::Null);
        assert!(should_dispatch_run_step(&result));
    }

    #[test]
    fn structured_inference_payload_keeps_resolved_state_and_questions() {
        let payload = serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-structured"),
            "task_id": vertebrae_core::fixture_id("task-structured"),
            "state": {"title": "resolved", "labels": ["bug"]},
            "questions": {
                "urgent": {"type": "noul", "instructions": "Urgent?", "criteria": {}},
                "kind": {"type": "choice", "instructions": "Kind?", "criteria": {"bug": "Bug"}},
                "score": {"type": "score", "instructions": "Score?", "criteria": ["low", "high"]}
            },
            "agent_config": {"provider": "typesafe", "model": "jev"}
        });
        let parsed = parse_run_step_payload(&payload).unwrap();
        let config = build_step_config_from_payload(&parsed).unwrap();
        assert!(config.execution_kind.is_structured_inference());
        assert!(config.prompt.is_none());
        assert_eq!(config.state, Some(payload["state"].clone()));
        assert_eq!(
            config.questions,
            Some(serde_json::from_value(payload["questions"].clone()).unwrap())
        );
    }

    #[test]
    fn unparseable_agent_config_fails_instead_of_defaulting() {
        for agent_config in [
            serde_json::json!({"provider": "not a provider id"}),
            serde_json::json!({"model": 42}),
            serde_json::json!("opaque"),
        ] {
            let payload = parse_run_step_payload(&serde_json::json!({
                "id": vertebrae_core::fixture_id("exec-bad-config"),
                "task_id": vertebrae_core::fixture_id("task-bad-config"),
                "prompt": "work",
                "agent_config": agent_config
            }))
            .unwrap();

            let error = build_step_config_from_payload(&payload)
                .expect_err("malformed agent_config must fail the execution");
            assert!(error.contains("invalid agent_config"), "{error}");
        }
    }

    #[test]
    fn custom_provider_id_survives_payload_parsing() {
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-custom"),
            "task_id": vertebrae_core::fixture_id("task-custom"),
            "prompt": "work",
            "harness": "claude",
            "agent_config": {"provider": "openrouter", "model": "moonshotai/kimi-k2"}
        }))
        .unwrap();

        let config = build_step_config_from_payload(&payload).unwrap();
        assert_eq!(
            config.agent_config.provider,
            Some(ProviderId::new("openrouter").unwrap())
        );
    }

    #[test]
    fn typesafe_provider_marks_incomplete_structured_payload_for_preflight() {
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-structured-incomplete"),
            "task_id": vertebrae_core::fixture_id("task-structured"),
            "agent_config": {"provider": "typesafe", "model": "jev"}
        }))
        .unwrap();

        let config = build_step_config_from_payload(&payload).unwrap();

        assert!(config.execution_kind.is_structured_inference());
        assert!(config.state.is_none());
        assert!(config.questions.is_none());
    }

    #[test]
    fn finish_run_step_payload_is_not_dispatchable() {
        let payload = serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-finish"),
            "task_id": vertebrae_core::fixture_id("task-finish"),
            "step_type": "finish"
        });

        let result = parse_run_step_payload(&payload).unwrap();
        assert_eq!(result.step_type.as_deref(), Some("finish"));
        assert!(!should_dispatch_run_step(&result));
    }

    #[test]
    fn parse_run_step_missing_required_field() {
        let payload = serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-uuid-3")
            // missing task_id
        });

        let result = parse_run_step_payload(&payload);
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .contains("Failed to parse run_step payload")
        );
    }

    #[test]
    fn parse_run_step_ignores_unknown_fields() {
        let payload = serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-uuid-4"),
            "task_id": vertebrae_core::fixture_id("task-uuid-4"),
            "workflow_id": vertebrae_core::fixture_id("wf-uuid-4"),
            "step_name": "deploy",
            "status": "pending",
            "goal": "Deploy to production",
            "context": {"title": "Some task"},
            "unexpected_field": true,
            "persistence_options": {"artifact": {"logical_name": "result"}},
            "transitions_to": [vertebrae_core::fixture_id("next-step")]
        });

        let result = parse_run_step_payload(&payload).unwrap();
        assert_eq!(result.id, vertebrae_core::fixture_id("exec-uuid-4"));
    }

    // ===== CancelStepPayload tests =====

    #[test]
    fn parse_cancel_step_payload_success() {
        let payload = serde_json::json!({
            "step_execution_id": vertebrae_core::fixture_id("exec-uuid-cancel"),
            "task_id": vertebrae_core::fixture_id("task-uuid-cancel")
        });

        let result = parse_cancel_step_payload(&payload).unwrap();
        assert_eq!(
            result.step_execution_id,
            vertebrae_core::fixture_id("exec-uuid-cancel")
        );
        assert_eq!(
            result.task_id,
            vertebrae_core::fixture_id("task-uuid-cancel")
        );
    }

    #[test]
    fn parse_cancel_step_payload_missing_field() {
        let payload = serde_json::json!({
            "step_execution_id": vertebrae_core::fixture_id("exec-uuid-cancel")
            // missing task_id
        });

        let result = parse_cancel_step_payload(&payload);
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .contains("Failed to parse cancel_step payload")
        );
    }

    // ===== classify_project_event tests for run_step/cancel_step =====

    #[test]
    fn classify_run_step_event() {
        let m = msg("project:proj-1", "run_step", serde_json::json!({}));
        assert_eq!(classify_project_event(&m), ProjectAction::RunStep);
    }

    #[test]
    fn classify_cancel_step_event() {
        let m = msg("project:proj-1", "cancel_step", serde_json::json!({}));
        assert_eq!(classify_project_event(&m), ProjectAction::CancelStep);
    }

    #[test]
    fn classify_task_run_completion_as_task_event() {
        let m = msg(
            "project:proj-1",
            "task_run_completed",
            serde_json::json!({"task_id": vertebrae_core::fixture_id("task-1")}),
        );
        assert_eq!(
            classify_project_event(&m),
            ProjectAction::TaskEvent {
                event: "task_run_completed".to_string()
            }
        );
    }

    // ===== build_step_config_from_payload tests =====

    #[test]
    fn build_step_config_passes_prompt_through_directly() {
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-1"),
            "task_id": vertebrae_core::fixture_id("task-1"),
            "prompt": "Implement JWT token validation\n\n## Task Context\n**Title:** JWT Auth",
            "agents": ["reviewer.md", "coder.md"],
            "skills": ["WebSearch", "Read"],
            "agent_config": {
                "model": "claude-opus-4-20250514",
                "max_budget_usd": 10.0,
                "append_system_prompt": "Be thorough",
                "disallowed_tools": ["Bash(rm*)"]
            }
        }))
        .unwrap();

        let config = build_step_config_from_payload(&payload).unwrap();

        assert_eq!(
            config.prompt.as_deref(),
            Some("Implement JWT token validation\n\n## Task Context\n**Title:** JWT Auth")
        );
        assert_eq!(
            config.agent_config.model,
            Some("claude-opus-4-20250514".to_string())
        );
        assert_eq!(config.agent_config.max_budget_usd, Some(10.0));
        assert_eq!(
            config.agent_config.append_system_prompt,
            Some("Be thorough".to_string())
        );
        assert_eq!(
            config.agent_config.disallowed_tools,
            vec!["Bash(rm*)".to_string()]
        );
        assert_eq!(config.agents, vec!["reviewer.md", "coder.md"]);
        assert_eq!(config.skills, vec!["WebSearch", "Read"]);
    }

    #[test]
    fn build_step_config_preserves_execution_settings_from_payload() {
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-settings"),
            "task_id": vertebrae_core::fixture_id("task-settings"),
            "agent_config": {
                "provider": "openai",
                "speed_tier": "fast",
                "personality": "friendly",
                "verbosity": "high"
            }
        }))
        .unwrap();

        let config = build_step_config_from_payload(&payload).unwrap();

        assert_eq!(
            config.agent_config.speed_tier,
            Some(vertebrae_core::SpeedTier::Fast)
        );
        assert_eq!(config.agent_config.personality.as_deref(), Some("friendly"));
        assert_eq!(
            config.agent_config.verbosity,
            Some(vertebrae_core::OutputVerbosity::High)
        );
    }

    #[test]
    fn build_step_config_keeps_omitted_prompt_absent() {
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-2"),
            "task_id": vertebrae_core::fixture_id("task-2")
        }))
        .unwrap();

        let config = build_step_config_from_payload(&payload).unwrap();

        assert_eq!(config.prompt, None);
        assert!(config.agent_config.model.is_none());
        assert!(config.agents.is_empty());
        assert!(config.skills.is_empty());
        assert!(config.agent_config.is_empty());
    }

    #[test]
    fn build_step_config_preserves_when_prompt_is_empty() {
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-3"),
            "task_id": vertebrae_core::fixture_id("task-3"),
            "prompt": ""
        }))
        .unwrap();

        let config = build_step_config_from_payload(&payload).unwrap();
        assert_eq!(config.prompt.as_deref(), Some(""));
    }

    #[test]
    fn build_step_config_model_only_agent_config() {
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-4"),
            "task_id": vertebrae_core::fixture_id("task-4"),
            "agent_config": {"model": "haiku"}
        }))
        .unwrap();

        let config = build_step_config_from_payload(&payload).unwrap();
        assert_eq!(config.agent_config.model, Some("haiku".to_string()));
        assert!(config.agent_config.max_budget_usd.is_none());
    }

    #[test]
    fn build_step_config_with_permission_mode() {
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-5"),
            "task_id": vertebrae_core::fixture_id("task-5"),
            "agent_config": {
                "permission_mode": "plan"
            }
        }))
        .unwrap();

        let config = build_step_config_from_payload(&payload).unwrap();
        assert_eq!(
            config.agent_config.permission_mode,
            Some(vertebrae_core::models::PermissionMode::Plan)
        );
    }

    #[test]
    fn build_step_config_empty_object_agent_config() {
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-6"),
            "task_id": vertebrae_core::fixture_id("task-6"),
            "agent_config": {}
        }))
        .unwrap();

        let config = build_step_config_from_payload(&payload).unwrap();
        assert!(config.agent_config.is_empty());
    }

    // ===== RunStepPayload worktree tests =====

    #[test]
    fn parse_run_step_payload_with_worktree() {
        let payload = serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-wt-1"),
            "task_id": vertebrae_core::fixture_id("task-wt-1"),
            "worktree": "/home/user/code/project-worktree-abc"
        });

        let result = parse_run_step_payload(&payload).unwrap();
        assert_eq!(
            result.worktree.as_deref(),
            Some("/home/user/code/project-worktree-abc")
        );
    }

    #[test]
    fn parse_run_step_payload_without_worktree() {
        let payload = serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-wt-2"),
            "task_id": vertebrae_core::fixture_id("task-wt-2")
        });

        let result = parse_run_step_payload(&payload).unwrap();
        assert!(
            result.worktree.is_none(),
            "worktree should default to None when absent"
        );
    }

    #[test]
    fn parse_run_step_payload_with_null_worktree() {
        let payload = serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-wt-3"),
            "task_id": vertebrae_core::fixture_id("task-wt-3"),
            "worktree": null
        });

        let result = parse_run_step_payload(&payload).unwrap();
        assert!(
            result.worktree.is_none(),
            "worktree should be None when explicitly null"
        );
    }

    #[test]
    fn project_message_debug_execute_step_with_worktree() {
        let pm = ProjectMessage::ExecuteStep {
            execution_id: "exec-wt".to_string(),
            task_id: "task-wt".to_string(),
            step_config: Box::new(StepConfig {
                harness: None,
                prompt: Some("Implement in worktree".to_string()),
                state: None,
                questions: None,
                execution_kind: ExecutionKind::LlmInference,
                agent_config: AgentConfig::default(),
                agents: Vec::new(),
                skills: Vec::new(),
                verbose_daemon_logging: false,
                session: None,
            }),
            worktree: Some(PathBuf::from("/home/user/code/worktree-abc")),
        };
        let debug = format!("{:?}", pm);
        assert!(debug.contains("worktree-abc"));
    }

    // ===== output_schema tests =====

    #[test]
    fn parse_run_step_payload_deserializes_output_schema() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "summary": { "type": "string" },
                "score": { "type": "integer" }
            },
            "required": ["summary", "score"]
        });

        let payload = serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-os-1"),
            "task_id": vertebrae_core::fixture_id("task-os-1"),
            "prompt": "Evaluate the code",
            "output_schema": schema
        });

        let result = parse_run_step_payload(&payload).unwrap();
        let os = result
            .output_schema
            .expect("output_schema should be present");
        assert_eq!(os["type"], "object");
        assert_eq!(os["properties"]["summary"]["type"], "string");
        assert_eq!(os["properties"]["score"]["type"], "integer");
        assert_eq!(os["required"], serde_json::json!(["summary", "score"]));
    }

    #[test]
    fn parse_run_step_payload_output_schema_defaults_to_none() {
        let absent = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-os-2"),
            "task_id": vertebrae_core::fixture_id("task-os-2")
        }))
        .unwrap();
        assert!(
            absent.output_schema.is_none(),
            "absent key should default to None"
        );

        let explicit_null = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-os-3"),
            "task_id": vertebrae_core::fixture_id("task-os-3"),
            "output_schema": null
        }))
        .unwrap();
        assert!(
            explicit_null.output_schema.is_none(),
            "explicit null should be None"
        );
    }

    #[test]
    fn build_step_config_sets_json_schema_when_output_schema_present() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "result": { "type": "string" }
            }
        });

        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-os-4"),
            "task_id": vertebrae_core::fixture_id("task-os-4"),
            "output_schema": schema
        }))
        .unwrap();

        let config = build_step_config_from_payload(&payload).unwrap();
        let json_schema = config
            .agent_config
            .json_schema
            .expect("json_schema should be set from output_schema");
        assert_eq!(json_schema["type"], "object");
        assert_eq!(json_schema["properties"]["result"]["type"], "string");
    }

    #[test]
    fn build_step_config_leaves_json_schema_none_when_output_schema_absent() {
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-os-5"),
            "task_id": vertebrae_core::fixture_id("task-os-5")
        }))
        .unwrap();

        let config = build_step_config_from_payload(&payload).unwrap();
        assert!(
            config.agent_config.json_schema.is_none(),
            "json_schema should be None when output_schema is absent"
        );
    }

    #[test]
    fn build_step_config_ignores_null_output_schema() {
        let payload = RunStepPayload {
            version: None,
            script: None,
            context: None,
            project_id: String::new(),
            id: "exec-os-null".to_string(),
            task_id: "task-os-null".to_string(),
            prompt: None,
            state: None,
            questions: None,
            agent_config: serde_json::json!({}),
            agents: Vec::new(),
            skills: Vec::new(),
            worktree: None,
            output_schema: Some(serde_json::Value::Null),
            step_type: None,
            harness: None,
            verbose_daemon_logging: false,
            session: None,
        };

        let config = build_step_config_from_payload(&payload).unwrap();
        assert!(
            config.agent_config.json_schema.is_none(),
            "Value::Null output_schema should not be merged into agent_config"
        );
    }

    #[test]
    fn build_step_config_output_schema_takes_precedence_over_agent_config_json_schema() {
        let agent_schema = serde_json::json!({
            "type": "object",
            "properties": {
                "old_field": { "type": "string" }
            }
        });
        let output_schema = serde_json::json!({
            "type": "object",
            "properties": {
                "new_field": { "type": "integer" }
            }
        });

        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-os-6"),
            "task_id": vertebrae_core::fixture_id("task-os-6"),
            "agent_config": {
                "json_schema": agent_schema
            },
            "output_schema": output_schema
        }))
        .unwrap();

        let config = build_step_config_from_payload(&payload).unwrap();
        let json_schema = config
            .agent_config
            .json_schema
            .expect("json_schema should be set");

        // output_schema should win over agent_config.json_schema
        assert!(
            json_schema["properties"].get("new_field").is_some(),
            "json_schema should contain the output_schema's new_field"
        );
        assert!(
            json_schema["properties"].get("old_field").is_none(),
            "json_schema should NOT contain the agent_config's old_field"
        );
        assert_eq!(json_schema["properties"]["new_field"]["type"], "integer");
    }

    #[test]
    fn build_step_config_preserves_agent_config_json_schema_when_no_output_schema() {
        let agent_schema = serde_json::json!({
            "type": "object",
            "properties": {
                "agent_field": { "type": "boolean" }
            }
        });

        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-os-7"),
            "task_id": vertebrae_core::fixture_id("task-os-7"),
            "agent_config": {
                "json_schema": agent_schema
            }
        }))
        .unwrap();

        let config = build_step_config_from_payload(&payload).unwrap();
        let json_schema = config
            .agent_config
            .json_schema
            .expect("json_schema from agent_config should be preserved");
        assert_eq!(json_schema["properties"]["agent_field"]["type"], "boolean");
    }

    // ===== build_failure_output_payload tests =====

    #[test]
    fn failure_payload_without_schema_errors_is_plain_string() {
        let payload = build_failure_output_payload("process exited with code 2", None);
        assert_eq!(payload, "process exited with code 2");
    }

    #[test]
    fn failure_payload_with_schema_errors_is_structured_json() {
        let errors = vec![
            SchemaValidationError {
                instance_path: "/summary".to_string(),
                schema_path: "/properties/summary/type".to_string(),
                message: "42 is not of type \"string\"".to_string(),
            },
            SchemaValidationError {
                instance_path: "/passed".to_string(),
                schema_path: "/properties/passed/type".to_string(),
                message: "\"yes\" is not of type \"boolean\"".to_string(),
            },
        ];
        let payload = build_failure_output_payload(
            "step output violated output_schema (2 error(s))",
            Some(&errors),
        );

        let parsed: serde_json::Value =
            serde_json::from_str(&payload).expect("payload must be valid JSON");
        assert_eq!(parsed["kind"], "schema_validation_failure");
        assert_eq!(
            parsed["error"],
            "step output violated output_schema (2 error(s))"
        );
        let errs = parsed["schema_errors"]
            .as_array()
            .expect("schema_errors should be an array");
        assert_eq!(errs.len(), 2);
        assert_eq!(errs[0]["instance_path"], "/summary");
        assert_eq!(errs[0]["schema_path"], "/properties/summary/type");
        assert_eq!(errs[0]["message"], "42 is not of type \"string\"");
        assert_eq!(errs[1]["instance_path"], "/passed");
    }

    #[test]
    fn failure_payload_with_empty_schema_errors_still_structured() {
        // An empty slice still signals a schema-validation failure, so we keep
        // the structured wrapper rather than degrading to a plain string.
        let payload = build_failure_output_payload("some validation error", Some(&[]));
        let parsed: serde_json::Value =
            serde_json::from_str(&payload).expect("payload must be valid JSON");
        assert_eq!(parsed["kind"], "schema_validation_failure");
        assert_eq!(parsed["schema_errors"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn end_to_end_schema_violation_preserves_structured_detail() {
        use crate::output_validator::{CompiledSchema, SchemaError};

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "summary": {"type": "string"},
                "passed": {"type": "boolean"}
            },
            "required": ["summary", "passed"]
        });
        let compiled = CompiledSchema::compile(&schema).expect("schema must compile");

        let result_text =
            "Here is my answer:\n\n```json\n{\"summary\":42,\"passed\":\"nope\"}\n```";

        let err = compiled
            .validate_output(None, Some(result_text))
            .expect_err("must fail validation");
        let summary = err.summary();
        let schema_errors = match err {
            SchemaError::SchemaViolation(list) => list,
            other => panic!("expected SchemaViolation, got {other:?}"),
        };

        let failed = StepResult::failed_schema(summary, schema_errors.clone());

        let (error_msg, errs) = match &failed {
            StepResult::Failed {
                error,
                schema_errors,
                ..
            } => (error.clone(), schema_errors.clone()),
            _ => panic!("expected Failed"),
        };
        let payload = build_failure_output_payload(&error_msg, errs.as_deref());

        let parsed: serde_json::Value =
            serde_json::from_str(&payload).expect("payload must be valid JSON");
        assert_eq!(parsed["kind"], "schema_validation_failure");
        let errs_json = parsed["schema_errors"]
            .as_array()
            .expect("schema_errors should be an array");
        assert_eq!(errs_json.len(), schema_errors.len());
        let paths: Vec<&str> = errs_json
            .iter()
            .map(|e| e["instance_path"].as_str().unwrap())
            .collect();
        assert!(
            paths.iter().any(|p| p.contains("summary")),
            "expected /summary in paths: {paths:?}"
        );
        assert!(
            paths.iter().any(|p| p.contains("passed")),
            "expected /passed in paths: {paths:?}"
        );
    }

    // ===== verbose_daemon_logging tests =====

    #[test]
    fn parse_run_step_payload_omitted_verbose_flag_defaults_to_false() {
        // Backward-compat: a Sacrum payload without the field at all must
        // deserialize and yield false (this is the pre-PR-58 daemon behavior).
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-vrb-1"),
            "task_id": vertebrae_core::fixture_id("task-vrb-1")
        }))
        .expect("payload without verbose_daemon_logging must parse");
        assert!(
            !payload.verbose_daemon_logging,
            "missing key must default to false"
        );
    }

    #[test]
    fn parse_run_step_payload_explicit_true_verbose_flag_round_trips() {
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-vrb-2"),
            "task_id": vertebrae_core::fixture_id("task-vrb-2"),
            "verbose_daemon_logging": true
        }))
        .expect("payload with verbose_daemon_logging=true must parse");
        assert!(
            payload.verbose_daemon_logging,
            "explicit true must round-trip as true"
        );
    }

    #[test]
    fn parse_run_step_payload_explicit_false_verbose_flag_is_false() {
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-vrb-3"),
            "task_id": vertebrae_core::fixture_id("task-vrb-3"),
            "verbose_daemon_logging": false
        }))
        .expect("payload with verbose_daemon_logging=false must parse");
        assert!(!payload.verbose_daemon_logging);
    }

    #[test]
    fn build_step_config_propagates_verbose_flag_when_true() {
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-vrb-4"),
            "task_id": vertebrae_core::fixture_id("task-vrb-4"),
            "verbose_daemon_logging": true
        }))
        .unwrap();
        let config = build_step_config_from_payload(&payload).unwrap();
        assert!(
            config.verbose_daemon_logging,
            "StepConfig must carry verbose_daemon_logging=true from payload"
        );
    }

    #[test]
    fn build_step_config_propagates_verbose_flag_when_false() {
        let payload = parse_run_step_payload(&serde_json::json!({
            "id": vertebrae_core::fixture_id("exec-vrb-5"),
            "task_id": vertebrae_core::fixture_id("task-vrb-5")
        }))
        .unwrap();
        let config = build_step_config_from_payload(&payload).unwrap();
        assert!(
            !config.verbose_daemon_logging,
            "StepConfig must default verbose_daemon_logging to false"
        );
    }

    // =========================================================================
    // resolved_execution_metadata tests
    // =========================================================================

    fn metadata_capabilities() -> crate::capabilities::DaemonCapabilities {
        crate::capabilities::DaemonCapabilities {
            harnesses: HashMap::new(),
            provider_binaries: crate::helpers::ProviderBinaries::default(),
            shell_path: String::new(),
            installed_skills_roots: Vec::new(),
            installed_skills_diagnostic: None,
            claude_plugin_dir: vertebrae_installer::ClaudePluginDirResolution {
                plugin_root: None,
                warning: None,
            },
            typesafe_api_key: None,
            typesafe_api_key_secret: None,
            typesafe_base_url: None,
            typesafe_url: None,
            provider_config_path: None,
            provider_profiles: std::collections::BTreeMap::from([(
                ProviderId::new("openrouter").unwrap(),
                vertebrae_core::ProviderProfile {
                    models: vec!["moonshotai/kimi-k2".into()],
                    ..vertebrae_core::ProviderProfile::new(StepHarness::Claude)
                },
            )]),
        }
    }

    fn metadata(agent_config: &AgentConfig, harness: Option<StepHarness>) -> ExecutionMetadata {
        resolved_execution_metadata(agent_config, harness, &metadata_capabilities())
    }

    #[test]
    fn resolved_metadata_defaults_provider_to_anthropic_when_unset() {
        let metadata = metadata(&AgentConfig::default(), None);
        assert_eq!(metadata.provider, ProviderId::anthropic());
        assert_eq!(metadata.harness, Some(StepHarness::Claude));
        assert!(metadata.model.is_none());
    }

    #[test]
    fn resolved_metadata_uses_explicit_builtin_provider_and_its_harness() {
        let metadata = metadata(
            &AgentConfig::new()
                .with_provider(ProviderId::openai())
                .with_model("gpt-5"),
            None,
        );
        assert_eq!(metadata.provider, ProviderId::openai());
        assert_eq!(metadata.harness, Some(StepHarness::Codex));
        assert_eq!(metadata.model.as_deref(), Some("gpt-5"));
    }

    #[test]
    fn resolved_metadata_reports_custom_provider_id_and_configured_harness() {
        let metadata = metadata(
            &AgentConfig::new()
                .with_provider(ProviderId::new("openrouter").unwrap())
                .with_model("moonshotai/kimi-k2"),
            None,
        );
        assert_eq!(metadata.provider.as_str(), "openrouter");
        assert_eq!(metadata.harness, Some(StepHarness::Claude));
    }

    #[test]
    fn resolved_metadata_reports_requested_provider_when_unconfigured() {
        let metadata = metadata(
            &AgentConfig::new().with_provider(ProviderId::new("bedrock").unwrap()),
            Some(StepHarness::Claude),
        );
        assert_eq!(metadata.provider.as_str(), "bedrock");
        assert_eq!(metadata.harness, Some(StepHarness::Claude));
    }

    #[test]
    fn resolved_metadata_prefers_step_harness_and_keeps_model_configuration_separate() {
        let agent_config = AgentConfig::new().with_model("configured-model");
        for (harness, expected_provider) in [
            (StepHarness::Claude, ProviderId::anthropic()),
            (StepHarness::Codex, ProviderId::openai()),
            (StepHarness::Typesafe, ProviderId::typesafe()),
        ] {
            let metadata = metadata(&agent_config, Some(harness));
            assert_eq!(metadata.provider, expected_provider);
            assert_eq!(metadata.harness, Some(harness));
            assert_eq!(metadata.model.as_deref(), Some("configured-model"));
        }
    }

    #[test]
    fn resolved_metadata_treats_blank_model_as_unset() {
        let metadata = metadata(
            &AgentConfig::new()
                .with_provider(ProviderId::anthropic())
                .with_model("   "),
            None,
        );
        assert!(
            metadata.model.is_none(),
            "blank/whitespace-only model must be treated as unset"
        );
    }

    #[test]
    fn resolved_metadata_does_not_infer_provider_from_model_name() {
        // Provider must come from agent_config.provider, not from a model-name
        // classifier. Default-to-Anthropic applies even for Codex-shaped names.
        let metadata = metadata(&AgentConfig::new().with_model("gpt-5"), None);
        assert_eq!(
            metadata.provider,
            ProviderId::anthropic(),
            "provider must come from agent_config, not from the model string"
        );
        assert_eq!(metadata.model.as_deref(), Some("gpt-5"));
    }

    #[test]
    fn attach_resolved_metadata_sets_provider_harness_and_model_on_params() {
        let params = attach_resolved_metadata(
            UpdateExecutionStatusParams::new(ExecutionStatus::InProgress),
            &metadata(
                &AgentConfig::new()
                    .with_provider(ProviderId::openai())
                    .with_model("gpt-5"),
                None,
            ),
        );
        assert_eq!(params.model.as_deref(), Some("gpt-5"));
        assert_eq!(params.model_provider.as_deref(), Some("openai"));
        assert_eq!(params.harness.as_deref(), Some("codex"));
    }

    #[test]
    fn attach_resolved_metadata_sets_default_provider_without_model() {
        let params = attach_resolved_metadata(
            UpdateExecutionStatusParams::new(ExecutionStatus::InProgress),
            &metadata(&AgentConfig::default(), None),
        );
        assert_eq!(params.model_provider.as_deref(), Some("anthropic"));
        assert!(
            params.model.is_none(),
            "no model in agent_config means no model on the update params"
        );
    }

    #[test]
    fn attach_resolved_metadata_preserves_existing_metric_fields() {
        let agent_config = AgentConfig::new()
            .with_provider(ProviderId::anthropic())
            .with_model("claude-sonnet-4-5");
        let params = UpdateExecutionStatusParams::new(ExecutionStatus::Completed)
            .with_input_tokens(1500)
            .with_output_tokens(800)
            .with_cost("0.0123")
            .with_duration_ms(4321)
            .with_output("done");
        let params = attach_resolved_metadata(params, &metadata(&agent_config, None));
        assert_eq!(params.input_tokens, Some(1500));
        assert_eq!(params.output_tokens, Some(800));
        assert_eq!(params.cost.as_deref(), Some("0.0123"));
        assert_eq!(params.duration_ms, Some(4321));
        assert_eq!(params.output.as_deref(), Some("done"));
        assert_eq!(params.model.as_deref(), Some("claude-sonnet-4-5"));
        assert_eq!(params.model_provider.as_deref(), Some("anthropic"));
    }

    #[test]
    fn completed_update_params_do_not_emit_execution_rollup_metrics() {
        let output = "final answer".to_string();
        let agent_config = AgentConfig::new()
            .with_provider(ProviderId::openai())
            .with_model("gpt-5");

        let params = completed_update_params(Some(&output), Some(&metadata(&agent_config, None)));

        assert_eq!(params.status, ExecutionStatus::Completed);
        assert_eq!(params.output.as_deref(), Some("final answer"));
        assert_eq!(params.model.as_deref(), Some("gpt-5"));
        assert_eq!(params.model_provider.as_deref(), Some("openai"));
        assert_eq!(
            params.input_tokens, None,
            "daemon finish path must not send Sacrum-derived input token rollups"
        );
        assert_eq!(
            params.output_tokens, None,
            "daemon finish path must not send Sacrum-derived output token rollups"
        );
        assert_eq!(
            params.cost, None,
            "daemon finish path must not send Sacrum-derived cost rollups"
        );
        assert_eq!(
            params.duration_ms, None,
            "daemon finish path must not send Sacrum-derived duration rollups"
        );
    }
}
