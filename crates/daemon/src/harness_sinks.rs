//! Harness event/control sinks and runtime factory configuration builders
//! used by `StepExecutor`.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use vertebrae_core::StepHarness;
use vertebrae_core::models::{AgentConfig, PermissionMode};
use vertebrae_core::session::{
    ControlDecision, ControlRequest, ControlRequestEnvelope, ControlResolution, ControlSink,
    EventSink, GrantScope, HarnessError, HarnessEventPayloadV1, HarnessEventV1, OutcomeMetrics,
    QuestionPresentation, RequestConfig, ResolutionSource, SessionUsage, StreamId, TurnUsage,
};
use vertebrae_harness::{ClaudeMcpPolicy, HarnessFactoryConfig};

use crate::actors::project_supervisor::VERBOSE_LOG_TARGET;
use crate::actors::step_executor::{
    CHECKPOINT_CLAUDE_STDERR, CHECKPOINT_HARNESS_SESSION_INIT, DEFAULT_MODEL, StepConfig,
    StepExecutorConfig, StepMetrics,
};
use crate::session_log_event_sink::SessionLogEventSink;
use crate::settings_synthesis::SyntheticSettings;
use crate::startup_gate::StartupSlot;

const CANCELLED_TERMINAL_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(250);

#[derive(Default)]
pub(crate) struct HarnessUsageMetrics {
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) cost_microusd: u64,
    pub(crate) turn_deltas: u64,
    pub(crate) session_snapshot: Option<SessionUsage>,
}

pub(crate) fn build_step_metrics(
    usage: &HarnessUsageMetrics,
    outcome_metrics: &OutcomeMetrics,
) -> Option<StepMetrics> {
    let (input, output, cost) = if usage.turn_deltas > 0 {
        (usage.input_tokens, usage.output_tokens, usage.cost_microusd)
    } else {
        let s = usage.session_snapshot.as_ref()?;
        (
            s.tokens.input_tokens,
            s.tokens.output_tokens,
            s.cost_microusd,
        )
    };
    Some(StepMetrics {
        input_tokens: i64::try_from(input).unwrap_or(i64::MAX),
        output_tokens: i64::try_from(output).unwrap_or(i64::MAX),
        cost_usd: outcome_metrics
            .total_cost_usd
            .unwrap_or(cost as f64 / 1_000_000.0),
        duration_ms: outcome_metrics
            .duration_ms
            .map(|v| i64::try_from(v).unwrap_or(i64::MAX))
            .unwrap_or_default(),
    })
}

pub(crate) struct DaemonHarnessEventSink {
    pub(crate) persistence: Arc<SessionLogEventSink>,
    pub(crate) root_stream_id: StreamId,
    pub(crate) usage: Arc<std::sync::Mutex<HarnessUsageMetrics>>,
    pub(crate) cancel_rx: tokio::sync::watch::Receiver<bool>,
    pub(crate) execution_id: String,
    pub(crate) task_id: String,
    pub(crate) verbose: bool,
    pub(crate) startup: Option<StartupSlot>,
}

impl DaemonHarnessEventSink {
    fn log_verbose(&self, event: &HarnessEventV1) {
        if !self.verbose {
            return;
        }
        if let HarnessEventPayloadV1::SessionStarted(s) = &event.payload {
            tracing::info!(
                target: VERBOSE_LOG_TARGET,
                execution_id = %self.execution_id,
                task_id = %self.task_id,
                checkpoint = CHECKPOINT_HARNESS_SESSION_INIT,
                session_id = ?s.provider_resume_id,
                tools = ?s.tools,
                structured_output_advertised = s.tools.iter().any(|t| t == "StructuredOutput"),
                "verbose: harness session started"
            );
        } else if let HarnessEventPayloadV1::Warning(d) | HarnessEventPayloadV1::Error(d) =
            &event.payload
            && d.code.as_deref() == Some("claude_stderr")
        {
            tracing::info!(
                target: VERBOSE_LOG_TARGET,
                execution_id = %self.execution_id,
                task_id = %self.task_id,
                checkpoint = CHECKPOINT_CLAUDE_STDERR,
                line = %d.message,
                "verbose: Claude harness stderr"
            );
        }
    }

