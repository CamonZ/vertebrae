use serde_json::{Value, json};
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::execution_service::{
    StopRunTarget, TASK_RUN_HISTORY_PAGE_MAX, TaskRunHistoryPage, TaskRunHistoryQuery,
    UpdateExecutionStatusParams,
};
use vertebrae_core::models::{
    ExecutionStatus, HumanInputDraft, SessionLog, StepExecution, TaskRun, TaskRunTrace,
};
use vertebrae_core::{SessionLogId, StepExecutionId, TaskId, TaskRunId};

use crate::client::{GraphqlClient, IdOnly, Vars};
use crate::queries::executions::{
    ACTIVE_RUN, CREATE_LOG, EXECUTION_FIELDS, GET_EXECUTION, HUMAN_INPUT_DRAFT, LIST_EXECUTIONS,
    LIST_LOGS, ORCHESTRATE_TASK, RUN_WORKFLOW, SESSION_LOG_FIELDS, SET_HUMAN_INPUT_DRAFT,
    STOP_ORCHESTRATOR, STOP_RUN, SUBMIT_HUMAN_INPUT_DRAFT, TASK_RUN, TASK_RUN_FIELDS,
    TASK_RUN_HISTORY, TASK_RUN_TRACE, TASK_RUN_TRACE_FIELDS, TASK_RUNS, UPDATE_EXECUTION,
};

impl GraphqlClient {
    pub async fn get_execution(&self, id: StepExecutionId) -> ServiceResult<Option<StepExecution>> {
        in_memory!(self, get_execution(id));

        let execution: StepExecution = self
            .execute_with_fragments(
                GET_EXECUTION,
                &[EXECUTION_FIELDS],
                json!({ "id": id }),
                "step_execution",
            )
            .await?;

        Ok(Some(execution))
    }

    pub async fn list_executions_for_task(
        &self,
        task_id: TaskId,
    ) -> ServiceResult<Vec<StepExecution>> {
        in_memory!(self, list_executions_for_task(task_id));

        Ok(self
            .execute_with_fragments(
                LIST_EXECUTIONS,
                &[EXECUTION_FIELDS],
                json!({ "task_id": task_id }),
                "step_executions",
            )
            .await?)
    }

