//! ExecutionService implementation for Sacrum GraphQL API
//!
//! Implements the ExecutionService trait by making GraphQL calls to the Sacrum API.
//! Supports reading and updating executions plus creating/listing session logs.

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::json;
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::execution_service::{
    ExecutionService, StopRunTarget, TASK_RUN_HISTORY_PAGE_MAX, TaskRunHistoryEntry,
    TaskRunHistoryPage, TaskRunHistoryQuery, TaskRunHistoryTask,
};
use vertebrae_core::models::{
    ExecutionStatus, HumanInputDraft, Level, SessionLog, StepConfig, StepExecution, StepType,
    TaskRun, TaskRunStatus, TaskRunTrace,
};

use crate::api_types::{
    SessionLogResponse, StepExecutionResponse, TaskRunResponse, TaskRunTraceResponse,
};
use crate::client::{GraphqlClient, with_fragments};
use crate::queries::executions::{
    ACTIVE_RUN, CREATE_LOG, EXECUTION_FIELDS, GET_EXECUTION, HUMAN_INPUT_DRAFT, LIST_EXECUTIONS,
    LIST_LOGS, ORCHESTRATE_TASK, RUN_WORKFLOW, SESSION_LOG_FIELDS, SET_HUMAN_INPUT_DRAFT,
    STOP_ORCHESTRATOR, STOP_RUN, SUBMIT_HUMAN_INPUT_DRAFT, TASK_RUN, TASK_RUN_FIELDS,
    TASK_RUN_HISTORY, TASK_RUN_TRACE, TASK_RUN_TRACE_FIELDS, TASK_RUNS, UPDATE_EXECUTION,
};
use crate::task_service::parse_level;

/// Response shape for mutations that return only an id
#[derive(Debug, Deserialize)]
struct IdOnly {
    id: String,
}

#[derive(Debug, Deserialize)]
struct TaskRunHistoryTaskResponse {
    id: String,
    title: String,
    level: String,
    #[serde(default)]
    parent_id: Option<String>,
    #[serde(default)]
    workflow_id: Option<String>,
    #[serde(default)]
    workflow_name: Option<String>,
    #[serde(default)]
    completed_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TaskRunHistoryEntryResponse {
    task_run: TaskRunResponse,
    task: TaskRunHistoryTaskResponse,
}

#[derive(Debug, Deserialize)]
struct TaskRunHistoryPageResponse {
    entries: Vec<TaskRunHistoryEntryResponse>,
    has_more: bool,
    hidden_completed_count: u64,
}

fn uuid_arg(id: &str, field: &str) -> ServiceResult<String> {
    uuid::Uuid::parse_str(id)
        .map(|_| id.to_owned())
        .map_err(|e| ServiceError::InvalidInput(format!("invalid {field}: {e}")))
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn json_value_to_string(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn parse_datetime(value: Option<&str>) -> Option<chrono::DateTime<chrono::Utc>> {
    value
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&chrono::Utc))
}

/// ExecutionService implementation for Sacrum GraphQL client
pub struct SacrumExecutionService {
    client: GraphqlClient,
}

impl SacrumExecutionService {
    /// Create a new SacrumExecutionService with a GraphQL client
    pub fn new(client: GraphqlClient) -> Self {
        Self { client }
    }

    pub fn response_to_execution(response: &StepExecutionResponse) -> ServiceResult<StepExecution> {
        let status =
            ExecutionStatus::parse(&response.status).unwrap_or(ExecutionStatus::InProgress);

        let started_at =
            parse_datetime(response.inserted_at.as_deref()).unwrap_or_else(chrono::Utc::now);

        let completed_at = if status.is_terminal() {
            parse_datetime(response.updated_at.as_deref())
        } else {
            None
        };

        let step_type = StepType::from_wire_str(response.step_type.as_deref().unwrap_or_default());
        let config =
            StepConfig::from_value(&step_type, response.config.clone().unwrap_or_default())
                .map_err(|e| {
                    ServiceError::validation_failed(format!(
                        "Invalid {step_type} config for step execution {}: {e}",
                        response.id
                    ))
                })?;

        Ok(StepExecution {
            id: Some(response.id.clone()),
            task_id: response.task_id.clone(),
            task_run_id: response.task_run_id.clone(),
            workflow_id: response.workflow_id.clone(),
            step_name: response.step_name.clone(),
            step_type: response.step_type.clone(),
            started_at,
            completed_at,
            status,
            context: response.context.as_ref().map(json_value_to_string),
            config,
            output: response.output.clone(),
            transition_result: response.transition_result.clone(),
            model_used: response.model.clone(),
            session_id: None,
            token_usage: {
                let input = response.effective_input_tokens();
                let output = response.effective_output_tokens();
                let cache_read = response.effective_cache_read_tokens();
                (input.is_some() || output.is_some() || cache_read.is_some()).then(|| {
                    let mut usage = vertebrae_core::TokenUsage::new(
                        input.unwrap_or(0).max(0) as u64,
                        output.unwrap_or(0).max(0) as u64,
                    );
                    if let Some(cr) = cache_read {
                        usage = usage.with_cache_read(cr.max(0) as u64);
                    }
                    usage
                })
            },
            cost_usd: response.cost,
            duration_ms: response.duration_ms.map(|v| v as u64),
            model_provider: response.model_provider.clone(),
            handoff: response.handoff.as_ref().map(json_value_to_string),
            draft: response.draft.clone(),
        })
    }

    pub fn response_to_task_run(response: &TaskRunResponse) -> TaskRun {
        TaskRun {
            id: response.id.clone(),
            task_id: response.task_id.clone(),
            project_id: response.project_id.clone().unwrap_or_default(),
            user_id: response.user_id.clone(),
            max_concurrency: response.max_concurrency,
            status: TaskRunStatus::parse(&response.status).unwrap_or(TaskRunStatus::Queued),
            started_at: parse_datetime(response.started_at.as_deref()),
            ended_at: parse_datetime(response.ended_at.as_deref()),
            stop_requested_at: parse_datetime(response.stop_requested_at.as_deref()),
            latest_step_execution_id: response.latest_step_execution_id.clone(),
            outcome_kind: response.outcome_kind.clone(),
            outcome_context: response.outcome_context.clone(),
            parent_task_run_id: response.parent_task_run_id.clone(),
            root_task_run_id: response.root_task_run_id.clone(),
            triggered_by_step_execution_id: response.triggered_by_step_execution_id.clone(),
            inserted_at: parse_datetime(response.inserted_at.as_deref()),
            updated_at: parse_datetime(response.updated_at.as_deref()),
        }
    }

