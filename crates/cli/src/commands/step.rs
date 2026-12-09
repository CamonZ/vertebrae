//! Step commands for managing first-class workflow steps
//!
//! Implements the `vtb step` subcommand group for creating and managing steps.

use clap::{Args, Subcommand, ValueEnum};
use vertebrae_core::{
    AgentConfig, BuiltinProvider, ExecuteConfig, OutputVerbosity, ProviderId, STEP_CONFIG_VERSION,
    ServiceError, SessionDirective, SessionMode, SpeedTier, Step, StepConfig, StepHarness,
    StepKind, StepService, StepType, StepUpdate, VertebraeServices, apply_config_patch,
    normalize_harness_personality, normalize_harness_reasoning_effort, normalize_personality,
    validate_config_fields, validate_harness_agent_config,
    validate_provider_model_with_codex_provider,
};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliSpeedTier {
    Default,
    Fast,
}

impl From<CliSpeedTier> for SpeedTier {
    fn from(value: CliSpeedTier) -> Self {
        match value {
            CliSpeedTier::Default => Self::Default,
            CliSpeedTier::Fast => Self::Fast,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliOutputVerbosity {
    Low,
    Medium,
    High,
}

impl From<CliOutputVerbosity> for OutputVerbosity {
    fn from(value: CliOutputVerbosity) -> Self {
        match value {
            CliOutputVerbosity::Low => Self::Low,
            CliOutputVerbosity::Medium => Self::Medium,
            CliOutputVerbosity::High => Self::High,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliHarness {
    Claude,
    Codex,
    Typesafe,
    #[value(name = "acp")]
    Acp,
}

impl From<CliHarness> for StepHarness {
    fn from(value: CliHarness) -> Self {
        match value {
            CliHarness::Claude => Self::Claude,
            CliHarness::Codex => Self::Codex,
            CliHarness::Typesafe => Self::Typesafe,
            CliHarness::Acp => Self::Acp,
        }
    }
}

/// CLI representation of step types, maps to `vertebrae_core::StepType`.
#[derive(Debug, Clone, Default, ValueEnum)]
pub enum CliStepType {
    #[default]
    #[value(name = "llm_inference")]
    LlmInference,
    #[value(name = "structured_inference")]
    StructuredInference,
    Execute,
    Route,
    #[value(name = "wait_children")]
    WaitChildren,
    #[value(name = "human_input")]
    HumanInput,
    #[value(name = "stop")]
    Stop,
    Finish,
}

impl From<CliStepType> for StepType {
    fn from(cli: CliStepType) -> Self {
        match cli {
            CliStepType::LlmInference => StepType::LlmInference,
            CliStepType::StructuredInference => StepType::StructuredInference,
            CliStepType::Execute => StepType::Execute,
            CliStepType::Route => StepType::Route,
            CliStepType::WaitChildren => StepType::WaitChildren,
            CliStepType::HumanInput => StepType::HumanInput,
            CliStepType::Stop => StepType::Stop,
            CliStepType::Finish => StepType::Finish,
        }
    }
}

fn validate_step_transitions(
    step_type: &StepType,
    transitions_to: &[String],
) -> Result<(), ServiceError> {
    if matches!(step_type, StepType::Finish) && !transitions_to.is_empty() {
        return Err(ServiceError::validation_failed(
            "Finish steps cannot define outgoing transitions",
        ));
    }

    if matches!(step_type, StepType::Stop) && transitions_to.len() != 1 {
        return Err(ServiceError::validation_failed(
            "Stop steps must define exactly one outgoing transition",
        ));
    }

    Ok(())
}

/// A `--transition-session <TO>=<MODE>[:<STEP>]` directive; `<TO>=none`
/// (update only) clears the transition's directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionSessionArg {
    pub to: String,
    pub session: Option<SessionArg>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionArg {
    pub mode: SessionMode,
    pub step_id: Option<String>,
}

impl SessionArg {
    pub fn directive(&self) -> Result<SessionDirective, ServiceError> {
        Ok(SessionDirective {
            mode: self.mode,
            step_id: self
                .step_id
                .as_deref()
                .map(crate::commands::id)
                .transpose()?,
        })
    }
}

fn parse_step_id_arg(value: &str, field: &str) -> Result<String, String> {
    if crate::commands::is_short_id(value) || uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_lowercase())
    } else {
        Err(format!(
            "{field} '{value}' is not a valid UUID or short ID \
             (expected: 8 hex characters or xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx)"
        ))
    }
}

pub fn parse_transition_session(value: &str) -> Result<TransitionSessionArg, String> {
    let (to, directive) = value
        .split_once('=')
        .ok_or_else(|| format!("expected <TO>=<MODE>[:<STEP>], got '{value}'"))?;
    let to = parse_step_id_arg(to, "transition target ID")?;
    if directive == "none" {
        return Ok(TransitionSessionArg { to, session: None });
    }
    Ok(TransitionSessionArg {
        to,
        session: Some(parse_session_arg(directive)?),
    })
}

pub fn parse_session_directive(directive: &str) -> Result<SessionDirective, String> {
    let arg = parse_session_arg(directive)?;
    let step_id = arg
        .step_id
        .map(|step_id| {
            step_id
                .parse()
                .map_err(|_| format!("session step ID '{step_id}' must be a full UUID"))
        })
        .transpose()?;
    Ok(SessionDirective {
        mode: arg.mode,
        step_id,
    })
}

/// Parses `<MODE>[:<STEP>]`. Sacrum decides which modes and steps a surface
/// accepts; only a step with mode new is rejected here.
pub fn parse_session_arg(directive: &str) -> Result<SessionArg, String> {
    let (mode, step_id) = match directive.split_once(':') {
        Some((mode, step_id)) => (mode, Some(parse_step_id_arg(step_id, "session step ID")?)),
        None => (directive, None),
    };
    let mode: SessionMode = mode.parse()?;
    if mode == SessionMode::New && step_id.is_some() {
        return Err("a session step is not allowed with mode new".to_string());
    }
    Ok(SessionArg { mode, step_id })
}

fn validate_transition_sessions(
    sessions: &[TransitionSessionArg],
    transitions_to: &[String],
) -> Result<(), ServiceError> {
    let mut named = std::collections::BTreeSet::new();
    for arg in sessions {
        if !named.insert(&arg.to) {
            return Err(ServiceError::validation_failed(format!(
                "--transition-session names transition {} more than once",
                arg.to
            )));
        }
        if !transitions_to.contains(&arg.to) {
            return Err(ServiceError::validation_failed(format!(
                "--transition-session names {}, which is not an outgoing transition",
                arg.to
            )));
        }
    }
    Ok(())
}

fn parse_json_flag(
    value: Option<&str>,
    flag: &str,
) -> Result<Option<serde_json::Value>, ServiceError> {
    value
        .map(|json_str| {
            serde_json::from_str::<serde_json::Value>(json_str)
                .map_err(|e| ServiceError::validation_failed(format!("Invalid {flag} JSON: {e}")))
        })
        .transpose()
}

/// Read an `@path` flag value from the file; other values are used as given.
fn read_flag_value(value: &str, flag: &str) -> Result<String, ServiceError> {
    match value.strip_prefix('@') {
        Some(path) => std::fs::read_to_string(path).map_err(|e| {
            ServiceError::validation_failed(format!("Failed to read {flag} file {path}: {e}"))
        }),
        None => Ok(value.to_string()),
    }
}

/// Parse `--state`: JSON objects, arrays, and strings are decoded; any other
/// value is sent as a literal string template.
fn parse_state_flag(value: Option<&str>) -> Result<Option<serde_json::Value>, ServiceError> {
    value
        .map(|value| {
            let raw = read_flag_value(value, "--state")?;
            Ok(match serde_json::from_str::<serde_json::Value>(&raw) {
                Ok(
                    json @ (serde_json::Value::Object(_)
                    | serde_json::Value::Array(_)
                    | serde_json::Value::String(_)),
                ) => json,
                _ => serde_json::Value::String(raw),
            })
        })
        .transpose()
}

fn parse_questions_flag(value: Option<&str>) -> Result<Option<serde_json::Value>, ServiceError> {
    let questions = value
        .map(|value| read_flag_value(value, "--questions"))
        .transpose()?
        .as_deref()
        .map(|raw| parse_json_flag(Some(raw), "--questions"))
        .transpose()
        .map(Option::flatten)?;
    if let Some(questions) = &questions {
        let valid = questions.as_object().is_some_and(|entries| {
            !entries.is_empty()
                && entries.values().all(|question| {
                    question.as_object().is_some_and(|question| {
                        matches!(
                            question.get("type").and_then(serde_json::Value::as_str),
                            Some("noul" | "choice" | "score")
                        ) && question.contains_key("instructions")
                            && question.contains_key("criteria")
                    })
                })
        });
        if !valid {
            return Err(ServiceError::validation_failed(
                "--questions must be a non-empty object of System One questions with type, instructions, and criteria",
            ));
        }
    }
    Ok(questions)
}

fn parse_agent_provider(value: Option<&str>) -> Result<Option<ProviderId>, ServiceError> {
    value
        .map(|value| ProviderId::parse(value).map_err(ServiceError::validation_failed))
        .transpose()
}

/// Step management commands
#[derive(Debug, Subcommand)]
pub enum StepCommand {
    /// Create a new step for a workflow
    Add(Box<StepAddCommand>),
    /// List all steps for a workflow
    List(StepListCommand),
    /// Show details of a specific step
    Show(StepShowCommand),
    /// Update a step's properties
    Update(Box<StepUpdateCommand>),
    /// Delete a step
    Delete(StepDeleteCommand),
}

impl StepCommand {
    /// Execute the step subcommand.
    ///
    /// # Arguments
    ///
    /// * `services` - Reference to the services container
    ///
    /// # Errors
    ///
    /// Returns `ServiceError` if the command execution fails.
    pub async fn execute(&self, services: &VertebraeServices) -> Result<String, ServiceError> {
        let step_service = services.steps();
        match self {
            StepCommand::Add(cmd) => cmd.execute(step_service).await,
            StepCommand::List(cmd) => cmd.execute(step_service).await,
            StepCommand::Show(cmd) => cmd.execute(step_service).await,
            StepCommand::Update(cmd) => cmd.execute(step_service).await,
            StepCommand::Delete(cmd) => cmd.execute(step_service).await,
        }
    }
}

/// Create a new step for a workflow
#[derive(Debug, Default, Args)]
pub struct StepAddCommand {
    /// Name of the step
    #[arg(required = true)]
    pub name: String,

    /// ID of the workflow this step belongs to
    #[arg(long, short = 'w', required = true, value_parser = crate::commands::parse_uuid("workflow ID"))]
    pub workflow: String,

    /// Optional step ID (auto-generated if not provided)
    #[arg(long, value_parser = crate::commands::parse_uuid("step ID"))]
    pub id: Option<String>,

    /// Goal describing what this step should accomplish
    #[arg(long, short)]
    pub goal: Option<String>,

    /// Runtime harness for this step; required except for execute steps.
    #[arg(long, value_enum, required_unless_present("step_type"), required_if_eq_any([
        ("step_type", "llm_inference"), ("step_type", "structured_inference"),
        ("step_type", "route"), ("step_type", "wait_children"),
        ("step_type", "human_input"), ("step_type", "stop"), ("step_type", "finish")
    ]))]
    pub harness: Option<CliHarness>,

