//! Step executions, their status and session logs.

use super::agent::TokenUsage;
use super::step::StepType;
use super::step_config::{ExecuteConfig, HumanInputDraft, StepConfig};
use super::wire;
use crate::id::{SessionLogId, StepExecutionId, StepId, TaskId, TaskRunId, WorkflowId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Execution status for a workflow step
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum ExecutionStatus {
    InProgress,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
}

impl ExecutionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            ExecutionStatus::InProgress => "in_progress",
            ExecutionStatus::Completed => "completed",
            ExecutionStatus::Failed => "failed",
            ExecutionStatus::Cancelling => "cancelling",
            ExecutionStatus::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "in_progress" => Some(ExecutionStatus::InProgress),
            "completed" => Some(ExecutionStatus::Completed),
            "failed" => Some(ExecutionStatus::Failed),
            "cancelling" => Some(ExecutionStatus::Cancelling),
            "cancelled" => Some(ExecutionStatus::Cancelled),
            _ => None,
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            ExecutionStatus::Completed | ExecutionStatus::Failed | ExecutionStatus::Cancelled
        )
    }
}

impl std::fmt::Display for ExecutionStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// A record of a workflow step execution (domain model)
///
/// `config` is decoded by `step_type`, so deserialization goes through the
/// manual [`Deserialize`] impl below.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct StepExecution {
    /// Unique identifier
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<StepExecutionId>,

    /// Task ID
    pub task_id: TaskId,

    /// Task run ID, when the execution belongs to a durable TaskRun.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_run_id: Option<TaskRunId>,

    /// Workflow ID
    pub workflow_id: WorkflowId,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<StepId>,

    /// Step name
    pub step_name: String,

    /// Semantic workflow step type, when provided by Sacrum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_type: Option<String>,

    /// When execution started
    pub started_at: DateTime<Utc>,

    /// When execution completed
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,

    /// Execution status
    pub status: ExecutionStatus,

    /// JSON context data
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,

    /// The step config this execution ran with, templates rendered: the
    /// rendered prompt for `llm_inference`, the resolved state for
    /// `structured_inference`, the rendered question for `human_input`, and
    /// the rendered script/typed context snapshot for `execute`. `None` for
    /// stop and finish.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<StepConfig>,

    /// Final text result
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,

    /// Transition decision result
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transition_result: Option<String>,

    /// Model used
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_used: Option<String>,

    /// Claude session ID
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,

    /// Token usage statistics
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_usage: Option<TokenUsage>,

    /// Cost in USD
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,

    /// Duration in milliseconds
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(type = Option<f64>))]
    pub duration_ms: Option<u64>,

    /// Model provider (e.g., "anthropic", "openai")
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_provider: Option<String>,

    /// Handoff payload from a route step — JSON-encoded string mirroring the
    /// sacrum `handoff` map field. Optional because most executions do not
    /// emit a handoff.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handoff: Option<String>,

    /// The response being built on a draftable `human_input` execution;
    /// `None` for every other execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<HumanInputDraft>,
}

/// Field decoder for [`StepExecution`]. Reads both the serialized core shape
/// and Sacrum's execution payload, where the start and end times are
/// `inserted_at`/`updated_at`, the model is `model`, the cost is `cost`
/// (possibly a decimal string), `context`/`handoff` are JSON values and token
/// usage arrives as per-step, session and context-window counters.
#[derive(Deserialize)]
struct StepExecutionFields {
    #[serde(default)]
    id: Option<StepExecutionId>,
    task_id: TaskId,
    #[serde(default)]
    task_run_id: Option<TaskRunId>,
    workflow_id: WorkflowId,
    step_id: Option<StepId>,
    step_name: String,
    #[serde(default)]
    step_type: Option<String>,
    #[serde(alias = "inserted_at")]
    started_at: DateTime<Utc>,
    #[serde(default)]
    completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    updated_at: Option<DateTime<Utc>>,
    #[serde(deserialize_with = "wire::execution_status")]
    status: ExecutionStatus,
    #[serde(default, deserialize_with = "wire::json_as_string")]
    context: Option<String>,
    #[serde(default)]
    config: Option<serde_json::Value>,
    #[serde(default)]
    output: Option<String>,
    #[serde(default)]
    transition_result: Option<String>,
    #[serde(default, alias = "model")]
    model_used: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    token_usage: Option<TokenUsage>,
    #[serde(flatten)]
    usage: ExecutionUsage,
    #[serde(default)]
    duration_ms: Option<u64>,
    #[serde(default)]
    model_provider: Option<String>,
    #[serde(default, deserialize_with = "wire::json_as_string")]
    handoff: Option<String>,
    #[serde(default)]
    draft: Option<HumanInputDraft>,
}

