//! Wire payload decoding and exhaustive `StepType`/`StepHarness` validation
//! for `run_step` and `cancel_step` daemon-channel dispatches.

use vertebrae_core::models::{AgentConfig, StepType};
use vertebrae_core::{ProviderId, StepHarness};

use crate::actors::step_executor::{ExecutionKind, StepConfig, StepSession};
use crate::script_worker::validate_context;

#[derive(Debug, Clone, serde::Deserialize, PartialEq)]
pub struct RunStepPayload {
    #[serde(default)]
    pub project_id: String,
    pub id: String,
    pub task_id: String,
    #[serde(default)]
    pub version: Option<serde_json::Value>,
    #[serde(default)]
    pub script: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "deserialize_present_json_value")]
    pub context: Option<serde_json::Value>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub state: Option<serde_json::Value>,
    #[serde(default)]
    pub questions: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    #[serde(default)]
    pub agents: Vec<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub agent_config: serde_json::Value,
    #[serde(default, deserialize_with = "deserialize_opt_step_type")]
    pub step_type: Option<StepType>,
    #[serde(default, deserialize_with = "deserialize_present_json_value")]
    pub harness: Option<serde_json::Value>,
    #[serde(default)]
    pub worktree: Option<String>,
    #[serde(default)]
    pub output_schema: Option<serde_json::Value>,
    #[serde(default)]
    pub verbose_daemon_logging: bool,
    #[serde(default)]
    pub session: Option<StepSession>,
}

#[derive(Debug, Clone, serde::Deserialize, PartialEq)]
pub struct CancelStepPayload {
    #[serde(default)]
    pub project_id: String,
    pub step_execution_id: String,
    pub task_id: String,
}

pub fn parse_run_step_payload(payload: &serde_json::Value) -> Result<RunStepPayload, String> {
    let step_type = payload
        .get("step_type")
        .and_then(serde_json::Value::as_str)
        .map(StepType::from_wire_str);
    if step_type != Some(StepType::Execute)
        && ["version", "script", "input"]
            .iter()
            .any(|field| payload.get(field).is_some())
    {
        return Err("execute fields require explicit step_type='execute'".into());
    }
    if step_type == Some(StepType::Execute) {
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

fn deserialize_opt_step_type<'de, D>(deserializer: D) -> Result<Option<StepType>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(
        <Option<String> as serde::Deserialize>::deserialize(deserializer)?
            .map(|s| StepType::from_wire_str(&s)),
    )
}

fn deserialize_present_json_value<'de, D>(
    deserializer: D,
) -> Result<Option<serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    <serde_json::Value as serde::Deserialize>::deserialize(deserializer).map(Some)
}

pub fn validate_step_harness_compatibility(
    step_type: Option<&StepType>,
    harness: Option<StepHarness>,
) -> Result<(), String> {
    match (step_type, harness) {
        (
            Some(StepType::StructuredInference),
            Some(h @ (StepHarness::Claude | StepHarness::Codex | StepHarness::Acp)),
        ) => Err(format!(
            "step type 'structured_inference' is unsupported by the selected '{h}' harness"
        )),
        (Some(StepType::LlmInference), Some(StepHarness::Typesafe)) => {
            Err("step harness 'typesafe' only supports step type 'structured_inference'".into())
        }
        (
            None
            | Some(
                StepType::LlmInference
                | StepType::StructuredInference
                | StepType::Execute
                | StepType::Route
                | StepType::WaitChildren
                | StepType::HumanInput
                | StepType::Stop
                | StepType::Finish
                | StepType::Unsupported(_),
            ),
            None
            | Some(
                StepHarness::Claude | StepHarness::Codex | StepHarness::Typesafe | StepHarness::Acp,
            ),
        ) => Ok(()),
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
        Some(serde_json::Value::Bool(_)) => {
            Err("invalid step harness selector: expected a string, got boolean".into())
        }
        Some(serde_json::Value::Number(_)) => {
            Err("invalid step harness selector: expected a string, got number".into())
        }
        Some(serde_json::Value::Array(_)) => {
            Err("invalid step harness selector: expected a string, got array".into())
        }
        Some(serde_json::Value::Object(_)) => {
            Err("invalid step harness selector: expected a string, got object".into())
        }
    }
}