    /// Paths to .claude/agents/ files (can be specified multiple times)
    #[arg(long, short = 'a')]
    pub agent: Vec<String>,

    /// Skill names available for this step (can be specified multiple times)
    #[arg(long, short = 's')]
    pub skill: Vec<String>,

    /// Prompt sent to the agent when executing this step
    #[arg(long)]
    pub prompt: Option<String>,

    /// Rhai script for an execute step, inline or `@path`. Runtime namespaces:
    /// task, execution, inputs, steps, workflow, artifacts.
    #[arg(long, value_name = "SCRIPT|@PATH", allow_hyphen_values = true)]
    pub script: Option<String>,

    /// Full agent config as a JSON string (e.g. '{"model":"opus","max_budget_usd":5.0}')
    #[arg(long, value_name = "JSON")]
    pub agent_config: Option<String>,

    /// Model to use: `config.model` for structured_inference steps, otherwise
    /// a convenience shortcut for agent_config.model
    #[arg(long, short)]
    pub model: Option<String>,

    /// Codex upstream model provider from ~/.codex/config.toml (alias: --codex-provider).
    ///
    /// Convenience shortcut for `agent_config.codex_model_provider`. Only
    /// valid with `--provider openai`.
    #[arg(long, alias = "codex-provider", value_name = "PROVIDER")]
    pub codex_model_provider: Option<String>,

    /// OpenAI/Codex reasoning effort (low, medium, high, xhigh).
    ///
    /// Convenience shortcut for `agent_config.reasoning_effort`. Only valid
    /// with `--provider openai`.
    #[arg(long, value_name = "EFFORT")]
    pub reasoning_effort: Option<String>,

    /// Provider serving speed preference (default or fast).
    #[arg(long, value_enum)]
    pub speed_tier: Option<CliSpeedTier>,

    /// Provider style identifier (for example friendly, pragmatic, or none).
    #[arg(long)]
    pub personality: Option<String>,

    /// Output detail level (low, medium, or high; alias: --output-verbosity).
    #[arg(long, alias = "output-verbosity", value_enum)]
    pub verbosity: Option<CliOutputVerbosity>,

    /// Provider for this step (alias: --model-provider).
    ///
    /// For structured_inference steps this is `config.provider`, any
    /// non-blank provider name. Otherwise it is a convenience shortcut for
    /// `agent_config.provider`: a built-in provider (anthropic, openai) or a
    /// custom `[providers.<id>]` ID from the executing machine's config.toml;
    /// use `--agent-config` JSON for any field this flag does not cover.
    #[arg(long, alias = "model-provider", value_name = "PROVIDER")]
    pub provider: Option<String>,

    /// Type of this step (llm_inference, structured_inference, execute, route,
    /// wait_children, human_input, stop, finish).
    ///
    /// A step's type cannot change after creation. Config flags must be
    /// declared by the type: llm_inference takes the prompt, output schema,
    /// agent, skill, and agent-config flags; structured_inference takes
    /// --provider, --model, --state, and --questions; route takes
    /// --route-config; wait_children takes --output-schema and
    /// --children-session; human_input takes --role, --question, --artifact, and
    /// --output-schema; execute requires
    /// --script and --output-schema and has no harness; the others take none.
    #[arg(long, value_enum, default_value = "llm_inference")]
    pub step_type: CliStepType,

    /// Input of a structured_inference step: JSON object, array, or string,
    /// or a plain string template (`{{ dotted.path }}` references allowed);
    /// `@path` reads it from a file
    #[arg(long, value_name = "JSON|STRING")]
    pub state: Option<String>,

    /// Provider-shaped System One questions for a structured_inference step, inline or `@path`
    #[arg(long, value_name = "JSON")]
    pub questions: Option<String>,

    /// JSON Schema describing the expected output of this step (raw JSON string)
    #[arg(long, value_name = "JSON")]
    pub output_schema: Option<String>,

    /// Orchestrator-owned persistence configuration (raw JSON string)
    #[arg(long, value_name = "JSON")]
    pub persistence_options: Option<String>,

    /// Deterministic route configuration (raw JSON string)
    #[arg(long, value_name = "JSON")]
    pub route_config: Option<String>,

    /// Session every child run of a wait_children step enters with:
    /// `fork:<STEP>`, where STEP is an llm_inference step of this workflow
    /// whose conversation in the parent run each child forks
    #[arg(long, value_name = "fork:STEP", value_parser = parse_session_arg)]
    pub children_session: Option<SessionArg>,

    /// Role of the agent that resolves a human_input step, inline or
    /// `@path`; stored verbatim, never rendered
    #[arg(long, value_name = "TEXT|@PATH")]
    pub role: Option<String>,

    /// Question a human_input step asks while it waits, inline or `@path`; a
    /// Liquid template rendered when the run parks
    #[arg(long, value_name = "TEXT|@PATH")]
    pub question: Option<String>,

    /// Logical name of the artifact that resolves a human_input step when
    /// attached to its waiting execution
    #[arg(long, value_name = "NAME")]
    pub artifact: Option<String>,

    /// Step order (0-indexed, defaults to 0)
    #[arg(long, short, default_value = "0")]
    pub order: i32,

    /// IDs of steps this step can transition to (can be specified multiple times)
    #[arg(long = "transition-to", short = 't', value_parser = crate::commands::parse_uuid("transition target ID"))]
    pub transitions_to: Vec<String>,

    /// Session directive for the transition to an llm_inference step:
    /// `<TO>=<new|resume|fork>[:<STEP>]`, where STEP is the step whose
    /// conversation is resumed or forked (default: the destination).
    /// Repeat for each transition
    #[arg(long = "transition-session", value_name = "TO=MODE[:STEP]", value_parser = parse_transition_session)]
    pub transition_sessions: Vec<TransitionSessionArg>,
}

#[derive(Debug, Clone)]
struct AgentConfigOverrides<'a> {
    provider: Option<ProviderId>,
    model: Option<&'a str>,
    codex_model_provider: Option<&'a str>,
    reasoning_effort: Option<&'a str>,
    speed_tier: Option<SpeedTier>,
    personality: Option<&'a str>,
    verbosity: Option<OutputVerbosity>,
}

/// Build the step's agent_config from an optional JSON base plus flag
/// overrides and validate it for the harness that will run it.
///
/// Built-in providers are checked against the built-in model catalog and must
/// match the step harness. A custom provider's models are validated by the
/// executing daemon against its `[providers.<id>]` profile.
#[expect(
    clippy::expect_used,
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn build_overlayed_agent_config(
    base: AgentConfig,
    json: Option<&str>,
    step_harness: Option<StepHarness>,
    overrides: AgentConfigOverrides<'_>,
) -> Result<AgentConfig, ServiceError> {
    let mut config = match json {
        Some(json_str) => serde_json::from_str::<AgentConfig>(json_str).map_err(|e| {
            ServiceError::validation_failed(format!("Invalid --agent-config JSON: {}", e))
        })?,
        None => base,
    };
    let provider_overridden = overrides.provider.is_some();
    if let Some(provider) = overrides.provider {
        config = config.with_provider(provider);
    }
    if let Some(model) = overrides.model {
        config = config.with_model(model);
    }
    if let Some(codex_model_provider) = overrides.codex_model_provider {
        config = config.with_codex_model_provider(codex_model_provider);
    }

    let builtin = match &config.provider {
        None => None,
        Some(id) => id.builtin(),
    };
    let custom = config.provider.is_some() && builtin.is_none();
    let harness = match (builtin, step_harness) {
        (Some(builtin), Some(step_harness)) if builtin.harness() != step_harness => {
            return Err(ServiceError::validation_failed(format!(
                "provider '{}' runs on the {} harness, but the step harness is {step_harness}; pass --harness {}",
                builtin.id(),
                builtin.harness(),
                builtin.harness(),
            )));
        }
        (Some(builtin), _) => Some(builtin.harness()),
        (None, Some(step_harness)) => Some(step_harness),
        (None, None) if custom => None,
        (None, None) => Some(StepHarness::Claude),
    };
    if provider_overridden
        && overrides.reasoning_effort.is_none()
        && harness.is_some_and(|harness| harness != StepHarness::Codex)
    {
        config.reasoning_effort = None;
    }
    if let Some(reasoning_effort) = overrides.reasoning_effort {
        config = config.with_reasoning_effort(reasoning_effort);
    }
    if let Some(speed_tier) = overrides.speed_tier {
        config = config.with_speed_tier(speed_tier);
    }
    if let Some(personality) = overrides.personality {
        config = config.with_personality(personality);
    }
    if let Some(verbosity) = overrides.verbosity {
        config = config.with_verbosity(verbosity);
    }

    if custom {
        if config.codex_model_provider.is_some() {
            return Err(ServiceError::validation_failed(format!(
                "codex_model_provider cannot be combined with custom provider '{}'; its [providers.<id>] entry selects the upstream",
                config.provider.as_ref().expect("custom provider")
            )));
        }
    } else if config.provider.is_some() || config.codex_model_provider.is_some() {
        validate_provider_model_with_codex_provider(
            builtin.unwrap_or(BuiltinProvider::Anthropic),
            config.model.as_deref(),
            config.codex_model_provider.as_deref(),
        )
        .map_err(|e| ServiceError::validation_failed(e.to_string()))?;
    }

    let Some(harness) = harness else {
        // Harness-specific rules are enforced by the daemon once it resolves
        // the custom provider's configured harness.
        config.personality = normalize_personality(config.personality.as_deref())
            .map_err(|error| ServiceError::validation_failed(error.to_string()))?;
        return Ok(config);
    };
    if config.reasoning_effort.is_some() {
        config.reasoning_effort =
            normalize_harness_reasoning_effort(harness, config.reasoning_effort.as_deref())
                .map_err(|e| ServiceError::validation_failed(e.to_string()))?;
    }
    config.personality = normalize_harness_personality(harness, config.personality.as_deref())
        .map_err(|error| ServiceError::validation_failed(error.to_string()))?;
    if config.verbosity.is_some() && harness != StepHarness::Codex {
        return Err(ServiceError::validation_failed(
            "verbosity is currently supported only on the codex harness (--provider openai or a codex custom provider)",
        ));
    }
    validate_harness_agent_config(harness, &config)
        .map_err(|error| ServiceError::validation_failed(error.to_string()))?;
    Ok(config)
}