/// Scalar usage returned separately for bounded log-history executions.
#[derive(Deserialize)]
pub struct ExecutionUsage {
    #[serde(flatten)]
    token_counters: TokenCounters,
    #[serde(default, alias = "cost", deserialize_with = "wire::number_or_string")]
    cost_usd: Option<f64>,
}

impl ExecutionUsage {
    pub fn apply_to(&self, execution: &mut StepExecution) {
        execution.token_usage = self.token_counters.usage();
        execution.cost_usd = self.cost_usd;
    }
}

/// Sacrum's token counters for one execution.
#[derive(Deserialize)]
struct TokenCounters {
    #[serde(default)]
    input_tokens: Option<i64>,
    #[serde(default)]
    output_tokens: Option<i64>,
    #[serde(default)]
    session_input_tokens: Option<i64>,
    #[serde(default)]
    session_cache_read_input_tokens: Option<i64>,
    #[serde(default)]
    session_output_tokens: Option<i64>,
    #[serde(default)]
    session_total_tokens: Option<i64>,
    #[serde(default)]
    context_window_input_tokens: Option<i64>,
    #[serde(default)]
    context_window_cache_read_input_tokens: Option<i64>,
    #[serde(default)]
    context_window_total_tokens: Option<i64>,
}

impl TokenCounters {
    fn input(&self) -> Option<i64> {
        self.input_tokens
            .or(self.session_input_tokens)
            .or(self.context_window_input_tokens)
            .or(
                match (
                    self.session_total_tokens,
                    self.session_output_tokens,
                    self.context_window_total_tokens,
                    self.context_window_cache_read_input_tokens,
                ) {
                    (Some(total), Some(output), _, _) => Some(total.saturating_sub(output)),
                    (None, None, Some(total), Some(cached)) => Some(total.saturating_sub(cached)),
                    (None, None, Some(total), None) => Some(total),
                    _ => None,
                },
            )
    }

    fn output(&self) -> Option<i64> {
        self.output_tokens.or(self.session_output_tokens).or(
            match (
                self.context_window_total_tokens,
                self.context_window_input_tokens,
                self.context_window_cache_read_input_tokens,
            ) {
                (Some(total), Some(input), Some(cached)) => {
                    Some(total.saturating_sub(input).saturating_sub(cached))
                }
                (Some(total), Some(input), None) => Some(total.saturating_sub(input)),
                _ => None,
            },
        )
    }

    /// Cache-read input tokens. There is no per-step cache column, so this is
    /// the session-cumulative figure (preferred) or the context-window
    /// snapshot; aggregate per TaskRun by taking the latest execution's value
    /// rather than summing across attempts.
    fn cache_read(&self) -> Option<i64> {
        self.session_cache_read_input_tokens
            .or(self.context_window_cache_read_input_tokens)
    }

    fn usage(&self) -> Option<TokenUsage> {
        let (input, output, cache_read) = (self.input(), self.output(), self.cache_read());
        if input.is_none() && output.is_none() && cache_read.is_none() {
            return None;
        }
        let count = |value: Option<i64>| u64::try_from(value.unwrap_or(0)).unwrap_or(0);
        let usage = TokenUsage::new(count(input), count(output));
        Some(match cache_read {
            Some(_) => usage.with_cache_read(count(cache_read)),
            None => usage,
        })
    }
}