pub fn should_dispatch_run_step(payload: &RunStepPayload) -> bool {
    payload.step_type != Some(StepType::Finish)
}

pub fn parse_cancel_step_payload(payload: &serde_json::Value) -> Result<CancelStepPayload, String> {
    serde_json::from_value(payload.clone())
        .map_err(|e| format!("Failed to parse cancel_step payload: {e}"))
}

pub fn build_step_config_from_payload(payload: &RunStepPayload) -> Result<StepConfig, String> {
    if payload.step_type != Some(StepType::Execute)
        && (payload.version.is_some() || payload.script.is_some())
    {
        return Err("execute fields require explicit step_type='execute'".into());
    }
    match payload.step_type.as_ref() {
        Some(StepType::Execute) => build_execute_step_config(payload),
        Some(StepType::LlmInference) => build_inference_step_config(payload, Some(false)),
        Some(StepType::StructuredInference) => build_inference_step_config(payload, Some(true)),
        None => build_inference_step_config(payload, None),
        Some(
            other @ (StepType::Route
            | StepType::WaitChildren
            | StepType::HumanInput
            | StepType::Stop
            | StepType::Finish
            | StepType::Unsupported(_)),
        ) => Err(format!("unsupported daemon step type '{}'", other.as_str())),
    }
}

fn build_execute_step_config(payload: &RunStepPayload) -> Result<StepConfig, String> {
    if payload.harness.is_some() || !payload.agent_config.is_null() {
        return Err("execute requires no harness or agent_config".into());
    }
    let version = payload
        .version
        .as_ref()
        .and_then(serde_json::Value::as_i64)
        .filter(|v| *v == 1)
        .ok_or_else(|| "execute version must be 1".to_string())?;
    let script = payload
        .script
        .as_ref()
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.trim().is_empty())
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
    config.validate_structure().map_err(|e| e.to_string())?;
    Ok(StepConfig {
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
    })
}