    fn record_usage(&self, turn_delta: Option<TurnUsage>, session_snapshot: Option<SessionUsage>) {
        let mut usage = self
            .usage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(d) = turn_delta {
            usage.input_tokens = usage.input_tokens.saturating_add(d.tokens.input_tokens);
            usage.output_tokens = usage.output_tokens.saturating_add(d.tokens.output_tokens);
            usage.cost_microusd = usage.cost_microusd.saturating_add(d.cost_microusd);
            usage.turn_deltas = usage.turn_deltas.saturating_add(1);
        }
        if let Some(s) = session_snapshot {
            usage.session_snapshot = Some(s);
        }
    }
}

async fn run_cancellable<F>(
    cancel_rx: &mut tokio::sync::watch::Receiver<bool>,
    allow_terminal_grace: bool,
    op: F,
    msg: &'static str,
) -> Result<(), HarnessError>
where
    F: std::future::Future<Output = Result<(), HarnessError>>,
{
    if *cancel_rx.borrow() {
        if !allow_terminal_grace {
            return Err(HarnessError::EventSink(msg.into()));
        }
        return tokio::time::timeout(CANCELLED_TERMINAL_TIMEOUT, op)
            .await
            .map_err(|_| HarnessError::EventSink(msg.into()))?;
    }
    tokio::select! {
        res = op => res,
        _ = cancel_rx.changed() => Err(HarnessError::EventSink(msg.into())),
    }
}

#[async_trait]
impl EventSink for DaemonHarnessEventSink {
    async fn emit(&self, event: HarnessEventV1) -> Result<(), HarnessError> {
        self.log_verbose(&event);
        if let Some(startup) = &self.startup
            && (matches!(event.payload, HarnessEventPayloadV1::SessionStarted(_))
                || event.payload.is_lifecycle_terminal())
        {
            startup.release();
        }
        let normalized_usage = if let HarnessEventPayloadV1::Usage(u) = &event.payload
            && event.stream_id == self.root_stream_id
        {
            Some((u.turn_delta.clone(), u.session_snapshot.clone()))
        } else {
            None
        };
        let is_terminal = event.payload.is_lifecycle_terminal();
        let mut cancel_rx = self.cancel_rx.clone();
        let cancelled = *cancel_rx.borrow();
        let op = async {
            self.persistence.enqueue(event).await?;
            if cancelled && is_terminal {
                self.persistence.flush().await?;
            }
            Ok(())
        };
        run_cancellable(
            &mut cancel_rx,
            is_terminal,
            op,
            "daemon cancelled while persisting a harness event",
        )
        .await?;
        if let Some((delta, snapshot)) = normalized_usage {
            self.record_usage(delta, snapshot);
        }
        Ok(())
    }

    async fn flush(&self) -> Result<(), HarnessError> {
        let mut cancel_rx = self.cancel_rx.clone();
        run_cancellable(
            &mut cancel_rx,
            true,
            self.persistence.flush(),
            "daemon cancelled while draining harness events",
        )
        .await
    }
}

#[derive(Debug)]
pub(crate) struct DaemonControlSink(pub(crate) PermissionMode);