impl<'de> Deserialize<'de> for StepExecution {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error;

        let mut fields = StepExecutionFields::deserialize(deserializer)?;
        let step_type = StepType::from_wire_str(fields.step_type.as_deref().unwrap_or_default());
        let config = StepConfig::from_value(&step_type, fields.config.take().unwrap_or_default())
            .map_err(|e| {
            D::Error::custom(format!(
                "Invalid {step_type} config for step execution {}: {e}",
                fields.id.map(|id| id.to_string()).unwrap_or_default()
            ))
        })?;
        Ok(Self::from_fields(fields, config))
    }
}

impl StepExecution {
    // History selects scalar context only. A full execute payload still
    // requires validated script config in the normal deserializer.
    pub(crate) fn deserialize_history<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        Ok(Self::from_fields(
            StepExecutionFields::deserialize(deserializer)?,
            None,
        ))
    }

    fn from_fields(fields: StepExecutionFields, config: Option<StepConfig>) -> Self {
        let completed_at = fields.completed_at.or(if fields.status.is_terminal() {
            fields.updated_at
        } else {
            None
        });

        StepExecution {
            id: fields.id,
            task_id: fields.task_id,
            task_run_id: fields.task_run_id,
            workflow_id: fields.workflow_id,
            step_id: fields.step_id,
            step_name: fields.step_name,
            step_type: fields.step_type,
            started_at: fields.started_at,
            completed_at,
            status: fields.status,
            context: fields.context,
            config,
            output: fields.output,
            transition_result: fields.transition_result,
            model_used: fields.model_used,
            session_id: fields.session_id,
            token_usage: fields
                .token_usage
                .or_else(|| fields.usage.token_counters.usage()),
            cost_usd: fields.usage.cost_usd,
            duration_ms: fields.duration_ms,
            model_provider: fields.model_provider,
            handoff: fields.handoff,
            draft: fields.draft,
        }
    }
}

impl StepExecution {
    /// Create a new step execution
    pub fn new(task_id: TaskId, workflow_id: WorkflowId, step_name: impl Into<String>) -> Self {
        Self {
            id: None,
            task_id,
            task_run_id: None,
            workflow_id,
            step_id: None,
            step_name: step_name.into(),
            step_type: None,
            started_at: Utc::now(),
            completed_at: None,
            status: ExecutionStatus::InProgress,
            context: None,
            config: None,
            output: None,
            transition_result: None,
            model_used: None,
            session_id: None,
            token_usage: None,
            cost_usd: None,
            duration_ms: None,
            model_provider: None,
            handoff: None,
            draft: None,
        }
    }

    /// Set model provider
    pub fn with_model_provider(mut self, provider: impl Into<String>) -> Self {
        self.model_provider = Some(provider.into());
        self
    }

    /// Set task run ID
    pub fn with_task_run_id(mut self, task_run_id: TaskRunId) -> Self {
        self.task_run_id = Some(task_run_id);
        self
    }

    /// Set handoff payload (JSON-encoded string)
    pub fn with_handoff(mut self, handoff: impl Into<String>) -> Self {
        self.handoff = Some(handoff.into());
        self
    }

    /// Set started_at
    pub fn with_started_at(mut self, started_at: DateTime<Utc>) -> Self {
        self.started_at = started_at;
        self
    }

    /// Set context
    pub fn with_context(mut self, context: impl Into<String>) -> Self {
        self.context = Some(context.into());
        self
    }

    pub fn with_config(mut self, config: StepConfig) -> Self {
        self.config = Some(config);
        self
    }

    /// Rendered prompt of an `llm_inference` execution
    pub fn prompt(&self) -> Option<&str> {
        self.config.as_ref().and_then(StepConfig::prompt)
    }

    /// Rendered execute snapshot, including its resolved JSON input.
    pub fn execute(&self) -> Option<&ExecuteConfig> {
        self.config.as_ref().and_then(StepConfig::execute)
    }