fn build_inference_step_config(
    payload: &RunStepPayload,
    explicit_structured: Option<bool>,
) -> Result<StepConfig, String> {
    let harness = parse_payload_harness(payload.harness.as_ref())?;
    validate_step_harness_compatibility(payload.step_type.as_ref(), harness)?;
    let mut agent_config: AgentConfig = if payload.agent_config.is_null() {
        AgentConfig::default()
    } else {
        serde_json::from_value(payload.agent_config.clone())
            .map_err(|e| format!("invalid agent_config in run_step payload: {e}"))?
    };
    let structured_inference = explicit_structured.unwrap_or_else(|| {
        payload.state.is_some()
            || payload.questions.is_some()
            || agent_config.provider == Some(ProviderId::typesafe())
    });
    validate_step_session(payload.session.as_ref(), structured_inference)?;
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

fn validate_step_session(
    session: Option<&StepSession>,
    structured_inference: bool,
) -> Result<(), String> {
    let Some(session) = session else {
        return Ok(());
    };
    if structured_inference {
        return Err("structured_inference steps cannot use a named session".into());
    }
    match session {
        StepSession::New => Ok(()),
        StepSession::Resume { resume_id } if resume_id.trim().is_empty() => {
            Err("session mode 'resume' requires a non-empty resume_id".into())
        }
        StepSession::Fork { resume_id } if resume_id.trim().is_empty() => {
            Err("session mode 'fork' requires a non-empty resume_id".into())
        }
        StepSession::Resume { .. } | StepSession::Fork { .. } => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// Project event classification, metadata & delivery classification
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
pub enum ProjectAction {
    RunStep,
    CancelStep,
    TaskEvent { event: String },
    WorkflowEvent { event: String },
    StepEvent { event: String },
    Unknown { event: String },
}

pub fn classify_project_event(msg: &crate::phoenix::PhoenixMessage) -> ProjectAction {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionMetadata {
    pub provider: ProviderId,
    pub harness: Option<StepHarness>,
    pub model: Option<String>,
}

pub(crate) fn build_failure_output_payload(
    error: &str,
    schema_errors: Option<&[crate::output_validator::SchemaValidationError]>,
) -> String {
    match schema_errors {
        Some(errors) => {
            let payload = serde_json::json!({
                "kind": "schema_validation_failure",
                "error": error,
                "schema_errors": errors,
            });
            serde_json::to_string(&payload).unwrap_or_else(|_| error.to_string())
        }
        None => error.to_string(),
    }
}

pub fn resolved_execution_metadata(
    agent_config: &AgentConfig,
    harness: Option<StepHarness>,
    capabilities: &crate::capabilities::DaemonCapabilities,
) -> ExecutionMetadata {
    let (provider, harness) =
        crate::provider::reported_provider_and_harness(harness, agent_config, capabilities);
    let model = agent_config
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_string);
    ExecutionMetadata {
        provider,
        harness,
        model,
    }
}

pub(crate) fn attach_resolved_metadata(
    mut params: vertebrae_core::execution_service::UpdateExecutionStatusParams,
    metadata: &ExecutionMetadata,
) -> vertebrae_core::execution_service::UpdateExecutionStatusParams {
    params = params.with_model_provider(metadata.provider.as_str());
    if let Some(harness) = metadata.harness {
        params = params.with_harness(harness.as_str());
    }
    if let Some(model) = &metadata.model {
        params = params.with_model(model.clone());
    }
    params
}

pub(crate) fn terminal_update_params(
    result: &crate::actors::step_executor::StepResult,
    metadata: Option<&ExecutionMetadata>,
) -> vertebrae_core::execution_service::UpdateExecutionStatusParams {
    use crate::actors::step_executor::StepResult;
    use vertebrae_core::execution_service::UpdateExecutionStatusParams;
    use vertebrae_core::models::ExecutionStatus;

    match result {
        StepResult::Completed { output, .. } => {
            let mut params = UpdateExecutionStatusParams::new(ExecutionStatus::Completed);
            if let Some(text) = output {
                params = params.with_output(text);
            }
            metadata.map_or(params.clone(), |m| attach_resolved_metadata(params, m))
        }
        StepResult::Failed {
            error,
            schema_errors,
            ..
        } => {
            let output = build_failure_output_payload(error, schema_errors.as_deref());
            let params =
                UpdateExecutionStatusParams::new(ExecutionStatus::Failed).with_output(output);
            metadata.map_or(params.clone(), |m| attach_resolved_metadata(params, m))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeliveryFailure {
    Transient,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteExecutionMatch {
    Terminal(vertebrae_core::models::ExecutionStatus),
    Cancelling,
    Active,
    Unverified,
}

pub(crate) fn classify_delivery_error(
    error: &vertebrae_core::error::ServiceError,
) -> DeliveryFailure {
    use vertebrae_core::error::ServiceError;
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
        | ServiceError::HumanInputRejected(_)
        | ServiceError::InvalidTaskKey { .. }
        | ServiceError::InvalidKeyPrefix { .. }
        | ServiceError::KeyPrefixImmutable { .. } => DeliveryFailure::Rejected,
    }
}

pub(crate) fn evaluate_remote_execution(
    expected_id: &str,
    remote: Option<&vertebrae_core::StepExecution>,
) -> RemoteExecutionMatch {
    use vertebrae_core::models::ExecutionStatus;
    let Some(execution) = remote else {
        return RemoteExecutionMatch::Unverified;
    };
    if !execution.id.is_some_and(|id| id.to_string() == expected_id) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output_validator::SchemaValidationError;
    use crate::phoenix::PhoenixMessage;

    fn execute_payload() -> serde_json::Value {
        serde_json::json!({
            "id": vertebrae_core::fixture_id("execute-attempt"),
            "task_id": vertebrae_core::fixture_id("execute-task"),
            "project_id": vertebrae_core::fixture_id("execute-project"),
            "step_type": "execute",
            "version": 1,
            "script": "#{ name: execution.previous_output.name }",
            "context": {"task":{},"execution":{"previous_output":{"name":"example"}},"inputs":{},"steps":{},"workflow":{},"artifacts":{}},
            "output_schema": {"type":"object","required":["name"]}
        })
    }

    #[test]
    fn classify_project_event_covers_all_event_families() {
        for (event, expected) in [
            ("run_step", ProjectAction::RunStep),
            ("cancel_step", ProjectAction::CancelStep),
            (
                "task_created",
                ProjectAction::TaskEvent {
                    event: "task_created".into(),
                },
            ),
            (
                "workflow_assigned",
                ProjectAction::WorkflowEvent {
                    event: "workflow_assigned".into(),
                },
            ),
            (
                "step_completed",
                ProjectAction::StepEvent {
                    event: "step_completed".into(),
                },
            ),
            (
                "other",
                ProjectAction::Unknown {
                    event: "other".into(),
                },
            ),
            (
                "",
                ProjectAction::Unknown {
                    event: String::new(),
                },
            ),
        ] {
            let m = PhoenixMessage {
                join_ref: None,
                msg_ref: None,
                topic: "daemon:1".into(),
                event: event.into(),
                payload: serde_json::json!({}),
            };
            assert_eq!(classify_project_event(&m), expected);
        }
    }

    #[test]
    fn step_type_and_harness_compatibility_is_exhaustive() {
        assert!(
            validate_step_harness_compatibility(
                Some(&StepType::LlmInference),
                Some(StepHarness::Typesafe)
            )
            .is_err()
        );
        for h in [StepHarness::Claude, StepHarness::Codex, StepHarness::Acp] {
            assert!(
                validate_step_harness_compatibility(Some(&StepType::StructuredInference), Some(h))
                    .is_err()
            );
            assert!(
                validate_step_harness_compatibility(Some(&StepType::LlmInference), Some(h)).is_ok()
            );
        }
        assert!(
            validate_step_harness_compatibility(
                Some(&StepType::StructuredInference),
                Some(StepHarness::Typesafe)
            )
            .is_ok()
        );
        assert!(validate_step_harness_compatibility(None, None).is_ok());
    }

    #[test]
    fn execute_payload_parsing_validates_required_and_forbidden_fields() {
        let payload = parse_run_step_payload(&execute_payload()).unwrap();
        assert_eq!(payload.step_type, Some(StepType::Execute));
        assert!(
            build_step_config_from_payload(&payload)
                .unwrap()
                .execution_kind
                .is_execute()
        );
        for forbidden in [
            "harness",
            "agent_config",
            "provider",
            "model",
            "input",
            "session",
        ] {
            let mut bad = execute_payload();
            bad[forbidden] = serde_json::json!("x");
            assert!(
                parse_run_step_payload(&bad)
                    .unwrap_err()
                    .contains(forbidden)
            );
        }
        let finish = parse_run_step_payload(&serde_json::json!({
            "id": "e1", "task_id": "t1", "step_type": "finish"
        }))
        .unwrap();
        assert!(!should_dispatch_run_step(&finish));
        assert!(
            build_step_config_from_payload(&finish)
                .unwrap_err()
                .contains("unsupported daemon step type")
        );
    }

    #[test]
    fn inference_payload_validates_sessions_and_output_schema() {
        let valid_resume = parse_run_step_payload(&serde_json::json!({
            "id": "e2", "task_id": "t1", "step_type": "llm_inference",
            "harness": "claude", "prompt": "hi",
            "session": {"mode": "resume", "resume_id": "conv-1"}
        }))
        .unwrap();
        assert_eq!(
            build_step_config_from_payload(&valid_resume)
                .unwrap()
                .session,
            Some(StepSession::Resume {
                resume_id: "conv-1".into()
            })
        );
        let blank_resume = parse_run_step_payload(&serde_json::json!({
            "id": "e3", "task_id": "t1", "step_type": "llm_inference",
            "session": {"mode": "resume", "resume_id": "   "}
        }))
        .unwrap();
        assert!(
            build_step_config_from_payload(&blank_resume)
                .unwrap_err()
                .contains("resume_id")
        );
        let structured_session = parse_run_step_payload(&serde_json::json!({
            "id": "e4", "task_id": "t1", "step_type": "structured_inference",
            "harness": "typesafe", "session": {"mode": "new"}
        }))
        .unwrap();
        assert!(
            build_step_config_from_payload(&structured_session)
                .unwrap_err()
                .contains("named session")
        );
        let with_schema = parse_run_step_payload(&serde_json::json!({
            "id": "e5", "task_id": "t1", "step_type": "llm_inference",
            "output_schema": {"type": "object"},
            "agent_config": {"model": "claude-opus-4", "json_schema": {"type": "string"}}
        }))
        .unwrap();
        let built = build_step_config_from_payload(&with_schema).unwrap();
        assert_eq!(
            built.agent_config.json_schema,
            Some(serde_json::json!({"type": "object"}))
        );
        assert_eq!(built.agent_config.model.as_deref(), Some("claude-opus-4"));
    }

    #[test]
    fn resolved_metadata_and_terminal_params_preserve_provider_harness_and_schema_errors() {
        use crate::actors::step_executor::{StepMetrics, StepResult};
        use crate::capabilities::DaemonCapabilities;
        use vertebrae_core::ProviderProfile;
        use vertebrae_core::models::ExecutionStatus;

        let caps = DaemonCapabilities {
            platform: crate::HostPlatform::current(),
            harnesses: std::collections::HashMap::new(),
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
            resource_limits: Some(Default::default()),
            capability_checks: Some(Default::default()),
            logins: Default::default(),
            provider_profiles: std::collections::BTreeMap::from([(
                ProviderId::new("openrouter").unwrap(),
                ProviderProfile {
                    models: vec!["moonshotai/kimi-k2".into()],
                    ..ProviderProfile::new(StepHarness::Claude)
                },
            )]),
        };
        let default_meta = resolved_execution_metadata(&AgentConfig::default(), None, &caps);
        assert_eq!(default_meta.provider, ProviderId::anthropic());
        assert_eq!(default_meta.model, None);

        let blank_model = resolved_execution_metadata(
            &AgentConfig {
                provider: Some(ProviderId::openai()),
                model: Some("   ".into()),
                ..Default::default()
            },
            Some(StepHarness::Claude),
            &caps,
        );
        assert_eq!(blank_model.provider, ProviderId::openai());
        assert_eq!(blank_model.harness, Some(StepHarness::Claude));
        assert_eq!(blank_model.model, None);

        let custom_meta = resolved_execution_metadata(
            &AgentConfig {
                provider: Some(ProviderId::new("openrouter").unwrap()),
                model: Some("moonshotai/kimi-k2".into()),
                ..Default::default()
            },
            None,
            &caps,
        );
        assert_eq!(custom_meta.harness, Some(StepHarness::Claude));
        assert_eq!(custom_meta.model.as_deref(), Some("moonshotai/kimi-k2"));

        let completed = terminal_update_params(
            &StepResult::Completed {
                exit_code: 0,
                metrics: Some(StepMetrics {
                    input_tokens: 10,
                    output_tokens: 5,
                    cost_usd: 0.01,
                    duration_ms: 42,
                }),
                output: Some("ok".into()),
            },
            Some(&custom_meta),
        );
        assert_eq!(completed.status, ExecutionStatus::Completed);
        assert_eq!(completed.output.as_deref(), Some("ok"));
        assert_eq!(completed.model_provider.as_deref(), Some("openrouter"));
        assert_eq!(completed.harness.as_deref(), Some("claude"));
        assert_eq!(completed.model.as_deref(), Some("moonshotai/kimi-k2"));
        assert!(completed.input_tokens.is_none());

        let err = SchemaValidationError {
            instance_path: "/x".into(),
            schema_path: "/required".into(),
            message: "missing".into(),
        };
        let failed = terminal_update_params(
            &StepResult::failed_schema("bad", vec![err]),
            Some(&default_meta),
        );
        assert_eq!(failed.status, ExecutionStatus::Failed);
        let parsed: serde_json::Value =
            serde_json::from_str(failed.output.as_deref().unwrap()).unwrap();
        assert_eq!(parsed["kind"], "schema_validation_failure");
        assert_eq!(parsed["error"], "bad");
        assert_eq!(build_failure_output_payload("boom", None), "boom");
    }
}