    pub async fn update_execution_status(
        &self,
        execution_id: StepExecutionId,
        params: UpdateExecutionStatusParams,
    ) -> ServiceResult<()> {
        in_memory!(self, update_execution_status(execution_id, params));

        let variables = Vars::new()
            .set("id", execution_id)
            .set("status", params.status.as_str())
            .opt("output", params.output.as_ref())
            .opt("input_tokens", params.input_tokens)
            .opt("output_tokens", params.output_tokens)
            .opt("cost", params.cost)
            .opt("duration_ms", params.duration_ms)
            .opt("model", params.model.as_ref())
            .opt("model_provider", params.model_provider.as_ref())
            .opt("harness", params.harness.as_ref())
            .opt("native_session_id", params.native_session_id.as_ref())
            .into_value();

        #[derive(serde::Deserialize)]
        struct StatusAcknowledgment {
            id: StepExecutionId,
            status: ExecutionStatus,
        }

        let ack: StatusAcknowledgment = self
            .execute(UPDATE_EXECUTION, variables, "update_step_execution")
            .await?;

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

    pub async fn add_log(&self, log: SessionLog) -> ServiceResult<SessionLogId> {
        in_memory!(self, add_log(log));

        let variables = json!({
            "step_execution_id": log.step_execution_id,
            "content": log.content,
            "format": log.format,
            "logicalKey": log.logical_key,
        });

        Ok(self
            .execute_id(CREATE_LOG, variables, "create_session_log")
            .await?)
    }

    pub async fn list_logs_for_execution(
        &self,
        execution_id: StepExecutionId,
    ) -> ServiceResult<Vec<SessionLog>> {
        in_memory!(self, list_logs_for_execution(execution_id));

        Ok(self
            .execute(
                LIST_LOGS,
                json!({ "step_execution_id": execution_id }),
                "session_logs",
            )
            .await?)
    }

    pub async fn orchestrate_task(&self, task_id: TaskId) -> ServiceResult<()> {
        in_memory!(self, orchestrate_task(task_id));

        let _: IdOnly = self
            .execute(
                ORCHESTRATE_TASK,
                json!({ "task_id": task_id }),
                "orchestrate_task",
            )
            .await?;

        Ok(())
    }

    pub async fn stop_orchestrator(&self, task_id: TaskId) -> ServiceResult<()> {
        in_memory!(self, stop_orchestrator(task_id));

        let _: IdOnly = self
            .execute(
                STOP_ORCHESTRATOR,
                json!({ "task_id": task_id }),
                "stop_orchestrator",
            )
            .await?;

        Ok(())
    }

    pub async fn active_run(&self, task_id: TaskId) -> ServiceResult<Option<TaskRun>> {
        in_memory!(self, active_run(task_id));

        Ok(self
            .execute_with_fragments(
                ACTIVE_RUN,
                &[TASK_RUN_FIELDS],
                json!({ "task_id": task_id }),
                "active_run",
            )
            .await?)
    }

    pub async fn task_runs(&self, task_id: TaskId) -> ServiceResult<Vec<TaskRun>> {
        in_memory!(self, task_runs(task_id));

        Ok(self
            .execute_with_fragments(
                TASK_RUNS,
                &[TASK_RUN_FIELDS],
                json!({ "task_id": task_id }),
                "task_runs",
            )
            .await?)
    }

    pub async fn task_run_history(
        &self,
        query: TaskRunHistoryQuery,
    ) -> ServiceResult<TaskRunHistoryPage> {
        in_memory!(self, task_run_history(query));

        if let Some(limit) = query.limit
            && !(1..=TASK_RUN_HISTORY_PAGE_MAX).contains(&limit)
        {
            return Err(ServiceError::InvalidInput(format!(
                "run history page limit must be between 1 and {TASK_RUN_HISTORY_PAGE_MAX}, got {limit}"
            )));
        }

        let mut vars = Vars::new()
            .set("project_id", self.active_project_id()?)
            .set("include_completed", query.include_completed)
            .opt("limit", query.limit)
            .opt("search", query.search.filter(|s| !s.trim().is_empty()));

        if let Some(cursor) = query.after {
            vars = vars
                .set(
                    "after_updated_at",
                    cursor
                        .updated_at
                        .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
                )
                .set("after_id", cursor.id);
        }

        Ok(self
            .execute(TASK_RUN_HISTORY, vars.into_value(), "project_run_history")
            .await?)
    }

    pub async fn task_run(&self, task_run_id: TaskRunId) -> ServiceResult<Option<TaskRun>> {
        in_memory!(self, task_run(task_run_id));

        Ok(self
            .execute_with_fragments(
                TASK_RUN,
                &[TASK_RUN_FIELDS],
                json!({ "id": task_run_id }),
                "task_run",
            )
            .await?)
    }

    pub async fn task_run_trace(&self, root_task_run_id: TaskRunId) -> ServiceResult<TaskRunTrace> {
        in_memory!(self, task_run_trace(root_task_run_id));

        Ok(self
            .execute_with_fragments(
                TASK_RUN_TRACE,
                &[
                    TASK_RUN_FIELDS,
                    EXECUTION_FIELDS,
                    SESSION_LOG_FIELDS,
                    TASK_RUN_TRACE_FIELDS,
                ],
                json!({ "root_task_run_id": root_task_run_id }),
                "task_run_trace",
            )
            .await?)
    }

    pub async fn run_workflow(
        &self,
        task_id: TaskId,
        max_concurrency: Option<i32>,
    ) -> ServiceResult<TaskRun> {
        in_memory!(self, run_workflow(task_id, max_concurrency));

        Ok(self
            .execute_with_fragments(
                RUN_WORKFLOW,
                &[TASK_RUN_FIELDS],
                json!({
                    "task_id": task_id,
                    "max_concurrency": max_concurrency,
                }),
                "run_workflow",
            )
            .await?)
    }

    pub async fn stop_run(&self, target: StopRunTarget) -> ServiceResult<Option<TaskRun>> {
        in_memory!(self, stop_run(target));

        let variables = match target {
            StopRunTarget::TaskId(task_id) => json!({ "task_id": task_id }),
            StopRunTarget::TaskRunId(task_run_id) => json!({ "task_run_id": task_run_id }),
        };

        Ok(self
            .execute_with_fragments(STOP_RUN, &[TASK_RUN_FIELDS], variables, "stop_run")
            .await?)
    }

    pub async fn human_input_draft(
        &self,
        execution_id: StepExecutionId,
    ) -> ServiceResult<HumanInputDraft> {
        in_memory!(self, human_input_draft(execution_id));

        Ok(self
            .execute(
                HUMAN_INPUT_DRAFT,
                json!({ "execution_id": execution_id }),
                "human_input_draft",
            )
            .await?)
    }

    pub async fn set_human_input_draft(
        &self,
        execution_id: StepExecutionId,
        values: serde_json::Map<String, Value>,
    ) -> ServiceResult<HumanInputDraft> {
        in_memory!(self, set_human_input_draft(execution_id, values));

        let encoded = Self::json_variable(&values, "draft values")?;

        Ok(self
            .execute(
                SET_HUMAN_INPUT_DRAFT,
                json!({ "execution_id": execution_id, "values": encoded }),
                "set_human_input_draft",
            )
            .await?)
    }

    pub async fn submit_human_input_draft(
        &self,
        execution_id: StepExecutionId,
    ) -> ServiceResult<HumanInputDraft> {
        in_memory!(self, submit_human_input_draft(execution_id));

        Ok(self
            .execute(
                SUBMIT_HUMAN_INPUT_DRAFT,
                json!({ "execution_id": execution_id }),
                "submit_human_input_draft",
            )
            .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_harness::{MockGql, execution_json, task_run_json};
    use vertebrae_core::execution_service::TaskRunHistoryCursor;
    use vertebrae_core::models::{StepConfig, TaskRunStatus};
    use vertebrae_core::{Id, fixture_id as fid};

    #[test]
    fn execution_and_session_log_decoding_preserves_tokens_config_and_microseconds() {
        let mut payload = execution_json("exec-1", "task-1", "wf-1", "completed");
        payload["task_run_id"] = json!(fid("run-1"));
        payload["step_type"] = json!("human_input");
        payload["model"] = json!("claude-opus");
        payload["input_tokens"] = json!(1000);
        payload["output_tokens"] = json!(500);
        payload["cost"] = json!(0.05);
        payload["duration_ms"] = json!(1500);
        payload["handoff"] = json!({"to": "next"});

        let exec: StepExecution = serde_json::from_value(payload).unwrap();
        assert_eq!(exec.status, ExecutionStatus::Completed);
        assert_eq!(exec.token_usage.as_ref().unwrap().input_tokens, 1000);
        assert_eq!(exec.handoff.as_deref(), Some(r#"{"to":"next"}"#));

        let rollup: StepExecution = serde_json::from_value(json!({
            "id": fid("exec-2"),
            "inserted_at": "2024-01-01T00:00:00Z",
            "task_id": fid("task-1"),
            "workflow_id": fid("wf-1"),
            "step_name": "implement",
            "status": "completed",
            "context_window_cache_read_input_tokens": 4096,
        }))
        .unwrap();
        assert_eq!(
            rollup.token_usage.unwrap().cache_read_input_tokens,
            Some(4096)
        );

        let structured: StepExecution = serde_json::from_value(json!({
            "id": fid("exec-3"),
            "inserted_at": "2024-01-01T00:00:00Z",
            "task_id": fid("task-1"),
            "workflow_id": fid("wf-1"),
            "step_name": "classify",
            "step_type": "structured_inference",
            "status": "completed",
            "config": { "version": 1, "prompt": "Classify", "output_schema": { "type": "object" } },
        }))
        .unwrap();
        assert!(matches!(
            structured.config,
            Some(StepConfig::StructuredInference(_))
        ));

        let log: SessionLog = serde_json::from_value(json!({
            "id": fid("log-1"),
            "step_execution_id": fid("exec-1"),
            "content": "{}",
            "format": "harness",
            "logical_key": "rate_limit:sess-1",
            "item_started_at": "2026-12-13T10:00:01.000001Z",
            "inserted_at": "2026-12-13T10:00:05Z",
        }))
        .unwrap();
        assert_eq!(log.logical_key.as_deref(), Some("rate_limit:sess-1"));
        assert_eq!(log.item_started_at.unwrap().timestamp_subsec_micros(), 1);
    }

    #[tokio::test]
    async fn execution_read_log_and_orchestration_round_trips() {
        let gql = MockGql::start().await;
        let exec_id: StepExecutionId = Id::fixture("exec-1");
        let task_id: TaskId = Id::fixture("task-1");
        let run_id: TaskRunId = Id::fixture("run-1");

        gql.mock_ok_table(&[
            ("GetExecution", "step_execution", execution_json("exec-1", "task-1", "wf-1", "completed")),
            ("ListExecutions", "step_executions", json!([execution_json("exec-1", "task-1", "wf-1", "completed")])),
            ("CreateLog", "create_session_log", json!({ "id": fid("log-1") })),
            ("ListLogs", "session_logs", json!([{ "id": fid("log-1"), "step_execution_id": fid("exec-1"), "content": "hello", "format": "text", "inserted_at": "2024-01-01T00:00:00Z" }])),
            ("OrchestrateTask", "orchestrate_task", json!({ "id": fid("task-1") })),
            ("StopOrchestrator", "stop_orchestrator", json!({ "id": fid("task-1") })),
            ("RunWorkflow", "run_workflow", task_run_json("run-1", "task-1", "wf-1", "executing")),
            ("StopRun", "stop_run", task_run_json("run-1", "task-1", "wf-1", "stopped")),
        ])
        .await;

        assert!(gql.client().get_execution(exec_id).await.unwrap().is_some());
        assert_eq!(
            gql.client()
                .list_executions_for_task(task_id)
                .await
                .unwrap()
                .len(),
            1
        );

        let log = SessionLog {
            id: None,
            step_execution_id: exec_id,
            content: "hello".into(),
            format: Some("text".into()),
            logical_key: Some("k".into()),
            item_started_at: None,
            created_at: chrono::Utc::now(),
        };
        assert_eq!(
            gql.client().add_log(log).await.unwrap(),
            Id::fixture("log-1")
        );
        assert_eq!(
            gql.client()
                .list_logs_for_execution(exec_id)
                .await
                .unwrap()
                .len(),
            1
        );

        gql.client().orchestrate_task(task_id).await.unwrap();
        gql.client().stop_orchestrator(task_id).await.unwrap();

        let run = gql.client().run_workflow(task_id, Some(4)).await.unwrap();
        assert_eq!(run.status, TaskRunStatus::Executing);

        let stopped = gql
            .client()
            .stop_run(StopRunTarget::TaskRunId(run_id))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stopped.status, TaskRunStatus::Stopped);
    }

    #[tokio::test]
    async fn update_execution_status_validates_ack_and_forwards_optional_fields() {
        let gql = MockGql::start().await;
        let exec_id: StepExecutionId = Id::fixture("exec-1");

        let cases = [
            (ExecutionStatus::InProgress, "in_progress", true),
            (ExecutionStatus::Completed, "completed", true),
            (ExecutionStatus::Completed, "failed", true),
            (ExecutionStatus::InProgress, "failed", false),
            (ExecutionStatus::Failed, "completed", false),
        ];

        for (requested, ack_status, expect_ok) in cases {
            let server = MockGql::start().await;
            server
                .mock_ok(
                    "UpdateExecution",
                    "update_step_execution",
                    json!({ "id": fid("exec-1"), "status": ack_status }),
                )
                .await;

            let mut params = UpdateExecutionStatusParams::new(requested);
            params.model = Some("claude-opus".into());
            params.model_provider = Some("anthropic".into());
            let result = server
                .client()
                .update_execution_status(exec_id, params)
                .await;
            assert_eq!(result.is_ok(), expect_ok);

            let vars = &server.requests().await[0]["variables"];
            assert_eq!(vars["model"], json!("claude-opus"));
            assert_eq!(vars["model_provider"], json!("anthropic"));
            assert!(vars.get("output").is_none());
        }

        gql.mock_ok(
            "UpdateExecution",
            "update_step_execution",
            json!({ "id": fid("other-exec"), "status": "completed" }),
        )
        .await;
        assert!(
            gql.client()
                .update_execution_status(
                    exec_id,
                    UpdateExecutionStatusParams::new(ExecutionStatus::Completed)
                )
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn task_run_history_and_human_input_drafts_enforce_wire_contracts() {
        let gql = MockGql::start().await;

        for bad_limit in [0, TASK_RUN_HISTORY_PAGE_MAX + 1] {
            let err = gql
                .client()
                .task_run_history(TaskRunHistoryQuery {
                    limit: Some(bad_limit),
                    ..Default::default()
                })
                .await
                .unwrap_err();
            assert!(matches!(err, ServiceError::InvalidInput(_)));
        }
        assert!(gql.requests().await.is_empty());

        gql.mock_ok(
            "ProjectRunHistory",
            "project_run_history",
            json!({ "entries": [], "has_more": false, "hidden_completed_count": 0 }),
        )
        .await;
        let ts = chrono::DateTime::parse_from_rfc3339("2026-12-13T10:00:01.000042Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let page = gql
            .client()
            .task_run_history(TaskRunHistoryQuery {
                include_completed: true,
                after: Some(TaskRunHistoryCursor {
                    updated_at: ts,
                    id: Id::fixture("run-9"),
                }),
                limit: Some(10),
                search: Some("   ".into()),
            })
            .await
            .unwrap();
        assert!(!page.has_more);

        let vars = &gql.requests().await[0]["variables"];
        assert_eq!(
            vars["after_updated_at"],
            json!("2026-12-13T10:00:01.000042Z")
        );
        assert!(vars.get("search").is_none());

        let draft = json!({
            "execution_id": fid("exec-1"),
            "values": { "approved": true },
            "complete": true,
            "updated_at": "2026-12-13T10:00:00Z",
        });
        gql.mock_ok("SetHumanInputDraft", "set_human_input_draft", draft)
            .await;

        let mut map = serde_json::Map::new();
        map.insert("approved".into(), json!(true));
        gql.client()
            .set_human_input_draft(Id::fixture("exec-1"), map)
            .await
            .unwrap();

        let draft_vars = &gql.requests().await[1]["variables"];
        assert_eq!(draft_vars["values"], json!(r#"{"approved":true}"#));
    }
}