    pub fn response_to_log(response: &SessionLogResponse) -> SessionLog {
        let created_at =
            parse_datetime(response.inserted_at.as_deref()).unwrap_or_else(chrono::Utc::now);

        SessionLog {
            id: Some(response.id.clone()),
            step_execution_id: response.step_execution_id.clone(),
            content: response.content.clone(),
            format: response.format.clone(),
            logical_key: response.logical_key.clone(),
            created_at,
        }
    }
}

#[async_trait]
impl ExecutionService for SacrumExecutionService {
    async fn get_execution(&self, id: &str) -> ServiceResult<Option<StepExecution>> {
        let query = with_fragments(GET_EXECUTION, &[EXECUTION_FIELDS]);
        let variables = json!({ "id": id });

        let response: StepExecutionResponse = self
            .client
            .execute(&query, variables, "step_execution")
            .await?;

        Self::response_to_execution(&response).map(Some)
    }

    async fn list_executions_for_task(&self, task_id: &str) -> ServiceResult<Vec<StepExecution>> {
        let query = with_fragments(LIST_EXECUTIONS, &[EXECUTION_FIELDS]);
        let variables = json!({ "task_id": task_id });

        let responses: Vec<StepExecutionResponse> = self
            .client
            .execute(&query, variables, "step_executions")
            .await?;

        responses.iter().map(Self::response_to_execution).collect()
    }

    async fn get_latest_execution_for_task(
        &self,
        task_id: &str,
    ) -> ServiceResult<Option<StepExecution>> {
        let executions = self.list_executions_for_task(task_id).await?;
        Ok(executions.into_iter().last())
    }

    async fn update_execution(
        &self,
        execution_id: &str,
        output: Option<String>,
        transition_result: Option<String>,
    ) -> ServiceResult<()> {
        let variables = json!({
            "id": execution_id,
            "output": output,
            "transition_result": transition_result,
        });

        self.client
            .execute_void(UPDATE_EXECUTION, variables)
            .await?;

        Ok(())
    }

    async fn update_execution_status(
        &self,
        execution_id: &str,
        params: vertebrae_core::execution_service::UpdateExecutionStatusParams,
    ) -> ServiceResult<()> {
        let mut variables = json!({
            "id": execution_id,
            "status": params.status.as_str(),
        });
        if let Some(output) = &params.output {
            variables["output"] = json!(output);
        }
        if let Some(input_tokens) = params.input_tokens {
            variables["input_tokens"] = json!(input_tokens);
        }
        if let Some(output_tokens) = params.output_tokens {
            variables["output_tokens"] = json!(output_tokens);
        }
        if let Some(cost) = params.cost {
            variables["cost"] = json!(cost);
        }
        if let Some(duration_ms) = params.duration_ms {
            variables["duration_ms"] = json!(duration_ms);
        }
        if let Some(model) = &params.model {
            variables["model"] = json!(model);
        }
        if let Some(provider) = &params.model_provider {
            variables["model_provider"] = json!(provider);
        }
        if let Some(harness) = &params.harness {
            variables["harness"] = json!(harness);
        }
        if let Some(native_session_id) = &params.native_session_id {
            variables["native_session_id"] = json!(native_session_id);
        }

        #[derive(serde::Deserialize)]
        struct StatusAcknowledgment {
            id: String,
            status: ExecutionStatus,
        }
        let ack: StatusAcknowledgment = self
            .client
            .execute(UPDATE_EXECUTION, variables, "update_step_execution")
            .await?;
        // Sacrum can reject structured output and durably fail a completion.
        let accepted = ack.status == params.status
            || (params.status == ExecutionStatus::Completed
                && ack.status == ExecutionStatus::Failed);
        if ack.id != execution_id || !accepted {
            return Err(ServiceError::validation_failed(format!(
                "Execution update for {execution_id} ({:?}) acknowledged {} ({:?})",
                params.status, ack.id, ack.status
            )));
        }

        Ok(())
    }

    async fn add_log(&self, log: SessionLog) -> ServiceResult<String> {
        let variables = json!({
            "step_execution_id": log.step_execution_id,
            "content": log.content,
            "format": log.format,
            "logicalKey": log.logical_key,
        });

        let result: IdOnly = self
            .client
            .execute(CREATE_LOG, variables, "create_session_log")
            .await?;

        Ok(result.id)
    }

    async fn list_logs_for_execution(&self, execution_id: &str) -> ServiceResult<Vec<SessionLog>> {
        let variables = json!({ "step_execution_id": execution_id });

        let responses: Vec<SessionLogResponse> = self
            .client
            .execute(LIST_LOGS, variables, "session_logs")
            .await?;

        Ok(responses.iter().map(Self::response_to_log).collect())
    }

    async fn orchestrate_task(&self, task_id: &str) -> ServiceResult<()> {
        let variables = json!({
            "task_id": task_id,
        });

        let _: IdOnly = self
            .client
            .execute(ORCHESTRATE_TASK, variables, "orchestrate_task")
            .await?;

        Ok(())
    }

    async fn stop_orchestrator(&self, task_id: &str) -> ServiceResult<()> {
        let variables = json!({
            "task_id": task_id,
        });

        let _: IdOnly = self
            .client
            .execute(STOP_ORCHESTRATOR, variables, "stop_orchestrator")
            .await?;

        Ok(())
    }

    async fn active_run(&self, task_id: &str) -> ServiceResult<Option<TaskRun>> {
        let query = with_fragments(ACTIVE_RUN, &[TASK_RUN_FIELDS]);
        let variables = json!({ "task_id": task_id });

        let response: Option<TaskRunResponse> =
            self.client.execute(&query, variables, "active_run").await?;

        Ok(response.as_ref().map(Self::response_to_task_run))
    }