impl StepAddCommand {
    fn agent_config_flags_present(&self, step_type: &StepType) -> bool {
        let shortcuts = *step_type != StepType::StructuredInference
            && (self.model.is_some() || self.provider.is_some());
        self.agent_config.is_some()
            || shortcuts
            || self.codex_model_provider.is_some()
            || self.reasoning_effort.is_some()
            || self.speed_tier.is_some()
            || self.personality.is_some()
            || self.verbosity.is_some()
    }

    /// Config fields written by the given flags.
    fn config_fields(&self, step_type: &StepType) -> Vec<&'static str> {
        let structured = *step_type == StepType::StructuredInference;
        [
            ("script", self.script.is_some()),
            ("prompt", self.prompt.is_some()),
            ("output_schema", self.output_schema.is_some()),
            ("agents", !self.agent.is_empty()),
            ("skills", !self.skill.is_empty()),
            ("agent_config", self.agent_config_flags_present(step_type)),
            ("route_config", self.route_config.is_some()),
            ("session", self.children_session.is_some()),
            ("role", self.role.is_some()),
            ("question", self.question.is_some()),
            ("artifact", self.artifact.is_some()),
            ("provider", structured && self.provider.is_some()),
            ("model", structured && self.model.is_some()),
            ("state", self.state.is_some()),
            ("questions", self.questions.is_some()),
        ]
        .into_iter()
        .filter_map(|(field, present)| present.then_some(field))
        .collect()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    fn build_kind(&self, step_type: &StepType) -> Result<StepKind, ServiceError> {
        let output_schema = parse_json_flag(self.output_schema.as_deref(), "--output-schema")?;
        if *step_type == StepType::Execute {
            let script = self
                .script
                .as_deref()
                .ok_or_else(|| ServiceError::validation_failed("execute steps require --script"))?;
            let output_schema = output_schema.ok_or_else(|| {
                ServiceError::validation_failed("execute steps require --output-schema")
            })?;
            let config = ExecuteConfig {
                version: STEP_CONFIG_VERSION,
                script: read_flag_value(script, "--script")?,
                context: None,
                output_schema,
            };
            config.validate()?;
            return Ok(StepConfig::Execute(config).into());
        }
        let route_config = parse_json_flag(self.route_config.as_deref(), "--route-config")?;

        let mut kind = StepKind::default_for(step_type).ok_or_else(|| {
            ServiceError::validation_failed(format!("{step_type} steps require a config"))
        })?;
        let config = match &mut kind {
            StepKind::Configured(config) => Some(config),
            StepKind::Stop | StepKind::Finish | StepKind::Unsupported(_) => None,
        };
        match config {
            Some(StepConfig::LlmInference(config)) => {
                config.prompt = self.prompt.clone();
                config.output_schema = output_schema;
                config.agents = self.agent.clone();
                config.skills = self.skill.clone();
                config.agent_config = build_overlayed_agent_config(
                    AgentConfig::new(),
                    self.agent_config.as_deref(),
                    self.harness.map(Into::into),
                    AgentConfigOverrides {
                        provider: parse_agent_provider(self.provider.as_deref())?,
                        model: self.model.as_deref(),
                        codex_model_provider: self.codex_model_provider.as_deref(),
                        reasoning_effort: self.reasoning_effort.as_deref(),
                        speed_tier: self.speed_tier.map(Into::into),
                        personality: self.personality.as_deref(),
                        verbosity: self.verbosity.map(Into::into),
                    },
                )?;
            }
            Some(StepConfig::StructuredInference(config)) => {
                config.provider = self.provider.clone();
                config.model = self.model.clone();
                config.state = parse_state_flag(self.state.as_deref())?;
                config.questions = parse_questions_flag(self.questions.as_deref())?;
            }
            Some(StepConfig::Route(config)) => config.route_config = route_config,
            Some(StepConfig::WaitChildren(config)) => {
                config.output_schema = output_schema;
                config.session = self
                    .children_session
                    .as_ref()
                    .map(SessionArg::directive)
                    .transpose()?;
            }
            Some(StepConfig::HumanInput(config)) => {
                config.role = self
                    .role
                    .as_deref()
                    .map(|value| read_flag_value(value, "--role"))
                    .transpose()?;
                config.question = self
                    .question
                    .as_deref()
                    .map(|value| read_flag_value(value, "--question"))
                    .transpose()?;
                config.artifact = self.artifact.clone();
                config.output_schema = output_schema;
            }
            Some(StepConfig::Execute(_)) | None => {}
        }
        Ok(kind)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub async fn execute_result(&self, service: &dyn StepService) -> Result<String, ServiceError> {
        let workflow_id = self.workflow.to_lowercase();
        let step_type: StepType = self.step_type.clone().into();

        match (&step_type, self.harness) {
            (StepType::Execute, Some(_)) => {
                return Err(ServiceError::validation_failed(
                    "--harness is not supported for execute steps",
                ));
            }
            (StepType::Execute, None) | (_, Some(_)) => {}
            (_, None) => {
                return Err(ServiceError::validation_failed(
                    "--harness is required for this step type",
                ));
            }
        }

        let transitions_to: Vec<String> = self
            .transitions_to
            .iter()
            .map(|id| id.to_lowercase())
            .collect();
        validate_step_transitions(&step_type, &transitions_to)?;
        validate_transition_sessions(&self.transition_sessions, &transitions_to)?;
        validate_config_fields(&step_type, self.config_fields(&step_type))?;

        let persistence_options =
            parse_json_flag(self.persistence_options.as_deref(), "--persistence-options")?;
        let kind = self.build_kind(&step_type)?;

        let mut step = Step::new(&self.name, crate::commands::id(&workflow_id)?)
            .with_kind(kind)
            .with_order(self.order)
            .with_transitions_to(crate::commands::ids(&transitions_to)?);

        for arg in &self.transition_sessions {
            let session = arg
                .session
                .as_ref()
                .map(SessionArg::directive)
                .transpose()?
                .ok_or_else(|| {
                    ServiceError::validation_failed(format!(
                        "--transition-session {}=none only applies to vtb step update",
                        arg.to
                    ))
                })?;
            step = step.with_transition_session(crate::commands::id(&arg.to)?, session);
        }

        if let Some(harness) = self.harness {
            step = step.with_harness(harness.into());
        }

        if let Some(options) = persistence_options {
            step = step.with_persistence_options(options);
        }
        if let Some(goal) = &self.goal {
            step = step.with_goal(goal);
        }

        let created = if let Some(id) = &self.id {
            service
                .create_step_with_id(crate::commands::id(&id.to_lowercase())?, &step)
                .await?
        } else {
            service.create_step(&step).await?
        };

        Ok(created
            .id
            .as_ref()
            .map(|t| t.to_string())
            .unwrap_or_else(|| "unknown".to_string()))
    }

    /// Execute the add step command.
    ///
    /// Creates a new step with the specified options and stores it in the database.
    ///
    /// # Arguments
    ///
    /// * `service` - Reference to the step service
    ///
    /// # Errors
    ///
    /// Returns `ServiceError` if:
    /// - The name is empty
    /// - The workflow doesn't exist
    /// - Service operations fail
    pub async fn execute(&self, service: &dyn StepService) -> Result<String, ServiceError> {
        let step_id = self.execute_result(service).await?;
        Ok(format!("Created step: {}", step_id))
    }
}

/// List all steps for a workflow
#[derive(Debug, Args)]
pub struct StepListCommand {
    /// ID of the workflow to list steps for
    #[arg(required = true, value_parser = crate::commands::parse_uuid("workflow ID"))]
    pub workflow: String,
}

impl StepListCommand {
    /// Fetch steps for the workflow, returning the raw Step objects.
    pub async fn list_steps(&self, service: &dyn StepService) -> Result<Vec<Step>, ServiceError> {
        let workflow_id = self.workflow.to_lowercase();
        service
            .list_steps_for_workflow(crate::commands::id(&workflow_id)?)
            .await
    }

    /// Execute the list steps command.
    ///
    /// Fetches all steps for the given workflow from the database and returns a formatted list.
    ///
    /// # Arguments
    ///
    /// * `service` - Reference to the step service
    ///
    /// # Errors
    ///
    /// Returns `ServiceError` if service operations fail.
    pub async fn execute(&self, service: &dyn StepService) -> Result<String, ServiceError> {
        let steps = self.list_steps(service).await?;

        if steps.is_empty() {
            return Ok(format!("No steps found for workflow '{}'", self.workflow));
        }

        let output = steps
            .iter()
            .map(|s| {
                let id =
                    s.id.as_ref()
                        .map(|t| t.to_string())
                        .unwrap_or_else(|| "?".to_string());
                let step_type = s.step_type().to_string();
                let harness = s.harness.map(StepHarness::as_str).unwrap_or(
                    if s.step_type() == StepType::Execute {
                        "(none)"
                    } else {
                        "server-default"
                    },
                );
                let model = match &s.config() {
                    Some(StepConfig::LlmInference(config)) => {
                        Some(config.agent_config.model.as_deref().unwrap_or("default"))
                    }
                    Some(StepConfig::StructuredInference(config)) => {
                        Some(config.model.as_deref().unwrap_or("(none)"))
                    }
                    _ => None,
                };
                match model {
                    Some(model) => format!(
                        "{}. {} (id: {}, type: {}, harness: {}, model: {})",
                        s.order + 1,
                        s.name,
                        id,
                        step_type,
                        harness,
                        model
                    ),
                    None => format!(
                        "{}. {} (id: {}, type: {}, harness: {})",
                        s.order + 1,
                        s.name,
                        id,
                        step_type,
                        harness,
                    ),
                }
            })
            .collect::<Vec<_>>()
            .join("\n");

        Ok(format!(
            "Steps for workflow '{}':\n{}",
            self.workflow, output
        ))
    }
}

/// Show details of a specific step
#[derive(Debug, Args)]
pub struct StepShowCommand {
    /// Step ID to show (case-insensitive)
    #[arg(required = true, value_parser = crate::commands::parse_uuid("step ID"))]
    pub id: String,
}

impl StepShowCommand {
    /// Fetch the step for structured output.
    pub async fn get_step(&self, service: &dyn StepService) -> Result<Step, ServiceError> {
        service
            .get_step(crate::commands::id(&self.id.to_lowercase())?)
            .await?
            .ok_or_else(|| ServiceError::validation_failed(format!("Step not found: {}", self.id)))
    }