    /// Set output
    pub fn with_output(mut self, output: impl Into<String>) -> Self {
        self.output = Some(output.into());
        self
    }

    /// Set transition result
    pub fn with_transition_result(mut self, result: impl Into<String>) -> Self {
        self.transition_result = Some(result.into());
        self
    }

    /// Set model used
    pub fn with_model_used(mut self, model: impl Into<String>) -> Self {
        self.model_used = Some(model.into());
        self
    }

    /// Set session ID
    pub fn with_session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    /// Set token usage
    pub fn with_token_usage(mut self, usage: TokenUsage) -> Self {
        self.token_usage = Some(usage);
        self
    }

    /// Set cost
    pub fn with_cost_usd(mut self, cost: f64) -> Self {
        self.cost_usd = Some(cost);
        self
    }

    /// Set duration
    pub fn with_duration_ms(mut self, duration: u64) -> Self {
        self.duration_ms = Some(duration);
        self
    }

    /// Mark as completed
    pub fn complete(&mut self) {
        self.status = ExecutionStatus::Completed;
        self.completed_at = Some(Utc::now());
    }

    /// Mark as completed at specific time
    pub fn complete_at(&mut self, completed_at: DateTime<Utc>) {
        self.status = ExecutionStatus::Completed;
        self.completed_at = Some(completed_at);
    }

    /// Mark as failed
    pub fn fail(&mut self) {
        self.status = ExecutionStatus::Failed;
        self.completed_at = Some(Utc::now());
    }

    /// Mark as failed at specific time
    pub fn fail_at(&mut self, completed_at: DateTime<Utc>) {
        self.status = ExecutionStatus::Failed;
        self.completed_at = Some(completed_at);
    }

    /// Check if finished
    pub fn is_finished(&self) -> bool {
        self.status.is_terminal()
    }

    /// Get duration
    pub fn duration(&self) -> Option<chrono::Duration> {
        self.completed_at.map(|end| end - self.started_at)
    }
}

impl PartialEq for StepExecution {
    fn eq(&self, other: &Self) -> bool {
        self.task_id == other.task_id
            && self.task_run_id == other.task_run_id
            && self.workflow_id == other.workflow_id
            && self.step_id == other.step_id
            && self.step_name == other.step_name
            && self.step_type == other.step_type
            && self.status == other.status
    }
}

impl Eq for StepExecution {}

/// A session log entry (domain model)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct SessionLog {
    /// Unique identifier
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<SessionLogId>,

    /// Step execution ID
    pub step_execution_id: StepExecutionId,

    /// Log content
    pub content: String,

    /// Log format, e.g. stream-json or openai
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,

    /// Stable key for log entries that should be updated in place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logical_key: Option<String>,

    /// When Sacrum accepted the first event of this log's logical item.
    /// Clients order items by it; rows stored before Sacrum recorded it
    /// omit it and fall back to `created_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_started_at: Option<DateTime<Utc>>,

    /// When created
    #[serde(alias = "inserted_at")]
    pub created_at: DateTime<Utc>,
}

impl SessionLog {
    /// Create a new session log
    pub fn new(step_execution_id: StepExecutionId, content: impl Into<String>) -> Self {
        Self {
            id: None,
            step_execution_id,
            content: content.into(),
            format: None,
            logical_key: None,
            item_started_at: None,
            created_at: Utc::now(),
        }
    }

    /// Set log format
    pub fn with_format(mut self, format: impl Into<String>) -> Self {
        self.format = Some(format.into());
        self
    }

    /// Set logical key for upsertable session logs
    pub fn with_logical_key(mut self, logical_key: impl Into<String>) -> Self {
        self.logical_key = Some(logical_key.into());
        self
    }

    /// Set creation time
    pub fn with_created_at(mut self, created_at: DateTime<Utc>) -> Self {
        self.created_at = created_at;
        self
    }
}