#[async_trait]
impl ControlSink for DaemonControlSink {
    async fn request(
        &self,
        req: ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError> {
        let approval = req
            .presentation
            .as_ref()
            .and_then(|p| p.question_presentation)
            == Some(QuestionPresentation::Approval);
        if matches!(req.request, ControlRequest::UserQuestion { .. }) && !approval {
            return Err(HarnessError::Control(
                "daemon workflow runs cannot answer interactive agent questions".into(),
            ));
        }
        let decision = req
            .automatic_resolution
            .unwrap_or_else(|| match (&self.0, &req.request) {
                (PermissionMode::BypassPermissions, ControlRequest::PermissionGrant(g)) => {
                    ControlDecision::PermissionsGranted {
                        permissions: g.permissions.clone(),
                        scope: GrantScope::Turn,
                    }
                }
                (PermissionMode::BypassPermissions, _) => ControlDecision::AllowOnce,
                _ => ControlDecision::Deny,
            });
        let msg = if matches!(decision, ControlDecision::Deny) {
            "denied by daemon permission mode"
        } else {
            "resolved by daemon automatic control policy"
        };
        Ok(ControlResolution {
            request_id: req.request_id,
            source: ResolutionSource::Consumer,
            decision: Some(decision),
            message: Some(msg.into()),
        })
    }
}

pub(crate) fn prepare_agent_config(
    step: &StepConfig,
    is_builtin: bool,
    harness: StepHarness,
) -> AgentConfig {
    let mut cfg = step.agent_config.clone();
    if is_builtin && harness == StepHarness::Claude && cfg.model.is_none() {
        cfg.model = Some(DEFAULT_MODEL.into());
    }
    if harness.supports_workflow_tool_overrides() {
        for skill in &step.skills {
            if !cfg.allowed_tools.contains(skill) {
                cfg.allowed_tools.push(skill.clone());
            }
        }
        for tool in crate::settings_synthesis::SELF_TRANSITION_DENY_TOOLS {
            if !cfg.disallowed_tools.iter().any(|c| c == tool) {
                cfg.disallowed_tools.push((*tool).into());
            }
        }
    }
    cfg
}

pub(crate) fn build_factory_config(
    config: &StepExecutorConfig,
    settings_guard: Option<&SyntheticSettings>,
) -> HarnessFactoryConfig {
    let caps = &config.capabilities;
    let snap = |h, path, prov| {
        vertebrae_harness::ExecutableState::snapshot(
            path,
            caps.harnesses
                .get(&h)
                .and_then(|c| c.discovery_diagnostic.clone()),
            prov,
        )
    };
    let mut fc = HarnessFactoryConfig {
        claude: vertebrae_harness::ClaudeSettings {
            executable: snap(
                StepHarness::Claude,
                caps.provider_binaries.anthropic.clone(),
                "Anthropic",
            ),
            mcp_policy: ClaudeMcpPolicy::DeclaredOnly,
            managed_plugin_root: caps.claude_plugin_dir.plugin_root.clone(),
            settings_path: settings_guard.map(SyntheticSettings::settings_path),
            agent_paths: config
                .step_config
                .agents
                .iter()
                .map(PathBuf::from)
                .collect(),
            root_locator_resolver: Some(Arc::new(vertebrae_harness::daemon_opaque_claude_locator)),
            ..Default::default()
        },
        codex: vertebrae_harness::CodexSettings {
            executable: snap(
                StepHarness::Codex,
                caps.provider_binaries.openai.clone(),
                "OpenAI",
            ),
            endpoints: Arc::clone(&config.harness_startups.codex_endpoints),
        },
        search_path: Some(caps.shell_path.clone().into()),
        installed_skills_roots: caps.installed_skills_roots.clone(),
        default_permission_mode: Some(PermissionMode::BypassPermissions),
        ..HarnessFactoryConfig::default()
    };
    caps.configure_provider_harnesses(&mut fc);
    fc
}

pub(crate) fn build_request_config(
    config: &StepExecutorConfig,
    agent_config: &AgentConfig,
    harness: StepHarness,
) -> RequestConfig {
    RequestConfig {
        read_only: false,
        files_only: false,
        working_directory: harness
            .uses_local_process()
            .then(|| config.working_dir().to_path_buf()),
        model: agent_config.model.clone(),
        reasoning_effort: agent_config.reasoning_effort.clone(),
        speed_tier: agent_config.speed_tier,
        personality: agent_config.personality.clone(),
        verbosity: agent_config.verbosity,
        output_schema: agent_config.json_schema.clone(),
        developer_instructions: None,
        environment: if harness.uses_local_process() {
            std::iter::once(("PATH".into(), config.capabilities.shell_path.clone())).collect()
        } else {
            Default::default()
        },
    }
}

pub(crate) fn structured_inference_request(
    config: &StepConfig,
    execution_id: &str,
    stream_id: StreamId,
    model: Option<String>,
) -> Result<vertebrae_core::session::StructuredInferenceRequest, String> {
    let state = config
        .state
        .clone()
        .ok_or("Structured inference requires resolved state")?;
    if !(state.is_string() || state.is_object() || state.is_array()) {
        return Err("Structured inference state must be a string, object, or array".into());
    }
    let questions = config
        .questions
        .clone()
        .filter(|q| !q.is_empty())
        .ok_or("Structured inference requires non-empty questions")?;
    Ok(vertebrae_core::session::StructuredInferenceRequest {
        run_id: vertebrae_core::session::RunId::new(execution_id),
        stream_id,
        state,
        model,
        questions,
    })
}

pub(crate) fn step_result_for_schema_error(
    err: crate::output_validator::SchemaError,
) -> crate::actors::step_executor::StepResult {
    use crate::actors::step_executor::StepResult;
    use crate::output_validator::SchemaError;
    let summary = err.summary();
    match err {
        SchemaError::SchemaViolation(errors) => StepResult::failed_schema(summary, errors),
        SchemaError::MissingOutput
        | SchemaError::InvalidJson(_)
        | SchemaError::SchemaCompile(_) => StepResult::failed(None, summary),
    }
}

pub(crate) fn persistent_turn_result(
    turn: Result<vertebrae_core::session::TurnOutcome, HarnessError>,
    close: Result<vertebrae_core::session::SessionCloseOutcome, HarnessError>,
) -> Result<vertebrae_core::session::RunOutcome, String> {
    let turn = turn.map_err(|e| e.to_string())?;
    let close = close.map_err(|e| e.to_string())?;
    if close.status != vertebrae_core::session::SessionCloseStatus::Closed {
        return Err(close
            .error
            .unwrap_or_else(|| format!("Provider session closed with status {:?}", close.status)));
    }
    Ok(vertebrae_core::session::RunOutcome {
        status: turn.status,
        result_text: turn.result_text,
        structured_output: turn.structured_output,
        usage: turn.usage,
        metrics: turn.metrics,
        error: turn.error,
    })
}

pub(crate) fn settle_harness_outcome(
    result: Result<vertebrae_core::session::RunOutcome, String>,
    is_structured: bool,
    compiled_schema: Option<
        &Result<crate::output_validator::CompiledSchema, crate::output_validator::SchemaError>,
    >,
    usage: &HarnessUsageMetrics,
) -> crate::actors::step_executor::StepResult {
    use crate::actors::step_executor::StepResult;
    use vertebrae_core::session::CompletionStatus;
    let outcome = match result {
        Ok(o) => o,
        Err(error) => return StepResult::failed(None, error),
    };
    match outcome.status {
        CompletionStatus::Completed => {
            if !is_structured {
                let validation = match compiled_schema {
                    None => Ok(()),
                    Some(Err(e)) => Err(e.clone()),
                    Some(Ok(s)) => s.validate_output(
                        outcome.structured_output.as_ref(),
                        outcome.result_text.as_deref(),
                    ),
                };
                if let Err(err) = validation {
                    return step_result_for_schema_error(err);
                }
            }
            let output = outcome
                .structured_output
                .as_ref()
                .and_then(|v| serde_json::to_string_pretty(v).ok())
                .or(outcome.result_text);
            StepResult::Completed {
                exit_code: 0,
                metrics: build_step_metrics(usage, &outcome.metrics),
                output,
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
    }
}

pub(crate) async fn report_native_session_id(
    svc: &vertebrae_sacrum_client::GraphqlClient,
    execution_id: &str,
    native_session_id: &str,
) -> Result<(), String> {
    let params = vertebrae_core::execution_service::UpdateExecutionStatusParams::new(
        vertebrae_core::models::ExecutionStatus::InProgress,
    )
    .with_native_session_id(native_session_id);
    svc.update_execution_status(
        execution_id
            .parse()
            .map_err(|e| format!("Failed to report provider session id: {e}"))?,
        params,
    )
    .await
    .map_err(|e| format!("Failed to report provider session id: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vertebrae_core::session::{ControlPresentation, ControlRequestId, UserQuestion};

    #[tokio::test]
    async fn workflow_permission_questions_follow_the_step_permission_mode() {
        for mode in [
            None,
            Some(PermissionMode::BypassPermissions),
            Some(PermissionMode::Default),
            Some(PermissionMode::Plan),
        ] {
            for presentation in [
                None,
                Some(QuestionPresentation::Approval),
                Some(QuestionPresentation::FixedChoice),
            ] {
                let sink =
                    DaemonControlSink(mode.clone().unwrap_or(PermissionMode::BypassPermissions));
                let req = ControlRequestEnvelope {
                    request_id: ControlRequestId::new("p"),
                    session_id: None,
                    turn_id: None,
                    thread_id: None,
                    is_root: Some(true),
                    request: ControlRequest::UserQuestion {
                        questions: vec![UserQuestion {
                            id: "p".into(),
                            prompt: "MCP Tool".into(),
                            header: None,
                            options: Vec::new(),
                            multiple: false,
                            free_form: false,
                        }],
                    },
                    presentation: presentation.map(|p| ControlPresentation {
                        question_presentation: Some(p),
                        ..Default::default()
                    }),
                    timeout_ms: None,
                    automatic_resolution: None,
                };
                let decision = sink.request(req).await.ok().and_then(|r| r.decision);
                let bypass = matches!(mode, None | Some(PermissionMode::BypassPermissions));
                let expected = match presentation {
                    Some(QuestionPresentation::Approval) if bypass => {
                        Some(ControlDecision::AllowOnce)
                    }
                    Some(QuestionPresentation::Approval) => Some(ControlDecision::Deny),
                    _ => None,
                };
                assert_eq!(decision, expected);
            }
        }
    }

    #[test]
    fn structured_inference_and_persistent_turn_helpers_validate_inputs() {
        use crate::actors::step_executor::ExecutionKind;
        use vertebrae_core::session::{
            CompletionStatus, SessionCloseOutcome, SessionCloseStatus, TurnOutcome,
        };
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
            structured_inference_request(&base, "e", StreamId::new("s"), None)
                .unwrap_err()
                .contains("resolved state")
        );
        let with_state = StepConfig {
            state: Some(serde_json::json!({})),
            questions: Some(Default::default()),
            ..base
        };
        assert!(
            structured_inference_request(&with_state, "e", StreamId::new("s"), None)
                .unwrap_err()
                .contains("non-empty questions")
        );

        let ok = persistent_turn_result(
            Ok(TurnOutcome {
                status: CompletionStatus::Failed,
                result_text: Some("out".into()),
                structured_output: None,
                usage: None,
                metrics: Default::default(),
                error: Some("err".into()),
            }),
            Ok(SessionCloseOutcome {
                status: SessionCloseStatus::Closed,
                error: None,
            }),
        )
        .unwrap();
        assert_eq!(
            (ok.status, ok.error.as_deref()),
            (CompletionStatus::Failed, Some("err"))
        );
        let err = persistent_turn_result(
            Ok(TurnOutcome {
                status: CompletionStatus::Completed,
                result_text: None,
                structured_output: None,
                usage: None,
                metrics: Default::default(),
                error: None,
            }),
            Ok(SessionCloseOutcome {
                status: SessionCloseStatus::ProcessLost,
                error: Some("lost".into()),
            }),
        )
        .unwrap_err();
        assert_eq!(err, "lost");
    }
}