    /// Execute the show step command.
    ///
    /// Fetches the step with the given ID and returns detailed information.
    ///
    /// # Arguments
    ///
    /// * `service` - Reference to the step service
    ///
    /// # Errors
    ///
    /// Returns `ServiceError::ValidationFailed` if the step doesn't exist.
    /// Returns `ServiceError` if service operations fail.
    #[expect(
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub async fn execute(&self, service: &dyn StepService) -> Result<String, ServiceError> {
        let s = self.get_step(service).await?;
        let id =
            s.id.as_ref()
                .map(|t| t.to_string())
                .unwrap_or_else(|| "?".to_string());
        let workflow_id = s.workflow_id.to_string();
        let goal = s.goal.as_deref().unwrap_or("(none)");

        let transitions = if s.transitions_to.is_empty() {
            "(none)".to_string()
        } else {
            s.transitions_to
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };
        let transition_sessions = transition_sessions(&s);

        let persistence_options = pretty_json(s.persistence_options.as_ref());

        let mut output = format!(
            r#"Step: {} - {}
============================================================

Workflow:      {}
Order:         {}
Step Type:     {}
Harness:       {}
Goal:          {}
"#,
            id,
            s.name,
            workflow_id,
            s.order,
            s.step_type(),
            s.harness.map(StepHarness::as_str).unwrap_or(
                if matches!(s.step_type(), StepType::Execute) {
                    "(none)"
                } else {
                    "server-default"
                }
            ),
            goal,
        );

        match &s.config() {
            Some(StepConfig::LlmInference(config)) => {
                output.push_str(&format!(
                    "Agents:        {}\nSkills:        {}\nModel:         {}\nPrompt:        {}\nOutput Schema: {}\n",
                    list_or_none(&config.agents),
                    list_or_none(&config.skills),
                    config.agent_config.model.as_deref().unwrap_or("default"),
                    config.prompt.as_deref().unwrap_or("(none)"),
                    pretty_json(config.output_schema.as_ref()),
                ));
            }
            Some(StepConfig::StructuredInference(config)) => {
                output.push_str(&format!(
                    "Provider:      {}\nModel:         {}\nState:         {}\nFields:        {}\n",
                    config.provider.as_deref().unwrap_or("(none)"),
                    config.model.as_deref().unwrap_or("(none)"),
                    pretty_json(config.state.as_ref()),
                    pretty_json(config.questions.as_ref()),
                ));
            }
            Some(StepConfig::Route(config)) => {
                output.push_str(&format!(
                    "Route Config:  {}\n",
                    pretty_json(config.route_config.as_ref())
                ));
                if let Some(sessions) = config.route_config.as_ref().map(route_sessions) {
                    output.push_str(&sessions);
                }
            }
            Some(StepConfig::WaitChildren(config)) => {
                output.push_str(&format!(
                    "Output Schema: {}\nChildren Session: {}\n",
                    pretty_json(config.output_schema.as_ref()),
                    config
                        .session
                        .as_ref()
                        .map_or_else(|| "(none)".to_string(), SessionDirective::to_string),
                ));
            }
            Some(StepConfig::HumanInput(config)) => {
                output.push_str(&format!(
                    "Role:          {}\nQuestion:      {}\nArtifact:      {}\nOutput Schema: {}\n",
                    config.role.as_deref().unwrap_or("(none)"),
                    config.question.as_deref().unwrap_or("(none)"),
                    config.artifact.as_deref().unwrap_or("(none)"),
                    pretty_json(config.output_schema.as_ref()),
                ));
            }
            Some(StepConfig::Execute(config)) => {
                output.push_str(&format!(
                    "Script:        {}\nOutput Schema: {}\n",
                    config.script,
                    pretty_json(Some(&config.output_schema)),
                ));
            }
            None => output.push_str("Config:        (none)\n"),
        }

        output.push_str(&format!(
            "Persistence:   {}\nTransitions:   {}\n{}Created:       {}\nUpdated:       {}",
            persistence_options,
            transitions,
            transition_sessions,
            s.created_at
                .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_else(|| "-".to_string()),
            s.updated_at
                .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_else(|| "-".to_string()),
        ));

        Ok(output)
    }
}

/// Summarizes each outgoing transition's session directive. Transitions
/// without one enter their destination with a new conversation.
fn transition_sessions(step: &Step) -> String {
    if step.transition_sessions.is_empty() {
        return String::new();
    }
    let lines = step
        .transitions_to
        .iter()
        .map(|to| {
            let session = step
                .transition_sessions
                .get(to)
                .map_or_else(|| "(none)".to_string(), SessionDirective::to_string);
            format!("  -> {to}: {session}\n")
        })
        .collect::<String>();
    format!("Transition Sessions:\n{lines}")
}

/// Summarizes each route decision's session directive. Decisions without one
/// enter their destination with a new conversation.
fn route_sessions(route_config: &serde_json::Value) -> String {
    let rules = route_config
        .get("rules")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, rule)| {
            let id = rule
                .get("id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("?");
            (format!("rules[{index}] {id}"), rule.get("session"))
        });
    let default = route_config
        .get("default")
        .filter(|default| !default.is_null())
        .map(|default| ("default".to_string(), default.get("session")));
    let lines = rules
        .chain(default)
        .map(|(decision, session)| format!("  {decision}: {}\n", session_directive(session)))
        .collect::<String>();
    if lines.is_empty() {
        String::new()
    } else {
        format!("Route Sessions:\n{lines}")
    }
}

fn session_directive(session: Option<&serde_json::Value>) -> String {
    let Some(session) = session else {
        return "(none)".to_string();
    };
    let Some(mode) = session.get("mode").and_then(serde_json::Value::as_str) else {
        return session.to_string();
    };
    match session.get("step_id").and_then(serde_json::Value::as_str) {
        Some(step_id) => format!("{mode} step {step_id}"),
        None if mode == "new" => mode.to_string(),
        None => format!("{mode} destination"),
    }
}

fn list_or_none(values: &[String]) -> String {
    if values.is_empty() {
        "(none)".to_string()
    } else {
        values.join(", ")
    }
}

fn pretty_json(value: Option<&serde_json::Value>) -> String {
    value
        .map(|v| serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string()))
        .unwrap_or_else(|| "(none)".to_string())
}

/// Update a step's properties
#[derive(Debug, Default, Args)]
pub struct StepUpdateCommand {
    /// Step ID to update (case-insensitive)
    #[arg(required = true, value_parser = crate::commands::parse_uuid("step ID"))]
    pub id: String,

    /// New name for the step
    #[arg(long)]
    pub name: Option<String>,

    /// New goal for the step
    #[arg(long, short)]
    pub goal: Option<String>,

    /// Select the runtime harness for this step.
    #[arg(long, value_enum)]
    pub harness: Option<CliHarness>,

    /// New agents list (replaces existing)
    #[arg(long, short = 'a')]
    pub agent: Vec<String>,

    /// Clear all agents
    #[arg(long)]
    pub clear_agents: bool,

    /// New skills list (replaces existing)
    #[arg(long, short = 's')]
    pub skill: Vec<String>,

    /// Clear all skills
    #[arg(long)]
    pub clear_skills: bool,

    /// New prompt for the step
    #[arg(long)]
    pub prompt: Option<String>,

    /// New Rhai script for an execute step, inline or `@path`. Runtime namespaces:
    /// task, execution, inputs, steps, workflow, artifacts.
    #[arg(long, value_name = "SCRIPT|@PATH", allow_hyphen_values = true)]
    pub script: Option<String>,

    /// Clear the existing prompt
    #[arg(long)]
    pub clear_prompt: bool,

    /// Full agent config as a JSON string (e.g. '{"model":"opus","max_budget_usd":5.0}')
    #[arg(long, value_name = "JSON")]
    pub agent_config: Option<String>,

    /// New model: `config.model` for structured_inference steps, otherwise a
    /// convenience shortcut for agent_config.model
    #[arg(long, short)]
    pub model: Option<String>,

    /// New Codex upstream model provider from ~/.codex/config.toml (alias: --codex-provider).
    ///
    /// Convenience shortcut for `agent_config.codex_model_provider`. Only
    /// valid when the resulting provider is OpenAI/Codex.
    #[arg(long, alias = "codex-provider", value_name = "PROVIDER")]
    pub codex_model_provider: Option<String>,

    /// New OpenAI/Codex reasoning effort (low, medium, high, xhigh).
    ///
    /// Convenience shortcut for `agent_config.reasoning_effort`. Only valid
    /// when the resulting provider is OpenAI/Codex.
    #[arg(long, value_name = "EFFORT")]
    pub reasoning_effort: Option<String>,

    /// New provider serving speed preference.
    #[arg(long, value_enum)]
    pub speed_tier: Option<CliSpeedTier>,

    /// New provider style identifier.
    #[arg(long)]
    pub personality: Option<String>,

    /// New output detail level (alias: --output-verbosity).
    #[arg(long, alias = "output-verbosity", value_enum)]
    pub verbosity: Option<CliOutputVerbosity>,

    /// Clear the speed preference.
    #[arg(long)]
    pub clear_speed_tier: bool,

    /// Clear the personality setting.
    #[arg(long)]
    pub clear_personality: bool,

    /// Clear the output verbosity setting.
    #[arg(long)]
    pub clear_verbosity: bool,

    /// New provider for this step (alias: --model-provider).
    ///
    /// For structured_inference steps this is `config.provider`. Otherwise it
    /// is a convenience shortcut for `agent_config.provider`: a built-in
    /// provider (anthropic, openai) or a custom `[providers.<id>]` ID; use
    /// `--agent-config` JSON for any field this flag does not cover.
    #[arg(long, alias = "model-provider", value_name = "PROVIDER")]
    pub provider: Option<String>,

    /// New input of a structured_inference step: JSON object, array, or
    /// string, or a plain string template; `@path` reads it from a file
    #[arg(long, value_name = "JSON|STRING")]
    pub state: Option<String>,

    /// New provider-shaped System One questions for a structured_inference step, inline or `@path`
    #[arg(long, value_name = "JSON")]
    pub questions: Option<String>,

    /// New output schema as a JSON string
    #[arg(long, value_name = "JSON")]
    pub output_schema: Option<String>,

    /// Clear the output schema
    #[arg(long)]
    pub clear_output_schema: bool,

    /// Replace the orchestrator-owned persistence configuration with JSON
    #[arg(long, value_name = "JSON")]
    pub persistence_options: Option<String>,

    /// Clear the orchestrator-owned persistence configuration
    #[arg(long)]
    pub clear_persistence_options: bool,