impl PartialEq for SessionLog {
    fn eq(&self, other: &Self) -> bool {
        self.step_execution_id == other.step_execution_id && self.content == other.content
    }
}

impl Eq for SessionLog {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::LlmInferenceConfig;

    #[test]
    fn step_execution_wire_requires_started_at() {
        let execution = serde_json::json!({
            "id": crate::fixture_id("exec-1"),
            "task_id": crate::fixture_id("task-1"),
            "workflow_id": crate::fixture_id("wf-1"),
            "step_name": "review",
            "status": "in_progress",
        });
        let error = serde_json::from_value::<StepExecution>(execution.clone()).unwrap_err();
        assert!(error.to_string().contains("started_at"), "{error}");

        let mut execution = execution;
        execution["inserted_at"] = serde_json::json!("2026-05-07T12:00:00Z");
        let decoded: StepExecution = serde_json::from_value(execution).unwrap();
        assert_eq!(decoded.started_at.to_rfc3339(), "2026-05-07T12:00:00+00:00");
    }

    #[test]
    fn step_execution_new_and_builders() {
        let exec = StepExecution::new(
            crate::Id::fixture("task1"),
            crate::Id::fixture("wf1"),
            "review",
        )
        .with_task_run_id(crate::Id::fixture("run1"))
        .with_context("ctx")
        .with_config(StepConfig::LlmInference(Box::new(LlmInferenceConfig {
            prompt: Some("do stuff".to_string()),
            ..Default::default()
        })))
        .with_output("done")
        .with_transition_result("next_step")
        .with_model_used("claude-3")
        .with_session_id("sess1")
        .with_token_usage(TokenUsage {
            input_tokens: 100,
            output_tokens: 50,
            cache_creation_input_tokens: Some(0),
            cache_read_input_tokens: Some(0),
        })
        .with_cost_usd(0.05)
        .with_duration_ms(1500);

        assert_eq!(exec.task_id, crate::Id::fixture("task1"));
        assert_eq!(exec.task_run_id, Some(crate::Id::fixture("run1")));
        assert_eq!(exec.workflow_id, crate::Id::fixture("wf1"));
        assert_eq!(exec.step_name, "review");
        assert_eq!(exec.context.as_deref(), Some("ctx"));
        assert_eq!(exec.prompt(), Some("do stuff"));
        assert_eq!(exec.output.as_deref(), Some("done"));
        assert_eq!(exec.transition_result.as_deref(), Some("next_step"));
        assert_eq!(exec.model_used.as_deref(), Some("claude-3"));
        assert_eq!(exec.session_id.as_deref(), Some("sess1"));
        assert!(exec.token_usage.is_some());
        assert_eq!(exec.cost_usd, Some(0.05));
        assert_eq!(exec.duration_ms, Some(1500));
        assert_eq!(exec.status, ExecutionStatus::InProgress);
    }