    async fn task_runs(&self, task_id: &str) -> ServiceResult<Vec<TaskRun>> {
        let query = with_fragments(TASK_RUNS, &[TASK_RUN_FIELDS]);
        let variables = json!({ "task_id": task_id });

        let responses: Vec<TaskRunResponse> =
            self.client.execute(&query, variables, "task_runs").await?;

        Ok(responses.iter().map(Self::response_to_task_run).collect())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn task_run_history(
        &self,
        query: TaskRunHistoryQuery,
    ) -> ServiceResult<TaskRunHistoryPage> {
        if let Some(limit) = query.limit
            && !(1..=TASK_RUN_HISTORY_PAGE_MAX).contains(&limit)
        {
            return Err(ServiceError::InvalidInput(format!(
                "run history page limit must be between 1 and {TASK_RUN_HISTORY_PAGE_MAX}, got {limit}"
            )));
        }
        let mut variables = serde_json::Map::new();
        variables.insert(
            "project_id".into(),
            json!(uuid_arg(self.client.project_id(), "active project id")?),
        );
        variables.insert("include_completed".into(), json!(query.include_completed));
        // Omitted rather than null: Sacrum treats an explicit null cursor
        // argument as supplied.
        if let Some(cursor) = query.after {
            variables.insert(
                "after_updated_at".into(),
                json!(
                    cursor
                        .updated_at
                        .to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
                ),
            );
            variables.insert(
                "after_id".into(),
                json!(uuid_arg(&cursor.id, "run history cursor id")?),
            );
        }
        if let Some(limit) = query.limit {
            variables.insert("limit".into(), json!(limit));
        }
        if let Some(search) = query.search.filter(|search| !search.trim().is_empty()) {
            variables.insert("search".into(), json!(search));
        }

        let page: TaskRunHistoryPageResponse = self
            .client
            .execute(
                TASK_RUN_HISTORY,
                serde_json::Value::Object(variables),
                "project_run_history",
            )
            .await?;

        Ok(TaskRunHistoryPage {
            entries: page
                .entries
                .iter()
                .map(|entry| TaskRunHistoryEntry {
                    task_run: Self::response_to_task_run(&entry.task_run),
                    task: TaskRunHistoryTask {
                        id: entry.task.id.clone(),
                        title: entry.task.title.clone(),
                        level: parse_level(&entry.task.level).unwrap_or(Level::Task),
                        parent_id: entry.task.parent_id.clone(),
                        workflow_id: entry.task.workflow_id.clone(),
                        workflow_name: entry.task.workflow_name.clone(),
                        completed_at: parse_datetime(entry.task.completed_at.as_deref()),
                    },
                })
                .collect(),
            has_more: page.has_more,
            hidden_completed_count: page.hidden_completed_count,
        })
    }

    async fn task_run(&self, task_run_id: &str) -> ServiceResult<Option<TaskRun>> {
        let query = with_fragments(TASK_RUN, &[TASK_RUN_FIELDS]);
        let variables = json!({ "id": task_run_id });

        let response: Option<TaskRunResponse> =
            self.client.execute(&query, variables, "task_run").await?;

        Ok(response.as_ref().map(Self::response_to_task_run))
    }

    async fn task_run_trace(&self, root_task_run_id: &str) -> ServiceResult<TaskRunTrace> {
        let query = with_fragments(
            TASK_RUN_TRACE,
            &[
                TASK_RUN_FIELDS,
                EXECUTION_FIELDS,
                SESSION_LOG_FIELDS,
                TASK_RUN_TRACE_FIELDS,
            ],
        );
        let variables = json!({ "root_task_run_id": root_task_run_id });

        let response: TaskRunTraceResponse = self
            .client
            .execute(&query, variables, "task_run_trace")
            .await?;

        Ok(TaskRunTrace {
            root_task_run_id: response.root_task_run_id,
            task_runs: response
                .task_runs
                .iter()
                .map(Self::response_to_task_run)
                .collect(),
            step_executions: response
                .step_executions
                .iter()
                .map(Self::response_to_execution)
                .collect::<ServiceResult<_>>()?,
            session_logs: response
                .session_logs
                .iter()
                .map(Self::response_to_log)
                .collect(),
        })
    }

    async fn run_workflow(
        &self,
        task_id: &str,
        max_concurrency: Option<i32>,
    ) -> ServiceResult<TaskRun> {
        let query = with_fragments(RUN_WORKFLOW, &[TASK_RUN_FIELDS]);
        let variables = json!({
            "task_id": task_id,
            "max_concurrency": max_concurrency,
        });

        let response: TaskRunResponse = self
            .client
            .execute(&query, variables, "run_workflow")
            .await?;

        Ok(Self::response_to_task_run(&response))
    }

    async fn stop_run(&self, target: StopRunTarget) -> ServiceResult<Option<TaskRun>> {
        let query = with_fragments(STOP_RUN, &[TASK_RUN_FIELDS]);
        let mut variables = serde_json::Map::new();
        match target {
            StopRunTarget::TaskId(task_id) => {
                variables.insert("task_id".to_string(), json!(task_id));
            }
            StopRunTarget::TaskRunId(task_run_id) => {
                variables.insert("task_run_id".to_string(), json!(task_run_id));
            }
        }

        let response: Option<TaskRunResponse> = self
            .client
            .execute(&query, serde_json::Value::Object(variables), "stop_run")
            .await?;

        Ok(response.as_ref().map(Self::response_to_task_run))
    }

    async fn human_input_draft(&self, execution_id: &str) -> ServiceResult<HumanInputDraft> {
        let variables = json!({ "execution_id": execution_id });
        Ok(self
            .client
            .execute(HUMAN_INPUT_DRAFT, variables, "human_input_draft")
            .await?)
    }

    async fn set_human_input_draft(
        &self,
        execution_id: &str,
        values: serde_json::Map<String, serde_json::Value>,
    ) -> ServiceResult<HumanInputDraft> {
        // The Json scalar parses its input from a string.
        let values = serde_json::to_string(&values)
            .map_err(|e| ServiceError::validation_failed(format!("Invalid draft values: {e}")))?;
        let variables = json!({ "execution_id": execution_id, "values": values });
        Ok(self
            .client
            .execute(SET_HUMAN_INPUT_DRAFT, variables, "set_human_input_draft")
            .await?)
    }

    async fn submit_human_input_draft(&self, execution_id: &str) -> ServiceResult<HumanInputDraft> {
        let variables = json!({ "execution_id": execution_id });
        Ok(self
            .client
            .execute(
                SUBMIT_HUMAN_INPUT_DRAFT,
                variables,
                "submit_human_input_draft",
            )
            .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api_types::StepExecutionResponse;

    fn create_test_client() -> GraphqlClient {
        GraphqlClient::new(crate::config::SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "token".to_string(),
            "test-project".to_string(),
        ))
    }

    #[test]
    fn test_service_new_creates_service() {
        let client = create_test_client();
        let _service = SacrumExecutionService::new(client);
    }

    #[test]
    fn test_response_to_execution_conversion() {
        let response = StepExecutionResponse {
            id: "exec-1".to_string(),
            task_id: "task-1".to_string(),
            task_run_id: Some("run-1".to_string()),
            workflow_id: "wf-1".to_string(),
            step_name: "review".to_string(),
            step_type: Some("human_input".to_string()),
            status: "completed".to_string(),
            context: Some(serde_json::Value::String("ctx".to_string())),
            config: None,
            output: Some("output".to_string()),
            transition_result: Some("next".to_string()),
            model: Some("claude-opus".to_string()),
            model_provider: None,
            input_tokens: Some(1000),
            output_tokens: Some(500),
            session_input_tokens: None,
            session_cache_read_input_tokens: None,
            session_output_tokens: None,
            session_total_tokens: None,
            context_window_input_tokens: None,
            context_window_cache_read_input_tokens: None,
            context_window_total_tokens: None,
            cost: Some(0.05),
            duration_ms: Some(1500),
            handoff: Some(serde_json::json!({"to": "next-task"})),
            draft: None,
            inserted_at: Some("2024-01-01T00:00:00Z".to_string()),
            updated_at: Some("2024-01-01T00:01:00Z".to_string()),
        };

        let execution = SacrumExecutionService::response_to_execution(&response).unwrap();

        assert_eq!(execution.id, Some("exec-1".to_string()));
        assert_eq!(execution.task_id, "task-1");
        assert_eq!(execution.task_run_id.as_deref(), Some("run-1"));
        assert_eq!(execution.workflow_id, "wf-1");
        assert_eq!(execution.step_name, "review");
        assert_eq!(execution.step_type.as_deref(), Some("human_input"));
        assert_eq!(execution.status, ExecutionStatus::Completed);
        assert_eq!(execution.context.as_deref(), Some("ctx"));
        assert_eq!(execution.output.as_deref(), Some("output"));
        assert_eq!(execution.model_used.as_deref(), Some("claude-opus"));
        assert_eq!(execution.cost_usd, Some(0.05));
        assert_eq!(execution.duration_ms, Some(1500));
        assert!(execution.completed_at.is_some());
        let token_usage = execution.token_usage.expect("token_usage populated");
        assert_eq!(token_usage.input_tokens, 1000);
        assert_eq!(token_usage.output_tokens, 500);
        assert_eq!(execution.handoff.as_deref(), Some(r#"{"to":"next-task"}"#));
    }

    #[test]
    fn test_response_to_execution_in_progress() {
        let response = StepExecutionResponse {
            id: "exec-2".to_string(),
            task_id: "task-1".to_string(),
            task_run_id: None,
            workflow_id: "wf-1".to_string(),
            step_name: "review".to_string(),
            step_type: None,
            status: "in_progress".to_string(),
            context: None,
            config: None,
            output: None,
            transition_result: None,
            model: None,
            model_provider: None,
            input_tokens: None,
            output_tokens: None,
            session_input_tokens: None,
            session_cache_read_input_tokens: None,
            session_output_tokens: None,
            session_total_tokens: None,
            context_window_input_tokens: None,
            context_window_cache_read_input_tokens: None,
            context_window_total_tokens: None,
            cost: None,
            duration_ms: None,
            handoff: None,
            draft: None,
            inserted_at: None,
            updated_at: None,
        };

        let execution = SacrumExecutionService::response_to_execution(&response).unwrap();

        assert_eq!(execution.status, ExecutionStatus::InProgress);
        assert!(execution.completed_at.is_none());
        assert!(execution.token_usage.is_none());
        assert!(execution.handoff.is_none());
    }

    #[test]
    fn test_response_to_execution_uses_session_token_rollups() {
        let response = StepExecutionResponse {
            id: "exec-3".to_string(),
            task_id: "task-1".to_string(),
            task_run_id: None,
            workflow_id: "wf-1".to_string(),
            step_name: "implement".to_string(),
            step_type: None,
            status: "completed".to_string(),
            context: None,
            config: None,
            output: None,
            transition_result: None,
            model: None,
            model_provider: None,
            input_tokens: None,
            output_tokens: None,
            session_input_tokens: Some(1200),
            session_cache_read_input_tokens: Some(300),
            session_output_tokens: Some(200),
            session_total_tokens: Some(1700),
            context_window_input_tokens: None,
            context_window_cache_read_input_tokens: None,
            context_window_total_tokens: None,
            cost: None,
            duration_ms: None,
            handoff: None,
            draft: None,
            inserted_at: None,
            updated_at: None,
        };

        let execution = SacrumExecutionService::response_to_execution(&response).unwrap();

        let token_usage = execution.token_usage.expect("token_usage populated");
        assert_eq!(token_usage.input_tokens, 1200);
        assert_eq!(token_usage.output_tokens, 200);
        // Cache-read ("cache hit") tokens are carried through from the session
        // rollup rather than dropped.
        assert_eq!(token_usage.cache_read_input_tokens, Some(300));
    }

    #[test]
    fn test_response_to_execution_carries_cache_read_when_only_field() {
        // Even with no input/output, a present cache-read figure builds a
        // TokenUsage so the GUI can surface cache hits.
        let response = StepExecutionResponse {
            id: "exec-cache".to_string(),
            task_id: "task-1".to_string(),
            task_run_id: None,
            workflow_id: "wf-1".to_string(),
            step_name: "implement".to_string(),
            step_type: None,
            status: "completed".to_string(),
            context: None,
            config: None,
            output: None,
            transition_result: None,
            model: None,
            model_provider: None,
            input_tokens: None,
            output_tokens: None,
            session_input_tokens: None,
            session_cache_read_input_tokens: None,
            session_output_tokens: None,
            session_total_tokens: None,
            context_window_input_tokens: None,
            context_window_cache_read_input_tokens: Some(4096),
            context_window_total_tokens: None,
            cost: None,
            duration_ms: None,
            handoff: None,
            draft: None,
            inserted_at: None,
            updated_at: None,
        };

        let execution = SacrumExecutionService::response_to_execution(&response).unwrap();
        let token_usage = execution.token_usage.expect("token_usage populated");
        assert_eq!(token_usage.cache_read_input_tokens, Some(4096));
    }

    #[test]
    fn test_response_to_log_conversion() {
        let response = SessionLogResponse {
            id: "log-1".to_string(),
            step_execution_id: "exec-1".to_string(),
            content: "Log content".to_string(),
            format: Some("openai".to_string()),
            logical_key: Some("rate_limit:sess-1".to_string()),
            inserted_at: Some("2024-01-01T00:00:00Z".to_string()),
            updated_at: None,
        };

        let log = SacrumExecutionService::response_to_log(&response);

        assert_eq!(log.id, Some("log-1".to_string()));
        assert_eq!(log.step_execution_id, "exec-1");
        assert_eq!(log.content, "Log content");
        assert_eq!(log.format.as_deref(), Some("openai"));
        assert_eq!(log.logical_key.as_deref(), Some("rate_limit:sess-1"));
    }

    #[test]
    fn test_multiple_service_instances() {
        let client1 = create_test_client();
        let client2 = create_test_client();

        let _s1 = SacrumExecutionService::new(client1);
        let _s2 = SacrumExecutionService::new(client2);
    }

    #[test]
    fn test_execution_variables_maps_token_usage() {
        use vertebrae_core::models::TokenUsage;

        let execution = StepExecution::new("task-1", "wf-1", "review")
            .with_token_usage(TokenUsage::new(1000, 500))
            .with_model_used("claude-opus")
            .with_cost_usd(0.05)
            .with_duration_ms(1500);

        // Verify the fields that would be sent as variables
        assert_eq!(execution.step_name, "review");
        assert_eq!(execution.model_used.as_deref(), Some("claude-opus"));
        assert_eq!(execution.cost_usd, Some(0.05));
        assert_eq!(execution.duration_ms, Some(1500));
        assert!(execution.token_usage.is_some());
        let usage = execution.token_usage.unwrap();
        assert_eq!(usage.input_tokens, 1000);
        assert_eq!(usage.output_tokens, 500);
    }

    #[test]
    fn test_execution_without_token_usage() {
        let execution = StepExecution::new("task-1", "wf-1", "review");

        assert!(execution.token_usage.is_none());
        assert!(execution.model_used.is_none());
        assert!(execution.cost_usd.is_none());
        assert!(execution.duration_ms.is_none());
    }

    // =========================================================================
    // Wiremock integration tests for execution service GraphQL methods
    // =========================================================================

    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn create_wiremock_service(server_url: &str) -> SacrumExecutionService {
        let client = GraphqlClient::new(crate::config::SacrumConfig::new(
            server_url.to_string(),
            "test-token".to_string(),
            "test-proj".to_string(),
        ));
        SacrumExecutionService::new(client)
    }

    #[tokio::test]
    async fn execute_execution_read_preserves_resolved_config_and_json_output() {
        let server = MockServer::start().await;
        let context = json!({"task":{"id":"task1"},"execution":{"previous_output":{"name": "example", "quantity": 3, "unit_price": 12, "nested": [true, null, "quotes\"\n\\ {{ untouched }}"]}},"inputs":{},"steps":{},"workflow":{},"artifacts":{}});
        let config = json!({
            "version": 1,
            "script": "#{ name: execution.previous_output.name, total: execution.previous_output.quantity * execution.previous_output.unit_price }",
            "context": context,
            "output_schema": {"type": "object"}
        });
        let output = json!({"name": "example", "total": 36}).to_string();
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"step_execution": {
                    "id": "exec-transform", "task_id": "task-1", "task_run_id": "run-1",
                    "workflow_id": "wf-1", "step_name": "transform", "step_type": "execute",
                    "status": "completed", "config": config, "output": output, "context":{"audit":"separate"}
                }}
            })))
            .mount(&server)
            .await;
        let service = create_wiremock_service(&server.uri());
        let execution = service
            .get_execution("exec-transform")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(execution.step_type.as_deref(), Some("execute"));
        assert_eq!(execution.task_run_id.as_deref(), Some("run-1"));
        assert_eq!(execution.status, ExecutionStatus::Completed);
        assert_eq!(execution.execute().unwrap().context, Some(context));
        assert_eq!(
            execution.context.as_deref(),
            Some("{\"audit\":\"separate\"}")
        );
        assert_eq!(
            serde_json::to_value(execution.config.unwrap()).unwrap(),
            config
        );
        assert_eq!(execution.output, Some(output));
        assert_eq!(execution.model_provider, None);
        assert_eq!(execution.model_used, None);
        assert_eq!(execution.token_usage, None);
        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert!(
            body["query"]
                .as_str()
                .unwrap()
                .contains("... on ExecuteStepConfig { version script context output_schema }")
        );
    }