    /// Replace the deterministic route configuration with JSON
    #[arg(long, value_name = "JSON")]
    pub route_config: Option<String>,

    /// Clear the deterministic route configuration
    #[arg(long)]
    pub clear_route_config: bool,

    /// Set the session every child run of a wait_children step enters with:
    /// `fork:<STEP>`, where STEP is an llm_inference step of this workflow
    #[arg(long, value_name = "fork:STEP", value_parser = parse_session_arg)]
    pub children_session: Option<SessionArg>,

    /// Clear the wait_children session; children start new conversations
    #[arg(long)]
    pub clear_children_session: bool,

    /// New role of a human_input step, inline or `@path`
    #[arg(long, value_name = "TEXT|@PATH")]
    pub role: Option<String>,

    /// Clear the human_input role; the generic role applies
    #[arg(long)]
    pub clear_role: bool,

    /// New question of a human_input step, inline or `@path`
    #[arg(long, value_name = "TEXT|@PATH")]
    pub question: Option<String>,

    /// Clear the human_input question
    #[arg(long)]
    pub clear_question: bool,

    /// New logical name of the artifact that resolves a human_input step
    #[arg(long, value_name = "NAME")]
    pub artifact: Option<String>,

    /// Clear the human_input artifact name
    #[arg(long)]
    pub clear_artifact: bool,

    /// New order for the step
    #[arg(long, short)]
    pub order: Option<i32>,

    /// New transitions_to list (replaces existing)
    #[arg(long = "transition-to", short = 't', value_parser = crate::commands::parse_uuid("transition target ID"))]
    pub transitions_to: Vec<String>,

    /// Clear all transitions
    #[arg(long)]
    pub clear_transitions: bool,

    /// Set the session directive of an outgoing transition:
    /// `<TO>=<new|resume|fork>[:<STEP>]`, or `<TO>=none` to clear it.
    /// Transitions not named keep their directive. Repeat for each transition
    #[arg(long = "transition-session", value_name = "TO=MODE[:STEP]", value_parser = parse_transition_session)]
    pub transition_sessions: Vec<TransitionSessionArg>,
}

impl StepUpdateCommand {
    /// Execute the update step command.
    ///
    /// Updates the step with the specified ID.
    ///
    /// # Arguments
    ///
    /// * `service` - Reference to the step service
    ///
    /// # Errors
    ///
    /// Returns `ServiceError` if the step doesn't exist or service operations fail.
    fn agent_config_flags_present(&self, step_type: &StepType) -> bool {
        let shortcuts = *step_type != StepType::StructuredInference
            && (self.model.is_some() || self.provider.is_some());
        self.agent_config.is_some()
            || shortcuts
            || self.codex_model_provider.is_some()
            || self.reasoning_effort.is_some()
            || self.speed_tier.is_some()
            || self.personality.is_some()
            || self.verbosity.is_some()
            || self.clear_speed_tier
            || self.clear_personality
            || self.clear_verbosity
    }

    fn sets_provider(&self) -> bool {
        self.provider.is_some()
            || self
                .agent_config
                .as_deref()
                .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
                .is_some_and(|config| config.get("provider").is_some_and(|p| !p.is_null()))
    }

    /// Config fields written (set or cleared) by the given flags.
    fn config_fields(&self, step_type: &StepType) -> Vec<&'static str> {
        let structured = *step_type == StepType::StructuredInference;
        [
            ("script", self.script.is_some()),
            ("prompt", self.prompt.is_some() || self.clear_prompt),
            (
                "output_schema",
                self.output_schema.is_some() || self.clear_output_schema,
            ),
            ("agents", !self.agent.is_empty() || self.clear_agents),
            ("skills", !self.skill.is_empty() || self.clear_skills),
            ("agent_config", self.agent_config_flags_present(step_type)),
            (
                "route_config",
                self.route_config.is_some() || self.clear_route_config,
            ),
            (
                "session",
                self.children_session.is_some() || self.clear_children_session,
            ),
            ("role", self.role.is_some() || self.clear_role),
            ("question", self.question.is_some() || self.clear_question),
            ("artifact", self.artifact.is_some() || self.clear_artifact),
            ("provider", structured && self.provider.is_some()),
            ("model", structured && self.model.is_some()),
            ("state", self.state.is_some()),
            ("questions", self.questions.is_some()),
        ]
        .into_iter()
        .filter_map(|(field, present)| present.then_some(field))
        .collect()
    }

    #[expect(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub async fn execute(&self, service: &dyn StepService) -> Result<String, ServiceError> {
        let existing = service
            .get_step(crate::commands::id(&self.id.to_lowercase())?)
            .await?
            .ok_or_else(|| {
                ServiceError::validation_failed(format!("Step not found: {}", self.id))
            })?;

        if existing.step_type() == StepType::Execute && self.harness.is_some() {
            return Err(ServiceError::validation_failed(
                "--harness is not supported for execute steps",
            ));
        }
        if existing.step_type() != StepType::Execute
            && self.harness.is_none()
            && self.sets_provider()
        {
            return Err(ServiceError::validation_failed(
                "--harness is required when setting the provider",
            ));
        }

        for (set, clear, flags) in [
            (
                self.prompt.is_some(),
                self.clear_prompt,
                "--prompt and --clear-prompt",
            ),
            (
                self.output_schema.is_some(),
                self.clear_output_schema,
                "--output-schema and --clear-output-schema",
            ),
            (
                self.route_config.is_some(),
                self.clear_route_config,
                "--route-config and --clear-route-config",
            ),
            (
                self.children_session.is_some(),
                self.clear_children_session,
                "--children-session and --clear-children-session",
            ),
            (
                self.role.is_some(),
                self.clear_role,
                "--role and --clear-role",
            ),
            (
                self.question.is_some(),
                self.clear_question,
                "--question and --clear-question",
            ),
            (
                self.artifact.is_some(),
                self.clear_artifact,
                "--artifact and --clear-artifact",
            ),
        ] {
            if set && clear {
                return Err(ServiceError::validation_failed(format!(
                    "{flags} cannot be used together"
                )));
            }
        }

        validate_config_fields(
            &existing.step_type(),
            self.config_fields(&existing.step_type()),
        )?;

        if existing.step_type() == StepType::Execute && self.clear_output_schema {
            return Err(ServiceError::validation_failed(
                "execute steps require --output-schema; it cannot be cleared",
            ));
        }

        let resulting_transitions = if self.clear_transitions {
            Vec::new()
        } else if !self.transitions_to.is_empty() {
            self.transitions_to.clone()
        } else {
            existing
                .transitions_to
                .iter()
                .map(ToString::to_string)
                .collect()
        };
        validate_step_transitions(&existing.step_type(), &resulting_transitions)?;
        let resulting_transitions: Vec<String> = resulting_transitions
            .iter()
            .map(|id| id.to_lowercase())
            .collect();
        validate_transition_sessions(&self.transition_sessions, &resulting_transitions)?;

        let mut updates = StepUpdate::new();

        if let Some(name) = &self.name {
            updates = updates.with_name(name);
        }

        if let Some(goal) = &self.goal {
            updates = updates.with_goal(goal);
        }

        if let Some(harness) = self.harness {
            updates = updates.with_harness(harness.into());
        }

        if let Some(prompt) = &self.prompt {
            updates = updates.with_prompt(prompt);
        }
        if self.clear_prompt {
            updates = updates.clear_prompt();
        }
        if let Some(script) = &self.script {
            updates =
                updates.with_config_field("script", read_flag_value(script, "--script")?.into());
        }

        if self.clear_agents {
            updates = updates.with_agents(vec![]);
        } else if !self.agent.is_empty() {
            updates = updates.with_agents(self.agent.clone());
        }

        if self.clear_skills {
            updates = updates.with_skills(vec![]);
        } else if !self.skill.is_empty() {
            updates = updates.with_skills(self.skill.clone());
        }

        if self.clear_output_schema {
            updates = updates.with_output_schema(None);
        } else if let Some(schema) =
            parse_json_flag(self.output_schema.as_deref(), "--output-schema")?
        {
            updates = updates.with_output_schema(Some(schema));
        }

        if self.clear_persistence_options {
            updates = updates.with_persistence_options(None);
        } else if let Some(options) =
            parse_json_flag(self.persistence_options.as_deref(), "--persistence-options")?
        {
            updates = updates.with_persistence_options(Some(options));
        }

        if self.clear_route_config {
            updates = updates.with_route_config(None);
        } else if let Some(route_config) =
            parse_json_flag(self.route_config.as_deref(), "--route-config")?
        {
            updates = updates.with_route_config(Some(route_config));
        }

        if self.clear_children_session {
            updates = updates.with_config_field("session", serde_json::Value::Null);
        } else if let Some(session) = &self.children_session {
            let directive = session.directive()?;
            let session = serde_json::to_value(directive).map_err(|e| {
                ServiceError::validation_failed(format!("Invalid --children-session: {e}"))
            })?;
            updates = updates.with_config_field("session", session);
        }

        if self.clear_role {
            updates = updates.with_config_field("role", serde_json::Value::Null);
        } else if let Some(role) = &self.role {
            updates = updates.with_config_field("role", read_flag_value(role, "--role")?.into());
        }

        if self.clear_question {
            updates = updates.with_config_field("question", serde_json::Value::Null);
        } else if let Some(question) = &self.question {
            updates = updates
                .with_config_field("question", read_flag_value(question, "--question")?.into());
        }

        if self.clear_artifact {
            updates = updates.with_config_field("artifact", serde_json::Value::Null);
        } else if let Some(artifact) = &self.artifact {
            updates = updates.with_config_field("artifact", artifact.as_str().into());
        }

        if let Some(order) = self.order {
            updates = updates.with_order(order);
        }

        if existing.step_type() == StepType::StructuredInference {
            if let Some(provider) = &self.provider {
                updates = updates.with_config_field("provider", provider.as_str().into());
            }
            if let Some(model) = &self.model {
                updates = updates.with_config_field("model", model.as_str().into());
            }
        }
        if let Some(state) = parse_state_flag(self.state.as_deref())? {
            updates = updates.with_config_field("state", state);
        }
        if let Some(questions) = parse_questions_flag(self.questions.as_deref())? {
            updates = updates.with_config_field("questions", questions);
        }

        if self.agent_config_flags_present(&existing.step_type()) {
            let step_harness = self.harness.map(Into::into).or(existing.harness);
            let mut agent_config = build_overlayed_agent_config(
                existing.agent_config().cloned().unwrap_or_default(),
                self.agent_config.as_deref(),
                step_harness,
                AgentConfigOverrides {
                    provider: parse_agent_provider(self.provider.as_deref())?,
                    model: self.model.as_deref(),
                    codex_model_provider: self.codex_model_provider.as_deref(),
                    reasoning_effort: self.reasoning_effort.as_deref(),
                    speed_tier: self.speed_tier.map(Into::into),
                    personality: self.personality.as_deref(),
                    verbosity: self.verbosity.map(Into::into),
                },
            )?;
            if self.clear_speed_tier {
                agent_config.speed_tier = None;
            }
            if self.clear_personality {
                agent_config.personality = None;
            }
            if self.clear_verbosity {
                agent_config.verbosity = None;
            }
            let config_value = serde_json::to_value(&agent_config).map_err(|e| {
                ServiceError::validation_failed(format!("Invalid agent config: {}", e))
            })?;
            updates = updates.with_agent_config(config_value);
        }

        if self.clear_transitions {
            updates = updates.with_transitions_to(vec![]);
        } else if !self.transitions_to.is_empty() {
            let transitions: Vec<String> = self
                .transitions_to
                .iter()
                .map(|id| id.to_lowercase())
                .collect();
            updates = updates.with_transitions_to(crate::commands::ids(&transitions)?);
        }
        for arg in &self.transition_sessions {
            updates = updates.with_transition_session(
                crate::commands::id(&arg.to)?,
                arg.session
                    .as_ref()
                    .map(SessionArg::directive)
                    .transpose()?,
            );
        }

        if existing.step_type() == StepType::Execute
            && let Some(patch) = &updates.config
        {
            let mut candidate = existing;
            apply_config_patch(&mut candidate, patch)?;
        }

        service
            .update_step(crate::commands::id(&self.id.to_lowercase())?, &updates)
            .await?;

        Ok(format!("Updated step: {}", self.id))
    }
}