    #[test]
    fn step_execution_handoff_and_model_provider_round_trip() {
        let exec = StepExecution::new(crate::Id::fixture("t"), crate::Id::fixture("w"), "route")
            .with_model_provider("anthropic")
            .with_handoff(r#"{"to":"impl_step","reason":"approved"}"#);
        assert_eq!(exec.model_provider.as_deref(), Some("anthropic"));
        assert_eq!(
            exec.handoff.as_deref(),
            Some(r#"{"to":"impl_step","reason":"approved"}"#)
        );

        let json = serde_json::to_string(&exec).expect("serialize");
        assert!(json.contains("\"handoff\""));
        assert!(json.contains("\"model_provider\""));
        let back: StepExecution = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.handoff, exec.handoff);
        assert_eq!(back.model_provider, exec.model_provider);

        // When unset the fields should be omitted from the wire format.
        let bare = StepExecution::new(crate::Id::fixture("t"), crate::Id::fixture("w"), "s");
        let bare_json = serde_json::to_string(&bare).expect("serialize bare");
        assert!(!bare_json.contains("\"handoff\""));
        assert!(!bare_json.contains("\"model_provider\""));
        assert!(!bare_json.contains("\"task_run_id\""));
    }

    #[test]
    fn step_execution_decodes_config_by_step_type() {
        let json = serde_json::json!({
            "task_id": crate::fixture_id("task-1"),
            "workflow_id": crate::fixture_id("workflow-1"),
            "step_id": crate::fixture_id("step-1"),
            "step_name": "classify",
            "step_type": "structured_inference",
            "started_at": "2026-05-07T12:00:00Z",
            "status": "completed",
            "config": {
                "__type__": "structured_inference",
                "version": 1,
                "provider": "typesafe",
                "model": "jev",
                "state": {"title": "Resolved title"},
                "questions": {"is_urgent": {"type": "noul", "instructions": "urgent?", "criteria": "yes"}}
            }
        });

        let exec: StepExecution = serde_json::from_value(json).expect("deserialize");
        assert_eq!(exec.step_id, Some(crate::Id::fixture("step-1")));

        let config = exec
            .config
            .as_ref()
            .and_then(StepConfig::structured_inference)
            .expect("structured_inference config");
        assert_eq!(config.provider.as_deref(), Some("typesafe"));
        assert_eq!(
            config.state,
            Some(serde_json::json!({"title": "Resolved title"}))
        );
        assert_eq!(exec.prompt(), None);

        let round_trip: StepExecution =
            serde_json::from_value(serde_json::to_value(&exec).unwrap()).unwrap();
        assert_eq!(round_trip.config, exec.config);

        let human: StepExecution = serde_json::from_value(serde_json::json!({
            "task_id": crate::fixture_id("task-1"),
            "workflow_id": crate::fixture_id("workflow-1"),
            "step_name": "approve",
            "step_type": "human_input",
            "started_at": "2026-05-07T12:00:00Z",
            "status": "completed",
            "config": null
        }))
        .unwrap();
        assert_eq!(human.config, None);
    }

    #[test]
    fn step_execution_legacy_payload_defaults_task_run_id() {
        let json = r#"{
            "task_id": "c6d86a12-bd1c-5e5c-b5c7-914f09a2b88a",
            "workflow_id": "63c0dfd9-9af6-5c19-aa4f-b3307e2fd5e4",
            "step_name": "execute",
            "started_at": "2026-05-07T12:00:00Z",
            "status": "in_progress"
        }"#;

        let execution: StepExecution =
            serde_json::from_str(json).expect("deserialize legacy step execution");

        assert_eq!(execution.task_id, crate::Id::fixture("task-1"));
        assert_eq!(execution.task_run_id, None);
        assert_eq!(execution.status, ExecutionStatus::InProgress);
    }

    #[test]
    fn step_execution_with_started_at() {
        let t = Utc::now();
        let exec = StepExecution::new(crate::Id::fixture("t"), crate::Id::fixture("w"), "s")
            .with_started_at(t);
        assert_eq!(exec.started_at, t);
    }

    #[test]
    fn step_execution_complete_and_fail() {
        let mut exec = StepExecution::new(crate::Id::fixture("t"), crate::Id::fixture("w"), "s");
        assert!(!exec.is_finished());
        assert!(exec.duration().is_none());

        exec.complete();
        assert_eq!(exec.status, ExecutionStatus::Completed);
        assert!(exec.completed_at.is_some());
        assert!(exec.is_finished());
        assert!(exec.duration().is_some());

        let mut exec2 = StepExecution::new(crate::Id::fixture("t"), crate::Id::fixture("w"), "s");
        let t = Utc::now();
        exec2.complete_at(t);
        assert_eq!(exec2.completed_at, Some(t));

        let mut exec3 = StepExecution::new(crate::Id::fixture("t"), crate::Id::fixture("w"), "s");
        exec3.fail();
        assert_eq!(exec3.status, ExecutionStatus::Failed);
        assert!(exec3.is_finished());

        let mut exec4 = StepExecution::new(crate::Id::fixture("t"), crate::Id::fixture("w"), "s");
        exec4.fail_at(t);
        assert_eq!(exec4.completed_at, Some(t));
        assert_eq!(exec4.status, ExecutionStatus::Failed);
    }