    #[tokio::test]
    async fn task_run_history_sends_one_project_page_request() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"project_run_history": {
                    "has_more": true,
                    "hidden_completed_count": 4,
                    "entries": [{
                        "task_run": {
                            "id": "run-1", "task_id": "task-1", "project_id": "proj-1",
                            "status": "executing",
                            "updated_at": "2026-11-15T06:00:00.123456Z"
                        },
                        "task": {
                            "id": "task-1", "title": "Ship", "level": "ticket",
                            "parent_id": "epic-1", "workflow_id": "wf-1",
                            "workflow_name": "Delivery", "completed_at": null
                        }
                    }]
                }}
            })))
            .mount(&server)
            .await;
        let client = GraphqlClient::new(crate::config::SacrumConfig::new(
            server.uri(),
            "test-token".to_string(),
            "11111111-1111-4111-8111-111111111111".to_string(),
        ));
        let service = SacrumExecutionService::new(client);
        let cursor_at = chrono::DateTime::parse_from_rfc3339("2026-11-15T05:00:00.5Z")
            .unwrap()
            .with_timezone(&chrono::Utc);

        let page = service
            .task_run_history(TaskRunHistoryQuery {
                after: Some(vertebrae_core::TaskRunHistoryCursor {
                    updated_at: cursor_at,
                    id: "22222222-2222-4222-8222-222222222222".to_string(),
                }),
                limit: Some(25),
                include_completed: true,
                search: Some("ship".to_string()),
            })
            .await
            .unwrap();

        assert!(page.has_more);
        assert_eq!(page.hidden_completed_count, 4);
        assert_eq!(page.entries[0].task_run.status, TaskRunStatus::Executing);
        assert_eq!(page.entries[0].task_run.user_id, None);
        assert_eq!(page.entries[0].task.level, Level::Ticket);
        assert_eq!(page.entries[0].task.parent_id.as_deref(), Some("epic-1"));
        assert_eq!(
            page.entries[0].task.workflow_name.as_deref(),
            Some("Delivery")
        );

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(
            body["variables"],
            json!({
                "project_id": "11111111-1111-4111-8111-111111111111",
                "include_completed": true,
                "after_updated_at": "2026-11-15T05:00:00.500000Z",
                "after_id": "22222222-2222-4222-8222-222222222222",
                "limit": 25,
                "search": "ship"
            })
        );
        // max_concurrency resolves per run in Sacrum; history never asks for it.
        assert!(!body["query"].as_str().unwrap().contains("max_concurrency"));
        // TaskRunHistoryRun does not expose user_id, unlike TaskRun.
        assert!(!body["query"].as_str().unwrap().contains("user_id"));
    }

    #[tokio::test]
    async fn task_run_history_omits_blank_search_and_rejects_bad_limits() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"project_run_history": {
                    "has_more": false, "hidden_completed_count": 0, "entries": []
                }}
            })))
            .mount(&server)
            .await;
        let client = GraphqlClient::new(crate::config::SacrumConfig::new(
            server.uri(),
            "test-token".to_string(),
            "11111111-1111-4111-8111-111111111111".to_string(),
        ));
        let service = SacrumExecutionService::new(client);

        service
            .task_run_history(TaskRunHistoryQuery {
                search: Some("  ".to_string()),
                ..Default::default()
            })
            .await
            .unwrap();
        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(
            body["variables"],
            json!({
                "project_id": "11111111-1111-4111-8111-111111111111",
                "include_completed": false
            })
        );

        for limit in [0, TASK_RUN_HISTORY_PAGE_MAX + 1] {
            let error = service
                .task_run_history(TaskRunHistoryQuery {
                    limit: Some(limit),
                    ..Default::default()
                })
                .await
                .unwrap_err();
            assert!(matches!(error, ServiceError::InvalidInput(_)));
        }
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn test_get_execution_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "step_execution": {
                        "id": "exec-1",
                        "task_id": "task-1",
                        "workflow_id": "wf-1",
                        "step_name": "review",
                        "status": "completed",
                        "context": "ctx",
                        "step_type": "llm_inference",
                        "config": {"version": 1, "prompt": "rendered prompt"},
                        "output": "result",
                        "transition_result": "advance",
                        "model": "claude-opus",
                        "model_provider": null,
                        "input_tokens": 1000,
                        "output_tokens": 500,
                        "cost": 0.05,
                        "duration_ms": 1500,
                        "inserted_at": "2024-01-01T00:00:00Z",
                        "updated_at": "2024-01-01T00:01:00Z"
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.get_execution("exec-1").await.unwrap();

        let exec = result.unwrap();
        assert_eq!(exec.id, Some("exec-1".to_string()));
        assert_eq!(exec.task_id, "task-1");
        assert_eq!(exec.status, ExecutionStatus::Completed);
        assert_eq!(exec.model_used.as_deref(), Some("claude-opus"));
        assert_eq!(exec.prompt(), Some("rendered prompt"));
    }

    #[test]
    fn test_response_to_execution_decodes_rendered_human_input_config() {
        let response: StepExecutionResponse = serde_json::from_value(json!({
            "id": "exec-gate",
            "task_id": "task-1",
            "workflow_id": "wf-1",
            "step_name": "approve",
            "step_type": "human_input",
            "status": "waiting",
            "config": {
                "version": 2,
                "role": "Review as a release manager",
                "question": "Approve Ship parser?",
                "artifact": "approval",
                "output_schema": {"type": "object", "required": ["approved"]},
                "draftable": true
            },
            "draft": {
                "execution_id": "exec-gate",
                "values": {"approved": "yes"},
                "missing": [],
                "invalid": [{"path": "/approved", "message": "Type mismatch."}],
                "complete": false,
                "updated_at": "2026-10-19T17:15:58.123456Z"
            }
        }))
        .unwrap();

        let execution = SacrumExecutionService::response_to_execution(&response).unwrap();
        assert_eq!(
            execution.config,
            Some(StepConfig::HumanInput(vertebrae_core::HumanInputConfig {
                version: 2,
                role: Some("Review as a release manager".to_string()),
                question: Some("Approve Ship parser?".to_string()),
                artifact: Some("approval".to_string()),
                output_schema: Some(json!({"type": "object", "required": ["approved"]})),
                draftable: true,
            }))
        );
        let draft = execution.draft.expect("draftable gates carry their draft");
        assert_eq!(draft.values["approved"], json!("yes"));
        assert_eq!(draft.invalid[0].path, "/approved");
        assert!(!draft.complete);
        assert!(draft.updated_at.is_some());
        // Sacrum computes draftable; a read config reused as a definition
        // must not send it back.
        let definition = serde_json::to_value(execution.config.unwrap()).unwrap();
        assert!(definition.get("draftable").is_none());
    }

    #[tokio::test]
    async fn draft_operations_send_the_execution_and_string_encoded_values() {
        let server = MockServer::start().await;
        let draft = json!({
            "execution_id": "11111111-1111-4111-8111-111111111111",
            "values": {"approved": true},
            "missing": ["reason"],
            "invalid": [],
            "complete": false,
            "updated_at": "2026-10-19T17:15:58Z"
        });
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "set_human_input_draft": draft,
                    "human_input_draft": draft,
                    "submit_human_input_draft": draft
                }
            })))
            .mount(&server)
            .await;
        let service = create_wiremock_service(&server.uri());
        let execution_id = "11111111-1111-4111-8111-111111111111";

        let mut values = serde_json::Map::new();
        values.insert("approved".to_string(), json!(true));
        values.insert("reason".to_string(), serde_json::Value::Null);
        let set = service
            .set_human_input_draft(execution_id, values)
            .await
            .unwrap();
        assert_eq!(set.missing, vec!["reason".to_string()]);
        service.human_input_draft(execution_id).await.unwrap();
        service
            .submit_human_input_draft(execution_id)
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        let bodies: Vec<serde_json::Value> = requests
            .iter()
            .map(|request| serde_json::from_slice(&request.body).unwrap())
            .collect();
        assert!(
            bodies[0]["query"]
                .as_str()
                .unwrap()
                .contains("set_human_input_draft(execution_id: $execution_id, values: $values)")
        );
        assert_eq!(bodies[0]["variables"]["execution_id"], json!(execution_id));
        let sent: serde_json::Value =
            serde_json::from_str(bodies[0]["variables"]["values"].as_str().unwrap()).unwrap();
        assert_eq!(sent, json!({"approved": true, "reason": null}));
        assert!(
            bodies[1]["query"]
                .as_str()
                .unwrap()
                .contains("human_input_draft(execution_id")
        );
        assert!(
            bodies[2]["query"]
                .as_str()
                .unwrap()
                .contains("submit_human_input_draft(execution_id")
        );
    }

    #[test]
    fn test_response_to_execution_decodes_structured_inference_config() {
        let response: StepExecutionResponse = serde_json::from_value(json!({
            "id": "exec-si",
            "task_id": "task-1",
            "workflow_id": "wf-1",
            "step_name": "classify",
            "step_type": "structured_inference",
            "status": "completed",
            "config": {
                "version": 1,
                "provider": "typesafe",
                "model": "jev",
                "state": {"title": "Resolved"},
                "questions": {"ok": {"type": "noul", "instructions": "ok?", "criteria": {"true": "yes", "false": "no"}}}
            }
        }))
        .unwrap();

        let execution = SacrumExecutionService::response_to_execution(&response).unwrap();
        let config = execution
            .config
            .as_ref()
            .and_then(StepConfig::structured_inference)
            .expect("structured_inference config");
        assert_eq!(config.state, Some(json!({"title": "Resolved"})));
        assert_eq!(execution.prompt(), None);

        let malformed: StepExecutionResponse = serde_json::from_value(json!({
            "id": "exec-bad",
            "task_id": "task-1",
            "workflow_id": "wf-1",
            "step_name": "classify",
            "step_type": "structured_inference",
            "status": "completed",
            "config": {"provider": 7}
        }))
        .unwrap();
        let error = SacrumExecutionService::response_to_execution(&malformed).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Invalid structured_inference config for step execution exec-bad"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn test_run_workflow_serializes_concurrency_and_maps_response() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "run_workflow": {
                        "id": "run-1",
                        "task_id": "task-1",
                        "project_id": "project-1",
                        "user_id": "user-1",
                        "max_concurrency": 3,
                        "status": "queued"
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let run = service.run_workflow("task-1", Some(3)).await.unwrap();
        assert_eq!(run.max_concurrency, Some(3));

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let request: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(request["variables"]["task_id"], "task-1");
        assert_eq!(request["variables"]["max_concurrency"], 3);
        assert!(
            request["query"]
                .as_str()
                .unwrap()
                .contains("max_concurrency")
        );

        let _run = service.run_workflow("task-1", None).await.unwrap();
        let requests = server.received_requests().await.unwrap();
        let omitted_request: serde_json::Value = serde_json::from_slice(&requests[1].body).unwrap();
        assert!(omitted_request["variables"]["max_concurrency"].is_null());
    }

    #[tokio::test]
    async fn test_list_executions_for_task() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "step_executions": [
                        {
                            "id": "exec-1",
                            "task_id": "task-1",
                            "workflow_id": "wf-1",
                            "step_name": "backlog",
                            "status": "completed",
                            "inserted_at": "2024-01-01T00:00:00Z",
                            "updated_at": "2024-01-01T00:01:00Z"
                        },
                        {
                            "id": "exec-2",
                            "task_id": "task-1",
                            "workflow_id": "wf-1",
                            "step_name": "review",
                            "status": "in_progress",
                            "inserted_at": "2024-01-01T01:00:00Z",
                            "updated_at": "2024-01-01T01:00:00Z"
                        }
                    ]
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.list_executions_for_task("task-1").await.unwrap();

        assert_eq!(result.len(), 2);
        assert_eq!(result[0].step_name, "backlog");
        assert_eq!(result[1].step_name, "review");
    }

    #[tokio::test]
    async fn test_update_execution_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "update_step_execution": {
                        "id": "exec-1"
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .update_execution(
                "exec-1",
                Some("updated output".to_string()),
                Some("advance".to_string()),
            )
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_update_execution_partial() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "update_step_execution": {
                        "id": "exec-2"
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .update_execution("exec-2", Some("just output".to_string()), None)
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_update_execution_graphql_error() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": null,
                "errors": [{"message": "not_found"}]
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.update_execution("nonexistent", None, None).await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_add_log_returns_id() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "create_session_log": {
                        "id": "log-new"
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let log = SessionLog::new("exec-1", "Step completed successfully");
        let result = service.add_log(log).await.unwrap();

        assert_eq!(result, "log-new");
    }

    #[tokio::test]
    async fn test_add_log_sends_logical_key_for_ephemeral_log() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "create_session_log": {
                        "id": "log-ephemeral"
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let log = SessionLog::new(
            "exec-1",
            r#"{"type":"system","subtype":"thinking_tokens","session_id":"sess-1"}"#,
        )
        .with_format("anthropic")
        .with_logical_key("thinking:sess-1");

        let result = service.add_log(log).await.unwrap();

        assert_eq!(result, "log-ephemeral");
        let variables = captured_variables(&server).await;
        assert_eq!(variables["step_execution_id"], "exec-1");
        assert_eq!(variables["format"], "anthropic");
        assert_eq!(variables["logicalKey"], "thinking:sess-1");
    }

    #[tokio::test]
    async fn test_add_log_sends_null_logical_key_for_durable_log() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "create_session_log": {
                        "id": "log-durable"
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let log = SessionLog::new("exec-1", r#"{"type":"assistant","message":{}}"#)
            .with_format("anthropic");

        let result = service.add_log(log).await.unwrap();

        assert_eq!(result, "log-durable");
        let variables = captured_variables(&server).await;
        assert_eq!(variables["step_execution_id"], "exec-1");
        assert_eq!(variables["format"], "anthropic");
        assert!(
            variables["logicalKey"].is_null(),
            "durable logs should send null logicalKey, got: {variables:?}"
        );
    }

    #[tokio::test]
    async fn test_add_log_graphql_error() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": null,
                "errors": [{"message": "not_found"}]
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let log = SessionLog::new("bad-exec", "This should fail");
        let result = service.add_log(log).await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_list_logs_for_execution() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "session_logs": [
                        {
                            "id": "log-1",
                            "step_execution_id": "exec-1",
                            "content": "First log entry",
                            "inserted_at": "2024-01-01T00:00:00Z",
                            "updated_at": "2024-01-01T00:00:00Z"
                        },
                        {
                            "id": "log-2",
                            "step_execution_id": "exec-1",
                            "content": "Second log entry",
                            "inserted_at": "2024-01-01T00:01:00Z",
                            "updated_at": "2024-01-01T00:01:00Z"
                        }
                    ]
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.list_logs_for_execution("exec-1").await.unwrap();

        assert_eq!(result.len(), 2);
        assert_eq!(result[0].content, "First log entry");
        assert_eq!(result[1].content, "Second log entry");
    }

    #[tokio::test]
    async fn test_get_latest_execution_for_task() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "step_executions": [
                        {
                            "id": "exec-1",
                            "task_id": "task-1",
                            "workflow_id": "wf-1",
                            "step_name": "backlog",
                            "status": "completed",
                            "inserted_at": "2024-01-01T00:00:00Z",
                            "updated_at": "2024-01-01T00:01:00Z"
                        },
                        {
                            "id": "exec-2",
                            "task_id": "task-1",
                            "workflow_id": "wf-1",
                            "step_name": "review",
                            "status": "in_progress",
                            "inserted_at": "2024-01-01T01:00:00Z",
                            "updated_at": "2024-01-01T01:00:00Z"
                        }
                    ]
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .get_latest_execution_for_task("task-1")
            .await
            .unwrap();

        let exec = result.unwrap();
        assert_eq!(exec.id, Some("exec-2".to_string()));
        assert_eq!(exec.step_name, "review");
    }

    #[tokio::test]
    async fn test_get_latest_execution_for_task_empty() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "step_executions": []
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .get_latest_execution_for_task("task-1")
            .await
            .unwrap();

        assert!(result.is_none());
    }

    // =========================================================================
    // update_execution_status tests
    // =========================================================================

    #[tokio::test]
    async fn test_update_execution_status_to_running() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "update_step_execution": {
                        "id": "exec-1", "status":"in_progress"
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let params = vertebrae_core::execution_service::UpdateExecutionStatusParams::new(
            ExecutionStatus::InProgress,
        );
        let result = service.update_execution_status("exec-1", params).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_update_execution_status_to_completed() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "update_step_execution": {
                        "id": "exec-2", "status":"completed"
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let params = vertebrae_core::execution_service::UpdateExecutionStatusParams::new(
            ExecutionStatus::Completed,
        );
        let result = service.update_execution_status("exec-2", params).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_update_execution_status_to_failed_with_output() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "update_step_execution": {
                        "id": "exec-3", "status":"failed"
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let params = vertebrae_core::execution_service::UpdateExecutionStatusParams::new(
            ExecutionStatus::Failed,
        )
        .with_output("Process exited with code 1");
        let result = service.update_execution_status("exec-3", params).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn terminal_acknowledgment_requires_the_attempt_id_and_durable_disposition() {
        for (ack, accepted) in [
            (json!({"id":"attempt","status":"completed"}), true),
            // Structured output may fail server validation.
            (json!({"id":"attempt","status":"failed"}), true),
            (json!({"id":"other","status":"completed"}), false),
            (json!({"id":"attempt","status":"in_progress"}), false),
            (json!({"id":"attempt"}), false),
            (serde_json::Value::Null, false),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!({"data":{"update_step_execution":ack}})),
                )
                .mount(&server)
                .await;
            let params = vertebrae_core::execution_service::UpdateExecutionStatusParams::new(
                ExecutionStatus::Completed,
            );
            assert_eq!(
                create_wiremock_service(&server.uri())
                    .update_execution_status("attempt", params)
                    .await
                    .is_ok(),
                accepted,
                "{ack}"
            );
        }
    }

    #[tokio::test]
    async fn test_update_execution_status_graphql_error() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": null,
                "errors": [{"message": "not_found"}]
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let params = vertebrae_core::execution_service::UpdateExecutionStatusParams::new(
            ExecutionStatus::Completed,
        );
        let result = service.update_execution_status("nonexistent", params).await;
        assert!(result.is_err());
    }

    /// Capture the JSON body sent to the mock server for the most recent
    /// request. Returns the parsed `variables` object so individual fields
    /// can be asserted directly.
    async fn captured_variables(server: &MockServer) -> serde_json::Value {
        let received = server
            .received_requests()
            .await
            .expect("received_requests must be enabled");
        assert_eq!(
            received.len(),
            1,
            "expected exactly one GraphQL request, got {}",
            received.len()
        );
        let body: serde_json::Value =
            serde_json::from_slice(&received[0].body).expect("body must be valid JSON");
        body.get("variables")
            .cloned()
            .expect("graphql request must include `variables`")
    }

    #[tokio::test]
    async fn update_execution_status_forwards_model_and_provider_when_set() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "update_step_execution": { "id": "exec-meta", "status":"in_progress" } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let params = vertebrae_core::execution_service::UpdateExecutionStatusParams::new(
            ExecutionStatus::InProgress,
        )
        .with_model("claude-sonnet-4-5")
        .with_model_provider("openrouter")
        .with_harness("claude")
        .with_native_session_id("native-1");

        service
            .update_execution_status("exec-meta", params)
            .await
            .expect("mutation should succeed");

        let variables = captured_variables(&server).await;
        assert_eq!(variables["id"], "exec-meta");
        assert_eq!(variables["status"], "in_progress");
        assert_eq!(variables["model"], "claude-sonnet-4-5");
        assert_eq!(variables["model_provider"], "openrouter");
        assert_eq!(variables["harness"], "claude");
        assert_eq!(variables["native_session_id"], "native-1");
    }

    #[tokio::test]
    async fn update_execution_status_omits_model_metadata_when_unset() {
        // Absent metadata must omit the GraphQL keys entirely, not send `null`.
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "update_step_execution": { "id": "exec-bare", "status":"in_progress" } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let params = vertebrae_core::execution_service::UpdateExecutionStatusParams::new(
            ExecutionStatus::InProgress,
        );

        service
            .update_execution_status("exec-bare", params)
            .await
            .expect("mutation should succeed");

        let variables = captured_variables(&server).await;
        assert!(
            variables.get("model").is_none(),
            "model must be omitted when not set, got: {variables:?}"
        );
        assert!(
            variables.get("model_provider").is_none(),
            "model_provider must be omitted when not set, got: {variables:?}"
        );
        assert!(
            variables.get("native_session_id").is_none(),
            "native_session_id must be omitted when not set, got: {variables:?}"
        );
        assert!(
            variables.get("harness").is_none(),
            "harness must be omitted when not set, got: {variables:?}"
        );
    }

    #[tokio::test]
    async fn update_execution_status_completion_preserves_claude_metrics_alongside_metadata() {
        // Adding model/model_provider must not displace token/cost/duration.
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "update_step_execution": { "id": "exec-claude", "status":"completed" } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let params = vertebrae_core::execution_service::UpdateExecutionStatusParams::new(
            ExecutionStatus::Completed,
        )
        .with_input_tokens(1500)
        .with_output_tokens(800)
        .with_cost("0.0123")
        .with_duration_ms(4321)
        .with_output("done")
        .with_model("claude-sonnet-4-5")
        .with_model_provider("anthropic");

        service
            .update_execution_status("exec-claude", params)
            .await
            .expect("mutation should succeed");

        let variables = captured_variables(&server).await;
        assert_eq!(variables["status"], "completed");
        assert_eq!(variables["output"], "done");
        assert_eq!(variables["input_tokens"], 1500);
        assert_eq!(variables["output_tokens"], 800);
        assert_eq!(variables["cost"], "0.0123");
        assert_eq!(variables["duration_ms"], 4321);
        assert_eq!(variables["model"], "claude-sonnet-4-5");
        assert_eq!(variables["model_provider"], "anthropic");
    }

    // =========================================================================
    // orchestrate_task tests
    // =========================================================================

    #[tokio::test]
    async fn test_orchestrate_task_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "orchestrate_task": {
                        "id": "task-1"
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.orchestrate_task("task-1").await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_orchestrate_task_no_workflow_error() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": null,
                "errors": [{"message": "Task has no workflow assigned"}]
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.orchestrate_task("task-no-wf").await;

        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("no workflow assigned"),
            "Expected error about no workflow, got: {}",
            err_msg
        );
    }

    #[tokio::test]
    async fn test_orchestrate_task_already_completed_error() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": null,
                "errors": [{"message": "Cannot orchestrate a completed task"}]
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.orchestrate_task("task-done").await;

        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("completed task"),
            "Expected error about completed task, got: {}",
            err_msg
        );
    }

    #[tokio::test]
    async fn test_stop_orchestrator_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "stop_orchestrator": {
                        "id": "task-running"
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.stop_orchestrator("task-running").await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_stop_orchestrator_task_not_found_error() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": null,
                "errors": [{"message": "Task not found"}]
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.stop_orchestrator("missing-task").await;

        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("not found"),
            "Expected error about not found, got: {}",
            err_msg
        );
    }

    #[tokio::test]
    async fn test_orchestrate_task_already_running_error() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": null,
                "errors": [{"message": "Orchestration is already running for this task"}]
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.orchestrate_task("task-running").await;

        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("already running"),
            "Expected error about already running, got: {}",
            err_msg
        );
    }
}