/// Delete a step
#[derive(Debug, Args)]
pub struct StepDeleteCommand {
    /// Step ID to delete (case-insensitive)
    #[arg(required = true, value_parser = crate::commands::parse_uuid("step ID"))]
    pub id: String,

    /// Accepted for compatibility; step deletion does not prompt for confirmation
    #[arg(long, short)]
    pub force: bool,
}

impl StepDeleteCommand {
    /// Execute the delete step command.
    ///
    /// Deletes the step with the specified ID.
    ///
    /// # Arguments
    ///
    /// * `service` - Reference to the step service
    ///
    /// # Errors
    ///
    /// Returns `ServiceError` if the step doesn't exist or service operations fail.
    pub async fn execute(&self, service: &dyn StepService) -> Result<String, ServiceError> {
        let id = self.id.to_lowercase();
        let existing = service.get_step(crate::commands::id(&id)?).await?;
        if existing.is_none() {
            return Err(ServiceError::validation_failed(format!(
                "Step not found: {}",
                self.id
            )));
        }

        service.delete_step(crate::commands::id(&id)?).await?;

        Ok(format!("Deleted step: {}", self.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    /// Test struct to parse commands
    #[derive(Debug, Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: StepCommand,
    }

    #[test]
    fn execute_add_parses_without_harness_and_update_accepts_script_file() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "Transform",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--step-type",
            "execute",
            "--script",
            "#{ total: steps.producer.output.quantity * 2 }",
            "--output-schema",
            r#"{"type":"object"}"#,
        ])
        .unwrap();
        let StepCommand::Add(cmd) = cli.command else {
            panic!("expected add")
        };
        assert_eq!(StepType::from(cmd.step_type.clone()), StepType::Execute);
        assert!(cmd.harness.is_none());
        assert_eq!(
            cmd.script.as_deref(),
            Some("#{ total: steps.producer.output.quantity * 2 }")
        );
        assert_eq!(cmd.output_schema.as_deref(), Some(r#"{"type":"object"}"#));

        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-000000000007",
            "--script",
            "@transform.rhai",
        ])
        .unwrap();
        let StepCommand::Update(cmd) = cli.command else {
            panic!("expected update")
        };
        assert_eq!(cmd.script.as_deref(), Some("@transform.rhai"));
        assert!(cmd.output_schema.is_none());
        assert!(cmd.harness.is_none());
    }

    #[test]
    fn execute_script_accepts_leading_hyphens() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "Transform",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--step-type",
            "execute",
            "--script",
            "-1",
            "--output-schema",
            "{}",
        ])
        .unwrap();
        let StepCommand::Add(cmd) = cli.command else {
            panic!("expected add")
        };
        assert_eq!(cmd.script.as_deref(), Some("-1"));

        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-000000000007",
            "--script",
            "-2",
        ])
        .unwrap();
        let StepCommand::Update(cmd) = cli.command else {
            panic!("expected update")
        };
        assert_eq!(cmd.script.as_deref(), Some("-2"));
    }

    #[test]
    fn existing_step_types_still_require_harness() {
        for step_type in [
            "llm_inference",
            "structured_inference",
            "route",
            "wait_children",
            "human_input",
            "stop",
            "finish",
        ] {
            let error = TestCli::try_parse_from([
                "test",
                "add",
                "Step",
                "--workflow",
                "a1b2c3d4-0000-4000-8000-000000000006",
                "--step-type",
                step_type,
            ])
            .unwrap_err();
            assert_eq!(
                error.kind(),
                clap::error::ErrorKind::MissingRequiredArgument
            );
            assert!(
                error.to_string().contains("--harness"),
                "{step_type}: {error}"
            );
        }
        assert!(
            TestCli::try_parse_from([
                "test",
                "add",
                "Step",
                "--workflow",
                "a1b2c3d4-0000-4000-8000-000000000006",
            ])
            .is_err()
        );
    }

    #[test]
    fn execute_script_help_names_rhai_and_all_runtime_namespaces() {
        for subcommand in ["add", "update"] {
            let error = TestCli::try_parse_from(["test", subcommand, "--help"]).unwrap_err();
            assert_eq!(error.kind(), clap::error::ErrorKind::DisplayHelp);
            let help = error.to_string();
            assert!(help.contains("Rhai"), "{help}");
            assert!(help.contains("@path"), "{help}");
            assert!(
                help.contains("task, execution, inputs, steps, workflow, artifacts"),
                "{help}"
            );
        }
    }

    #[test]
    fn execute_has_no_authored_input_or_context_flags() {
        for flag in ["--input", "--context"] {
            let error = TestCli::try_parse_from([
                "test",
                "add",
                "Transform",
                "--workflow",
                "a1b2c3d4-0000-4000-8000-000000000006",
                "--step-type",
                "execute",
                flag,
                "{}",
            ])
            .unwrap_err();
            assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument);
        }
    }

    #[test]
    fn test_step_add_parses() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Review",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Add(cmd) => {
                assert_eq!(cmd.name, "Review");
                assert_eq!(cmd.workflow, "a1b2c3d4-0000-4000-8000-000000000006");
                assert_eq!(cmd.order, 0);
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_with_all_options() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Deploy",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000007",
            "--id",
            "a1b2c3d4-0000-4000-8000-000000000008",
            "--model",
            "sonnet",
            "--order",
            "3",
            "--transition-to",
            "a1b2c3d4-0000-4000-8000-000000000009",
            "--transition-to",
            "a1b2c3d4-0000-4000-8000-00000000000a",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Add(cmd) => {
                assert_eq!(cmd.name, "Deploy");
                assert_eq!(cmd.workflow, "a1b2c3d4-0000-4000-8000-000000000007");
                assert_eq!(
                    cmd.id,
                    Some("a1b2c3d4-0000-4000-8000-000000000008".to_string())
                );
                assert_eq!(cmd.model, Some("sonnet".to_string()));
                assert_eq!(cmd.order, 3);
                assert_eq!(
                    cmd.transitions_to,
                    vec![
                        "a1b2c3d4-0000-4000-8000-000000000009",
                        "a1b2c3d4-0000-4000-8000-00000000000a"
                    ]
                );
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_with_reasoning_effort_parses() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "codex",
            "Coding",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000007",
            "--provider",
            "openai",
            "--model",
            "gpt-5.5",
            "--reasoning-effort",
            "high",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Add(cmd) => {
                assert_eq!(cmd.provider.as_deref(), Some("openai"));
                assert_eq!(cmd.model.as_deref(), Some("gpt-5.5"));
                assert_eq!(cmd.reasoning_effort.as_deref(), Some("high"));
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_with_execution_settings_parses() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "codex",
            "Review",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000007",
            "--provider",
            "openai",
            "--speed-tier",
            "fast",
            "--personality",
            "friendly",
            "--verbosity",
            "high",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Add(cmd) => {
                assert!(matches!(cmd.speed_tier, Some(CliSpeedTier::Fast)));
                assert_eq!(cmd.personality.as_deref(), Some("friendly"));
                assert!(matches!(cmd.verbosity, Some(CliOutputVerbosity::High)));
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_with_codex_model_provider_alias_parses() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "codex",
            "Coding",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000007",
            "--provider",
            "openai",
            "--model",
            "deepseek/deepseek-v4-flash",
            "--codex-provider",
            "openrouter",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Add(cmd) => {
                assert_eq!(cmd.provider.as_deref(), Some("openai"));
                assert_eq!(cmd.model.as_deref(), Some("deepseek/deepseek-v4-flash"));
                assert_eq!(cmd.codex_model_provider.as_deref(), Some("openrouter"));
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_with_orchestration_questions() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Code Review",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--goal",
            "Review code for best practices",
            "--agent",
            ".claude/agents/reviewer.md",
            "--agent",
            ".claude/agents/linter.md",
            "--skill",
            "code-review",
            "--skill",
            "lint",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Add(cmd) => {
                assert_eq!(cmd.name, "Code Review");
                assert_eq!(cmd.goal, Some("Review code for best practices".to_string()));
                assert_eq!(
                    cmd.agent,
                    vec![".claude/agents/reviewer.md", ".claude/agents/linter.md"]
                );
                assert_eq!(cmd.skill, vec!["code-review", "lint"]);
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_requires_name() {
        let result = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn test_step_add_requires_workflow() {
        let result = TestCli::try_parse_from(["test", "add", "Review"]);
        assert!(result.is_err());
    }

    #[test]
    fn test_step_list_parses() {
        let cli = TestCli::try_parse_from(["test", "list", "a1b2c3d4-0000-4000-8000-000000000006"]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::List(cmd) => {
                assert_eq!(cmd.workflow, "a1b2c3d4-0000-4000-8000-000000000006");
            }
            _ => panic!("Expected List command"),
        }
    }

    #[test]
    fn test_step_list_requires_workflow() {
        let result = TestCli::try_parse_from(["test", "list"]);
        assert!(result.is_err());
    }

    #[test]
    fn test_step_show_parses() {
        let cli = TestCli::try_parse_from(["test", "show", "a1b2c3d4-0000-4000-8000-00000000000b"]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Show(cmd) => {
                assert_eq!(cmd.id, "a1b2c3d4-0000-4000-8000-00000000000b");
            }
            _ => panic!("Expected Show command"),
        }
    }

    #[test]
    fn test_step_show_requires_id() {
        let result = TestCli::try_parse_from(["test", "show"]);
        assert!(result.is_err());
    }

    #[test]
    fn test_step_update_parses() {
        let cli =
            TestCli::try_parse_from(["test", "update", "a1b2c3d4-0000-4000-8000-00000000000b"]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Update(cmd) => {
                assert_eq!(cmd.id, "a1b2c3d4-0000-4000-8000-00000000000b");
                assert!(cmd.name.is_none());
                assert!(cmd.model.is_none());
                assert!(cmd.order.is_none());
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_update_with_all_options() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--name",
            "Code Review",
            "--model",
            "opus",
            "--order",
            "5",
            "--transition-to",
            "a1b2c3d4-0000-4000-8000-00000000000c",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Update(cmd) => {
                assert_eq!(cmd.id, "a1b2c3d4-0000-4000-8000-00000000000b");
                assert_eq!(cmd.name, Some("Code Review".to_string()));
                assert_eq!(cmd.model, Some("opus".to_string()));
                assert_eq!(cmd.order, Some(5));
                assert_eq!(
                    cmd.transitions_to,
                    vec!["a1b2c3d4-0000-4000-8000-00000000000c"]
                );
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_update_with_reasoning_effort_parses() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--reasoning-effort",
            "xhigh",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Update(cmd) => {
                assert_eq!(cmd.reasoning_effort.as_deref(), Some("xhigh"));
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_update_with_execution_settings_and_clear_flags_parses() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--speed-tier",
            "default",
            "--personality",
            "pragmatic",
            "--output-verbosity",
            "low",
            "--clear-speed-tier",
            "--clear-personality",
            "--clear-verbosity",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Update(cmd) => {
                assert!(matches!(cmd.speed_tier, Some(CliSpeedTier::Default)));
                assert_eq!(cmd.personality.as_deref(), Some("pragmatic"));
                assert!(matches!(cmd.verbosity, Some(CliOutputVerbosity::Low)));
                assert!(cmd.clear_speed_tier);
                assert!(cmd.clear_personality);
                assert!(cmd.clear_verbosity);
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_update_with_codex_model_provider_parses() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--codex-model-provider",
            "zai",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Update(cmd) => {
                assert_eq!(cmd.codex_model_provider.as_deref(), Some("zai"));
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_update_with_clear_transitions() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--clear-transitions",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Update(cmd) => {
                assert!(cmd.clear_transitions);
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_update_with_orchestration_questions() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--goal",
            "Updated goal",
            "--agent",
            ".claude/agents/new-agent.md",
            "--skill",
            "new-skill",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Update(cmd) => {
                assert_eq!(cmd.goal, Some("Updated goal".to_string()));
                assert_eq!(cmd.agent, vec![".claude/agents/new-agent.md"]);
                assert_eq!(cmd.skill, vec!["new-skill"]);
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_update_clear_agents_and_skills() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--clear-agents",
            "--clear-skills",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Update(cmd) => {
                assert!(cmd.clear_agents);
                assert!(cmd.clear_skills);
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_delete_parses() {
        let cli =
            TestCli::try_parse_from(["test", "delete", "a1b2c3d4-0000-4000-8000-00000000000b"]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Delete(cmd) => {
                assert_eq!(cmd.id, "a1b2c3d4-0000-4000-8000-00000000000b");
                assert!(!cmd.force);
            }
            _ => panic!("Expected Delete command"),
        }
    }

    #[test]
    fn test_step_delete_with_force() {
        let cli = TestCli::try_parse_from([
            "test",
            "delete",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--force",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Delete(cmd) => {
                assert!(cmd.force);
            }
            _ => panic!("Expected Delete command"),
        }
    }

    #[test]
    fn test_step_delete_requires_id() {
        let result = TestCli::try_parse_from(["test", "delete"]);
        assert!(result.is_err());
    }

    #[test]
    fn test_step_command_debug() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Test Step",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
        ])
        .unwrap();
        let debug_str = format!("{:?}", cli.command);
        assert!(
            debug_str.contains("Add") && debug_str.contains("Test Step"),
            "Debug output should contain Add variant and name field value"
        );
    }

    #[test]
    fn test_step_add_with_prompt() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Review",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--prompt",
            "Review the code for quality",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Add(cmd) => {
                assert_eq!(cmd.prompt, Some("Review the code for quality".to_string()));
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_with_route_config() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Router",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--step-type",
            "route",
            "--route-config",
            r#"{"version":1,"rules":[]}"#,
        ])
        .unwrap();
        match cli.command {
            StepCommand::Add(cmd) => {
                assert_eq!(
                    cmd.route_config,
                    Some(r#"{"version":1,"rules":[]}"#.to_string())
                );
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_with_agent_config_json() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Deploy",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--agent-config",
            r#"{"model":"opus","max_budget_usd":5.0}"#,
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Add(cmd) => {
                assert_eq!(
                    cmd.agent_config,
                    Some(r#"{"model":"opus","max_budget_usd":5.0}"#.to_string())
                );
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_with_agent_config_and_model() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Deploy",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--agent-config",
            r#"{"model":"sonnet","max_budget_usd":5.0}"#,
            "--model",
            "opus",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Add(cmd) => {
                assert_eq!(
                    cmd.agent_config,
                    Some(r#"{"model":"sonnet","max_budget_usd":5.0}"#.to_string())
                );
                assert_eq!(cmd.model, Some("opus".to_string()));
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_update_with_prompt() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--prompt",
            "New prompt text",
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Update(cmd) => {
                assert_eq!(cmd.prompt, Some("New prompt text".to_string()));
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_update_with_route_config_and_prompt_clear() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--route-config",
            r#"{"version":1}"#,
            "--clear-prompt",
        ])
        .unwrap();
        match cli.command {
            StepCommand::Update(cmd) => {
                assert_eq!(cmd.route_config, Some(r#"{"version":1}"#.to_string()));
                assert!(cmd.clear_prompt);
                assert!(!cmd.clear_route_config);
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_update_with_route_config_clear() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--clear-route-config",
        ])
        .unwrap();
        match cli.command {
            StepCommand::Update(cmd) => {
                assert!(cmd.route_config.is_none());
                assert!(cmd.clear_route_config);
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_update_with_agent_config_json() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--agent-config",
            r#"{"model":"haiku","permission_mode":"plan"}"#,
        ]);
        assert!(cli.is_ok());
        match cli.unwrap().command {
            StepCommand::Update(cmd) => {
                assert_eq!(
                    cmd.agent_config,
                    Some(r#"{"model":"haiku","permission_mode":"plan"}"#.to_string())
                );
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_add_defaults_step_type_to_llm_inference() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Review",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
        ])
        .unwrap();
        match cli.command {
            StepCommand::Add(cmd) => {
                let core_type: StepType = cmd.step_type.into();
                assert_eq!(core_type, StepType::LlmInference);
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_with_step_type_route() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Router",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--step-type",
            "route",
        ])
        .unwrap();
        match cli.command {
            StepCommand::Add(cmd) => {
                let core_type: StepType = cmd.step_type.into();
                assert_eq!(core_type, StepType::Route);
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_rejects_retired_evaluate_type() {
        let result = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Checker",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--step-type",
            "evaluate",
        ]);
        assert!(result.is_err(), "evaluate should be rejected");
    }

    #[test]
    fn test_step_add_with_step_type_wait_children() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Waiter",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--step-type",
            "wait_children",
        ])
        .unwrap();
        match cli.command {
            StepCommand::Add(cmd) => {
                let core_type: StepType = cmd.step_type.into();
                assert_eq!(core_type, StepType::WaitChildren);
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_with_step_type_human_input() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Human Approval",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--step-type",
            "human_input",
        ])
        .unwrap();
        match cli.command {
            StepCommand::Add(cmd) => {
                let core_type: StepType = cmd.step_type.into();
                assert_eq!(core_type, StepType::HumanInput);
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_with_step_type_stop() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Stop",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--step-type",
            "stop",
            "--transition-to",
            "a1b2c3d4-0000-4000-8000-000000000007",
        ])
        .unwrap();
        match cli.command {
            StepCommand::Add(cmd) => {
                let core_type: StepType = cmd.step_type.into();
                assert_eq!(core_type, StepType::Stop);
                assert_eq!(cmd.transitions_to.len(), 1);
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_with_step_type_finish() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Finish",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--step-type",
            "finish",
        ])
        .unwrap();
        match cli.command {
            StepCommand::Add(cmd) => {
                let core_type: StepType = cmd.step_type.into();
                assert_eq!(core_type, StepType::Finish);
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_stop_requires_exactly_one_transition() {
        let error = validate_step_transitions(&StepType::Stop, &[]).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("exactly one outgoing transition")
        );

        let transitions = vec!["step-1".to_string(), "step-2".to_string()];
        let error = validate_step_transitions(&StepType::Stop, &transitions).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("exactly one outgoing transition")
        );

        validate_step_transitions(&StepType::Stop, &["step-1".to_string()]).unwrap();
    }

    #[test]
    fn test_finish_rejects_transitions() {
        let error =
            validate_step_transitions(&StepType::Finish, &["step-1".to_string()]).unwrap_err();
        assert!(error.to_string().contains("outgoing transitions"));
        validate_step_transitions(&StepType::Finish, &[]).unwrap();
    }

    #[test]
    fn test_step_add_with_output_schema() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Evaluator",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--output-schema",
            r#"{"type":"object","properties":{"score":{"type":"number"}}}"#,
        ])
        .unwrap();
        match cli.command {
            StepCommand::Add(cmd) => {
                assert_eq!(
                    cmd.output_schema,
                    Some(
                        r#"{"type":"object","properties":{"score":{"type":"number"}}}"#.to_string()
                    )
                );
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_with_persistence_options() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Persisted",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--persistence-options",
            r#"{"artifact":{"logical_name":"step_result"}}"#,
        ])
        .unwrap();
        match cli.command {
            StepCommand::Add(cmd) => assert_eq!(
                cmd.persistence_options,
                Some(r#"{"artifact":{"logical_name":"step_result"}}"#.to_string())
            ),
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_with_step_type_and_output_schema() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Evaluator",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--step-type",
            "wait_children",
            "--output-schema",
            r#"{"type":"object"}"#,
        ])
        .unwrap();
        match cli.command {
            StepCommand::Add(cmd) => {
                let core_type: StepType = cmd.step_type.into();
                assert_eq!(core_type, StepType::WaitChildren);
                assert_eq!(cmd.output_schema, Some(r#"{"type":"object"}"#.to_string()));
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_rejects_invalid_step_type() {
        let result = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "claude",
            "Bad",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--step-type",
            "nonexistent",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn test_step_update_rejects_step_type_flag() {
        let result = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--step-type",
            "route",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn test_step_update_with_output_schema() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--output-schema",
            r#"{"type":"string"}"#,
        ])
        .unwrap();
        match cli.command {
            StepCommand::Update(cmd) => {
                assert_eq!(cmd.output_schema, Some(r#"{"type":"string"}"#.to_string()));
                assert!(!cmd.clear_output_schema);
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_update_with_clear_output_schema() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--clear-output-schema",
        ])
        .unwrap();
        match cli.command {
            StepCommand::Update(cmd) => {
                assert!(cmd.clear_output_schema);
                assert!(cmd.output_schema.is_none());
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_update_with_persistence_options_and_clear() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--persistence-options",
            r#"{"artifact":{"logical_name":"step_result"}}"#,
            "--clear-persistence-options",
        ])
        .unwrap();
        match cli.command {
            StepCommand::Update(cmd) => {
                assert_eq!(
                    cmd.persistence_options,
                    Some(r#"{"artifact":{"logical_name":"step_result"}}"#.to_string())
                );
                assert!(cmd.clear_persistence_options);
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_update_defaults_leave_questions_unchanged() {
        let cli =
            TestCli::try_parse_from(["test", "update", "a1b2c3d4-0000-4000-8000-00000000000b"])
                .unwrap();
        match cli.command {
            StepCommand::Update(cmd) => {
                assert!(cmd.output_schema.is_none());
                assert!(!cmd.clear_output_schema);
                assert!(cmd.persistence_options.is_none());
                assert!(!cmd.clear_persistence_options);
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn test_step_add_with_provider_flag() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "typesafe",
            "Review",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--provider",
            "openai",
            "--model",
            "gpt-4o",
        ])
        .unwrap();
        match cli.command {
            StepCommand::Add(cmd) => {
                assert_eq!(cmd.provider.as_deref(), Some("openai"));
                assert_eq!(cmd.model.as_deref(), Some("gpt-4o"));
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_provider_alias_model_provider() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "typesafe",
            "Review",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--model-provider",
            "anthropic",
        ])
        .unwrap();
        match cli.command {
            StepCommand::Add(cmd) => {
                assert_eq!(cmd.provider.as_deref(), Some("anthropic"));
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn test_step_add_structured_inference_parses() {
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "typesafe",
            "Classify",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--step-type",
            "structured_inference",
            "--provider",
            "typesafe",
            "--model",
            "jev",
            "--state",
            "{{ task.title }}",
            "--questions",
            r#"{"label":{"type":"noul","instructions":"label","criteria":{"true":"label","false":"not label"}}}"#,
        ])
        .unwrap();
        match cli.command {
            StepCommand::Add(cmd) => {
                assert!(matches!(cmd.step_type, CliStepType::StructuredInference));
                assert_eq!(cmd.provider.as_deref(), Some("typesafe"));
                assert_eq!(cmd.state.as_deref(), Some("{{ task.title }}"));
                assert_eq!(
                    cmd.questions.as_deref(),
                    Some(
                        r#"{"label":{"type":"noul","instructions":"label","criteria":{"true":"label","false":"not label"}}}"#
                    )
                );
            }
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn structured_inference_no_longer_accepts_fields_flag() {
        let result = TestCli::try_parse_from([
            "test",
            "add",
            "--harness",
            "typesafe",
            "Classify",
            "--workflow",
            "a1b2c3d4-0000-4000-8000-000000000006",
            "--step-type",
            "structured_inference",
            "--fields",
            "{}",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_state_flag_decodes_json_containers_and_keeps_templates() {
        assert_eq!(
            parse_state_flag(Some(r#"{"a":1}"#)).unwrap(),
            Some(serde_json::json!({"a": 1}))
        );
        assert_eq!(
            parse_state_flag(Some(r#""quoted""#)).unwrap(),
            Some(serde_json::json!("quoted"))
        );
        assert_eq!(
            parse_state_flag(Some("{{ task.title }}")).unwrap(),
            Some(serde_json::json!("{{ task.title }}"))
        );
        assert_eq!(
            parse_state_flag(Some("42")).unwrap(),
            Some(serde_json::json!("42"))
        );
        assert!(
            parse_questions_flag(Some("not json"))
                .unwrap_err()
                .to_string()
                .contains("Invalid --questions JSON")
        );
        assert!(
            parse_questions_flag(Some(
                r#"{"label":{"type":"noul","instructions":"label","criteria":{"true":"label","false":"not label"}}}"#
            ))
            .is_ok()
        );
        assert!(parse_questions_flag(Some("[]")).is_err());
        assert!(parse_questions_flag(Some("{}")).is_err());
        assert!(parse_questions_flag(Some(r#"{"label":{"type":"string"}}"#)).is_err());
        assert!(
            parse_questions_flag(Some("@/nonexistent/vtb-questions.json"))
                .unwrap_err()
                .to_string()
                .contains("Failed to read --questions file")
        );
    }

    #[test]
    fn test_step_update_with_provider_flag() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            "a1b2c3d4-0000-4000-8000-00000000000b",
            "--provider",
            "openai",
        ])
        .unwrap();
        match cli.command {
            StepCommand::Update(cmd) => {
                assert_eq!(cmd.provider.as_deref(), Some("openai"));
            }
            _ => panic!("Expected Update command"),
        }
    }

    #[test]
    fn route_sessions_summarize_every_decision() {
        let route_config = serde_json::json!({
            "rules": [
                {"id": "again", "session": {"mode": "resume"}},
                {"id": "other", "session": {"mode": "fork", "step_id": "step-a"}},
                {"id": "fresh", "session": {"mode": "new"}},
                {"id": "plain"}
            ],
            "default": {"session": {"mode": "resume", "step_id": "step-b"}}
        });
        assert_eq!(
            route_sessions(&route_config),
            "Route Sessions:\n  rules[0] again: resume destination\n  rules[1] other: fork step step-a\n  rules[2] fresh: new\n  rules[3] plain: (none)\n  default: resume step step-b\n"
        );
        assert_eq!(
            route_sessions(&serde_json::json!({"rules": [], "default": null})),
            ""
        );
    }

    const STEP_A: &str = "a1b2c3d4-0000-4000-8000-00000000000a";
    const STEP_B: &str = "a1b2c3d4-0000-4000-8000-00000000000b";

    #[test]
    fn transition_session_flag_parses_mode_source_and_clear() {
        let resume = parse_transition_session(&format!("{STEP_A}=resume")).unwrap();
        assert_eq!(resume.to, STEP_A);
        assert_eq!(
            resume.session,
            Some(SessionArg {
                mode: SessionMode::Resume,
                step_id: None,
            })
        );

        let fork = parse_transition_session(&format!("{STEP_A}=fork:A1B2C3D4")).unwrap();
        assert_eq!(
            fork.session,
            Some(SessionArg {
                mode: SessionMode::Fork,
                step_id: Some("a1b2c3d4".to_string()),
            })
        );

        let clear = parse_transition_session(&format!("{STEP_A}=none")).unwrap();
        assert_eq!(clear.session, None);

        for (value, message) in [
            (STEP_A.to_string(), "expected <TO>=<MODE>[:<STEP>]"),
            (format!("{STEP_A}=continue"), "unknown session mode"),
            (
                format!("{STEP_A}=new:{STEP_B}"),
                "not allowed with mode new",
            ),
            (format!("{STEP_A}=resume:step-a"), "session step ID"),
            ("nope=resume".to_string(), "transition target ID"),
        ] {
            let error = parse_transition_session(&value).unwrap_err();
            assert!(error.contains(message), "{value}: {error}");
        }
    }

    #[test]
    fn step_add_and_update_accept_repeated_transition_sessions() {
        let cli = TestCli::try_parse_from([
            "test",
            "update",
            STEP_B,
            "--transition-session",
            &format!("{STEP_A}=resume"),
            "--transition-session",
            &format!("{STEP_B}=none"),
        ])
        .unwrap();
        match cli.command {
            StepCommand::Update(cmd) => assert_eq!(cmd.transition_sessions.len(), 2),
            _ => panic!("Expected Update command"),
        }
        let cli = TestCli::try_parse_from([
            "test",
            "add",
            "Draft",
            "--workflow",
            STEP_B,
            "--harness",
            "claude",
            "--transition-to",
            STEP_A,
            "--transition-session",
            &format!("{STEP_A}=fork:{STEP_B}"),
        ])
        .unwrap();
        match cli.command {
            StepCommand::Add(cmd) => assert_eq!(cmd.transition_sessions.len(), 1),
            _ => panic!("Expected Add command"),
        }
    }

    #[test]
    fn transition_sessions_must_name_distinct_outgoing_transitions() {
        let arg = |to: &str| TransitionSessionArg {
            to: to.to_string(),
            session: None,
        };
        let transitions = vec![STEP_A.to_string()];
        assert!(validate_transition_sessions(&[arg(STEP_A)], &transitions).is_ok());
        let error = validate_transition_sessions(&[arg(STEP_B)], &transitions).unwrap_err();
        assert!(error.to_string().contains("not an outgoing transition"));
        let error =
            validate_transition_sessions(&[arg(STEP_A), arg(STEP_A)], &transitions).unwrap_err();
        assert!(error.to_string().contains("more than once"));
    }

    #[test]
    fn transition_sessions_summarize_every_transition() {
        let step = Step::new("Draft", vertebrae_core::Id::fixture("wf"))
            .with_transitions_to(vec![
                vertebrae_core::Id::fixture("step-a"),
                vertebrae_core::Id::fixture("step-b"),
                vertebrae_core::Id::fixture("step-c"),
            ])
            .with_transition_session(
                vertebrae_core::Id::fixture("step-a"),
                SessionDirective {
                    mode: SessionMode::Resume,
                    step_id: None,
                },
            )
            .with_transition_session(
                vertebrae_core::Id::fixture("step-b"),
                SessionDirective {
                    mode: SessionMode::Fork,
                    step_id: Some(vertebrae_core::Id::fixture("step-x")),
                },
            );
        let [a, b, c, x] = ["step-a", "step-b", "step-c", "step-x"].map(vertebrae_core::fixture_id);
        assert_eq!(
            transition_sessions(&step),
            format!(
                "Transition Sessions:\n  -> {a}: resume destination\n  -> {b}: fork step {x}\n  -> {c}: (none)\n"
            )
        );
        assert_eq!(
            transition_sessions(&Step::new("Plain", vertebrae_core::Id::fixture("wf"))),
            ""
        );
    }
}