    #[test]
    fn step_execution_partial_eq() {
        let a = StepExecution::new(crate::Id::fixture("t"), crate::Id::fixture("w"), "s");
        let b = StepExecution::new(crate::Id::fixture("t"), crate::Id::fixture("w"), "s");
        assert_eq!(a, b);

        let c = StepExecution::new(crate::Id::fixture("t2"), crate::Id::fixture("w"), "s");
        assert_ne!(a, c);
    }

    // ─── SessionLog ─────────────────────────────────────────────────

    #[test]
    fn session_log_new_and_builders() {
        let t = Utc::now();
        let log = SessionLog::new(crate::Id::fixture("exec1"), "log content")
            .with_format("anthropic")
            .with_logical_key("thinking:sess-1")
            .with_created_at(t);
        assert_eq!(log.step_execution_id, crate::Id::fixture("exec1"));
        assert_eq!(log.content, "log content");
        assert_eq!(log.format.as_deref(), Some("anthropic"));
        assert_eq!(log.logical_key.as_deref(), Some("thinking:sess-1"));
        assert_eq!(log.created_at, t);
    }

    #[test]
    fn session_log_partial_eq() {
        let a = SessionLog::new(crate::Id::fixture("e1"), "content");
        let b = SessionLog::new(crate::Id::fixture("e1"), "content");
        assert_eq!(a, b);
        let c = SessionLog::new(crate::Id::fixture("e2"), "content");
        assert_ne!(a, c);
    }

    // ─── ExecutionStatus Enum Tests ─────────────────────────────────

    #[test]
    fn execution_status_as_str() {
        assert_eq!(ExecutionStatus::InProgress.as_str(), "in_progress");
        assert_eq!(ExecutionStatus::Completed.as_str(), "completed");
        assert_eq!(ExecutionStatus::Failed.as_str(), "failed");
        assert_eq!(ExecutionStatus::Cancelling.as_str(), "cancelling");
        assert_eq!(ExecutionStatus::Cancelled.as_str(), "cancelled");
    }

    #[test]
    fn execution_status_display() {
        assert_eq!(ExecutionStatus::InProgress.to_string(), "in_progress");
        assert_eq!(ExecutionStatus::Completed.to_string(), "completed");
        assert_eq!(ExecutionStatus::Failed.to_string(), "failed");
        assert_eq!(ExecutionStatus::Cancelling.to_string(), "cancelling");
        assert_eq!(ExecutionStatus::Cancelled.to_string(), "cancelled");
    }

    #[test]
    fn execution_status_parse() {
        assert_eq!(
            ExecutionStatus::parse("in_progress"),
            Some(ExecutionStatus::InProgress)
        );
        assert_eq!(
            ExecutionStatus::parse("completed"),
            Some(ExecutionStatus::Completed)
        );
        assert_eq!(
            ExecutionStatus::parse("failed"),
            Some(ExecutionStatus::Failed)
        );
        assert_eq!(
            ExecutionStatus::parse("cancelling"),
            Some(ExecutionStatus::Cancelling)
        );
        assert_eq!(
            ExecutionStatus::parse("cancelled"),
            Some(ExecutionStatus::Cancelled)
        );
        assert_eq!(ExecutionStatus::parse("invalid"), None);
        assert_eq!(ExecutionStatus::parse(""), None);
    }

    #[test]
    fn execution_status_is_terminal() {
        assert!(!ExecutionStatus::InProgress.is_terminal());
        assert!(ExecutionStatus::Completed.is_terminal());
        assert!(ExecutionStatus::Failed.is_terminal());
        assert!(!ExecutionStatus::Cancelling.is_terminal());
        assert!(ExecutionStatus::Cancelled.is_terminal());
    }
}
