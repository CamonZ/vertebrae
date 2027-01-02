use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use std::collections::{BTreeSet, HashMap};
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::execution_service::{
    RunArtifact, StopRunTarget, TASK_RUN_HISTORY_PAGE_MAX, TaskRunHistoryPage, TaskRunHistoryQuery,
    TaskSubtreeExecutionSummary,
};
use vertebrae_core::models::{
    ExecutionStatus, HumanInputDraft, SessionLog, StepExecution, TaskRun, TaskRunTrace,
};

use crate::client::{GraphqlClient, IdOnly, with_fragments};
use crate::daemon_service::lacks_field;
use crate::error::SacrumClientResult;
use crate::queries::artifacts::{ARTIFACT_FIELDS, GET_ARTIFACT_BY_LOGICAL_NAME};
use crate::queries::executions::{
    ACTIVE_RUN, ADMISSION_DIAGNOSIS, CREATE_LOG, EXECUTION_FIELDS, GET_EXECUTION,
    HUMAN_INPUT_DRAFT, LIST_EXECUTIONS, LIST_LOGS, ORCHESTRATE_TASK, RUN_ARTIFACT_LINKS,
    RUN_WORKFLOW, SESSION_LOG_FIELDS, SET_HUMAN_INPUT_DRAFT, STOP_ORCHESTRATOR, STOP_RUN,
    SUBMIT_HUMAN_INPUT_DRAFT, TASK_RUN, TASK_RUN_FIELDS, TASK_RUN_HISTORY, TASK_RUN_TRACE,
    TASK_RUN_TRACE_FIELDS, TASK_RUNS, TASK_SUBTREE_EXECUTION_SUMMARY, UPDATE_EXECUTION,
};
use vertebrae_core::{
    Artifact, ArtifactId, ProjectId, SessionLogId, StepExecutionId, TaskId, TaskRunId,
};

#[derive(Deserialize)]
struct RunArtifactLinks {
    project_id: ProjectId,
    artifact_links: Vec<RunArtifactLink>,
}

#[derive(Deserialize)]
struct RunArtifactLink {
    artifact_id: ArtifactId,
    logical_name: Option<String>,
    subject_type: String,
    subject_id: String,
}

impl GraphqlClient {
    pub async fn get_execution(&self, id: StepExecutionId) -> ServiceResult<Option<StepExecution>> {
        in_memory!(self, get_execution(id));
        let query = with_fragments(GET_EXECUTION, &[EXECUTION_FIELDS]);
        let variables = json!({ "id": id });

        let execution: StepExecution = self.execute(&query, variables, "step_execution").await?;

        Ok(Some(execution))
    }

    pub async fn list_executions_for_task(
        &self,
        task_id: TaskId,
    ) -> ServiceResult<Vec<StepExecution>> {
        in_memory!(self, list_executions_for_task(task_id));
        let query = with_fragments(LIST_EXECUTIONS, &[EXECUTION_FIELDS]);
        let variables = json!({ "task_id": task_id });

        Ok(self.execute(&query, variables, "step_executions").await?)
    }

    pub async fn update_execution_status(
        &self,
        execution_id: StepExecutionId,
        params: vertebrae_core::execution_service::UpdateExecutionStatusParams,
    ) -> ServiceResult<()> {
        in_memory!(self, update_execution_status(execution_id, params));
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

        #[derive(serde::Deserialize)]
        struct StatusAcknowledgment {
            id: StepExecutionId,
            status: ExecutionStatus,
        }
        let ack: StatusAcknowledgment = self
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

    /// Record the provider conversation an execution started or resumed.
    ///
    /// The update carries no status: Sacrum applies any status it is sent, so
    /// repeating `in_progress` here would undo a cancel accepted meanwhile.
    pub async fn record_native_session_id(
        &self,
        execution_id: StepExecutionId,
        native_session_id: &str,
    ) -> ServiceResult<()> {
        in_memory!(self, record_native_session_id(execution_id));
        let variables = json!({
            "id": execution_id,
            "native_session_id": native_session_id,
        });
        let ack: IdOnly<StepExecutionId> = self
            .execute(UPDATE_EXECUTION, variables, "update_step_execution")
            .await?;
        if ack.id != execution_id {
            return Err(ServiceError::validation_failed(format!(
                "Session id update for {execution_id} acknowledged {}",
                ack.id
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

        let result: IdOnly<SessionLogId> = self
            .execute(CREATE_LOG, variables, "create_session_log")
            .await?;

        Ok(result.id)
    }

    pub async fn list_logs_for_execution(
        &self,
        execution_id: StepExecutionId,
    ) -> ServiceResult<Vec<SessionLog>> {
        in_memory!(self, list_logs_for_execution(execution_id));
        let variables = json!({ "step_execution_id": execution_id });

        Ok(self.execute(LIST_LOGS, variables, "session_logs").await?)
    }

    pub async fn orchestrate_task(&self, task_id: TaskId) -> ServiceResult<()> {
        in_memory!(self, orchestrate_task(task_id));
        let variables = json!({
            "task_id": task_id,
        });

        let _: IdOnly = self
            .execute(ORCHESTRATE_TASK, variables, "orchestrate_task")
            .await?;

        Ok(())
    }

    pub async fn stop_orchestrator(&self, task_id: TaskId) -> ServiceResult<()> {
        in_memory!(self, stop_orchestrator(task_id));
        let variables = json!({
            "task_id": task_id,
        });

        let _: IdOnly = self
            .execute(STOP_ORCHESTRATOR, variables, "stop_orchestrator")
            .await?;

        Ok(())
    }

    pub async fn active_run(&self, task_id: TaskId) -> ServiceResult<Option<TaskRun>> {
        in_memory!(self, active_run(task_id));
        let query = with_fragments(ACTIVE_RUN, &[TASK_RUN_FIELDS]);
        let variables = json!({ "task_id": task_id });

        Ok(self
            .execute_run_read(&query, variables, "active_run")
            .await?)
    }

    pub async fn task_runs(&self, task_id: TaskId) -> ServiceResult<Vec<TaskRun>> {
        in_memory!(self, task_runs(task_id));
        let query = with_fragments(TASK_RUNS, &[TASK_RUN_FIELDS]);
        let variables = json!({ "task_id": task_id });

        Ok(self
            .execute_run_read(&query, variables, "task_runs")
            .await?)
    }

    pub async fn task_subtree_execution_summary(
        &self,
        task_id: TaskId,
    ) -> ServiceResult<TaskSubtreeExecutionSummary> {
        in_memory!(self, task_subtree_execution_summary(task_id));

        let variables = json!({ "task_id": task_id });

        Ok(self
            .execute(
                TASK_SUBTREE_EXECUTION_SUMMARY,
                variables,
                "task_subtree_execution_summary",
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
        let mut variables = serde_json::Map::new();
        variables.insert(
            "project_id".into(),
            json!(Self::validated_id(self.project_id(), "active project id")?),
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
            variables.insert("after_id".into(), json!(cursor.id));
        }
        if let Some(limit) = query.limit {
            variables.insert("limit".into(), json!(limit));
        }
        if let Some(search) = query.search.filter(|search| !search.trim().is_empty()) {
            variables.insert("search".into(), json!(search));
        }

        Ok(self
            .execute_run_read(
                TASK_RUN_HISTORY,
                serde_json::Value::Object(variables),
                "project_run_history",
            )
            .await?)
    }

    /// Read runs, leaving out what this Sacrum does not know about them yet.
    pub(crate) async fn execute_run_read<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: serde_json::Value,
        field: &str,
    ) -> SacrumClientResult<T> {
        let error = match self.execute(query, variables.clone(), field).await {
            Err(error) => error,
            answer => return answer,
        };

        let mut supported = query.to_owned();
        if lacks_field(&error, "actual_location_id") {
            supported = supported
                .replace("actual_location_id", "")
                .replace("actual_daemon_id", "");
        }
        if lacks_field(&error, "admission_diagnosis") {
            supported = supported.replace(ADMISSION_DIAGNOSIS, "");
        }
        if supported == query {
            return Err(error);
        }

        self.execute(&supported, variables, field).await
    }

    pub async fn task_run(&self, task_run_id: TaskRunId) -> ServiceResult<Option<TaskRun>> {
        in_memory!(self, task_run(task_run_id));
        let query = with_fragments(TASK_RUN, &[TASK_RUN_FIELDS]);
        let variables = json!({ "id": task_run_id });

        Ok(self.execute_run_read(&query, variables, "task_run").await?)
    }

    pub async fn run_log_page(
        &self,
        run: TaskRunId,
        before: Option<String>,
    ) -> ServiceResult<vertebrae_core::execution_service::RunLogPage> {
        let mut page: vertebrae_core::execution_service::RunLogPage = self
            .execute_run_read(
                crate::queries::executions::RUN_LOG_PAGE,
                json!({ "run": run, "before": before }),
                "task_run_log_history",
            )
            .await?;
        let ids: BTreeSet<_> = page
            .entries
            .iter()
            .map(|row| &row.step_execution)
            .filter(|exec| {
                matches!(
                    exec.step_type.as_deref(),
                    Some("llm_inference" | "structured_inference")
                )
            })
            .filter_map(|exec| exec.id)
            .collect();
        if ids.is_empty() {
            return Ok(page);
        }

        // Aliases are local indices. UUIDs stay in variables, and no scripts,
        // associations or log bodies are fetched by the usage query.
        let mut params = Vec::new();
        let mut selections = Vec::new();
        let mut variables = json!({});
        let mut aliases = HashMap::new();
        for (index, id) in ids.into_iter().enumerate() {
            let key = format!("e{index}");
            params.push(format!("${key}: Uuid4!"));
            selections.push(format!(
                "{key}: step_execution(id: ${key}) {{ ...RunLogUsage }}"
            ));
            variables[&key] = json!(id);
            aliases.insert(id, key);
        }
        let query = format!(
            "query RunLogMetrics({}) {{ {} }} {}",
            params.join(", "),
            selections.join(" "),
            crate::queries::executions::RUN_LOG_USAGE
        );
        let usage: HashMap<String, Option<vertebrae_core::models::ExecutionUsage>> =
            self.execute_compound(&query, variables).await?;
        for entry in &mut page.entries {
            if let Some(key) = aliases.get(&entry.session_log.step_execution_id)
                && let Some(Some(metrics)) = usage.get(key)
            {
                metrics.apply_to(&mut entry.step_execution);
            }
        }
        Ok(page)
    }

    /// Artifacts attached to a run or its steps, newest first. An artifact
    /// attached to both is listed once.
    pub async fn run_artifacts(&self, run: TaskRunId) -> ServiceResult<Vec<RunArtifact>> {
        #[derive(Deserialize)]
        struct File {
            filename: String,
        }

        let Some(run) = self.run_artifact_links(run).await? else {
            return Ok(Vec::new());
        };

        let mut links: Vec<RunArtifactLink> = Vec::new();
        for link in run.artifact_links {
            match links.iter_mut().find(|l| l.artifact_id == link.artifact_id) {
                Some(listed) => {
                    listed.logical_name = listed.logical_name.take().or(link.logical_name)
                }
                None => links.push(link),
            }
        }
        if links.is_empty() {
            return Ok(Vec::new());
        }

        // Links do not carry filenames. Bodies stay out of this read.
        let mut params = Vec::new();
        let mut selections = Vec::new();
        let mut variables = json!({});
        for (index, link) in links.iter().enumerate() {
            let key = format!("a{index}");
            params.push(format!("${key}: Uuid4!"));
            selections.push(format!("{key}: artifact(id: ${key}) {{ filename }}"));
            variables[&key] = json!(link.artifact_id);
        }
        let query = format!(
            "query RunArtifactFiles({}) {{ {} }}",
            params.join(", "),
            selections.join(" ")
        );
        let mut files: HashMap<String, Option<File>> =
            self.execute_compound(&query, variables).await?;

        Ok(links
            .into_iter()
            .enumerate()
            .filter_map(|(index, link)| {
                let file = files.remove(&format!("a{index}"))??;
                Some(RunArtifact {
                    artifact_id: link.artifact_id,
                    filename: file.filename,
                    logical_name: link.logical_name,
                })
            })
            .collect())
    }

    /// Read an artifact through the run it is attached to. Project lookups cover
    /// only project and task attachments. `None` when the run has no such link.
    pub async fn run_artifact(
        &self,
        run: TaskRunId,
        artifact: ArtifactId,
    ) -> ServiceResult<Option<Artifact>> {
        let Some(run) = self.run_artifact_links(run).await? else {
            return Ok(None);
        };
        let Some(link) = run
            .artifact_links
            .into_iter()
            .filter(|link| link.artifact_id == artifact)
            .max_by_key(|link| link.logical_name.is_some())
        else {
            return Ok(None);
        };

        // Only a read by logical name returns the attachment's metadata.
        let named: Option<Artifact> = match &link.logical_name {
            Some(logical_name) => {
                let query = with_fragments(GET_ARTIFACT_BY_LOGICAL_NAME, &[ARTIFACT_FIELDS]);
                let variables = json!({
                    "project_id": run.project_id,
                    "subject_type": link.subject_type,
                    "subject_id": link.subject_id,
                    "logical_name": logical_name,
                });
                Some(
                    self.execute(&query, variables, "artifactByLogicalName")
                        .await?,
                )
            }
            None => None,
        };
        let artifact = match named {
            Some(named) if named.id == artifact => named,
            _ => self.get_artifact(artifact).await?,
        };

        Ok(Some(Artifact {
            project_id: Some(run.project_id),
            ..artifact
        }))
    }

    /// None from a Sacrum that predates listing a run's attachments.
    async fn run_artifact_links(&self, run: TaskRunId) -> ServiceResult<Option<RunArtifactLinks>> {
        match self
            .execute(RUN_ARTIFACT_LINKS, json!({ "run": run }), "task_run")
            .await
        {
            Ok(links) => Ok(Some(links)),
            Err(error) if lacks_field(&error, "artifact_links") => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn task_run_trace(&self, root_task_run_id: TaskRunId) -> ServiceResult<TaskRunTrace> {
        in_memory!(self, task_run_trace(root_task_run_id));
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

        Ok(self.execute(&query, variables, "task_run_trace").await?)
    }

    pub async fn run_workflow(
        &self,
        task_id: TaskId,
        max_concurrency: Option<i32>,
    ) -> ServiceResult<TaskRun> {
        in_memory!(self, run_workflow(task_id, max_concurrency));
        let query = with_fragments(RUN_WORKFLOW, &[TASK_RUN_FIELDS]);
        let variables = json!({
            "task_id": task_id,
            "max_concurrency": max_concurrency,
        });

        Ok(self.execute(&query, variables, "run_workflow").await?)
    }

    pub async fn stop_run(&self, target: StopRunTarget) -> ServiceResult<Option<TaskRun>> {
        in_memory!(self, stop_run(target));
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

        Ok(self
            .execute(&query, serde_json::Value::Object(variables), "stop_run")
            .await?)
    }

    pub async fn human_input_draft(
        &self,
        execution_id: StepExecutionId,
    ) -> ServiceResult<HumanInputDraft> {
        in_memory!(self, human_input_draft(execution_id));
        let variables = json!({ "execution_id": execution_id });
        Ok(self
            .execute(HUMAN_INPUT_DRAFT, variables, "human_input_draft")
            .await?)
    }

    pub async fn set_human_input_draft(
        &self,
        execution_id: StepExecutionId,
        values: serde_json::Map<String, serde_json::Value>,
    ) -> ServiceResult<HumanInputDraft> {
        in_memory!(self, set_human_input_draft(execution_id, values));
        // The Json scalar parses its input from a string.
        let values = serde_json::to_string(&values)
            .map_err(|e| ServiceError::validation_failed(format!("Invalid draft values: {e}")))?;
        let variables = json!({ "execution_id": execution_id, "values": values });
        Ok(self
            .execute(SET_HUMAN_INPUT_DRAFT, variables, "set_human_input_draft")
            .await?)
    }

    pub async fn submit_human_input_draft(
        &self,
        execution_id: StepExecutionId,
    ) -> ServiceResult<HumanInputDraft> {
        in_memory!(self, submit_human_input_draft(execution_id));
        let variables = json!({ "execution_id": execution_id });
        Ok(self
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
    use vertebrae_core::models::{AdmissionCategory, Level, StepConfig, TaskRunStatus};
    use vertebrae_core::{Id, fixture_id as fid};

    #[test]
    fn test_decode_execution_conversion() {
        let response = json!({
            "id": fid("exec-1"),
            "task_id": fid("task-1"),
            "task_run_id": fid("run-1"),
            "workflow_id": fid("wf-1"),
            "step_name": "review",
            "step_type": "human_input",
            "status": "completed",
            "context": "ctx",
            "config": null,
            "output": "output",
            "transition_result": "next",
            "model": "claude-opus",
            "input_tokens": 1000,
            "output_tokens": 500,
            "cost": 0.05,
            "duration_ms": 1500,
            "handoff": {"to": "next-task"},
            "inserted_at": "2024-01-01T00:00:00Z",
            "updated_at": "2024-01-01T00:01:00Z",
        });

        let execution: StepExecution = serde_json::from_value(response).unwrap();

        assert_eq!(execution.id, Some(Id::fixture("exec-1")));
        assert_eq!(execution.task_id, Id::fixture("task-1"));
        assert_eq!(execution.task_run_id, Some(Id::fixture("run-1")));
        assert_eq!(execution.workflow_id, Id::fixture("wf-1"));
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
    fn test_decode_execution_in_progress() {
        let response = json!({
            "id": fid("exec-2"),
            "inserted_at": "2024-01-01T00:00:00Z",
            "task_id": fid("task-1"),
            "workflow_id": fid("wf-1"),
            "step_name": "review",
            "status": "in_progress",
        });

        let execution: StepExecution = serde_json::from_value(response).unwrap();

        assert_eq!(execution.status, ExecutionStatus::InProgress);
        assert!(execution.completed_at.is_none());
        assert!(execution.token_usage.is_none());
        assert!(execution.handoff.is_none());
    }

    #[test]
    fn test_decode_execution_uses_session_token_rollups() {
        let response = json!({
            "id": fid("exec-3"),
            "inserted_at": "2024-01-01T00:00:00Z",
            "task_id": fid("task-1"),
            "workflow_id": fid("wf-1"),
            "step_name": "implement",
            "status": "completed",
            "session_input_tokens": 1200,
            "session_cache_read_input_tokens": 300,
            "session_output_tokens": 200,
            "session_total_tokens": 1700,
        });

        let execution: StepExecution = serde_json::from_value(response).unwrap();

        let token_usage = execution.token_usage.expect("token_usage populated");
        assert_eq!(token_usage.input_tokens, 1200);
        assert_eq!(token_usage.output_tokens, 200);
        // Cache-read ("cache hit") tokens are carried through from the session
        // rollup rather than dropped.
        assert_eq!(token_usage.cache_read_input_tokens, Some(300));
    }

    #[test]
    fn test_decode_execution_carries_cache_read_when_only_field() {
        // Even with no input/output, a present cache-read figure builds a
        // TokenUsage so the GUI can surface cache hits.
        let response = json!({
            "id": fid("exec-cache"),
            "inserted_at": "2024-01-01T00:00:00Z",
            "task_id": fid("task-1"),
            "workflow_id": fid("wf-1"),
            "step_name": "implement",
            "status": "completed",
            "context_window_cache_read_input_tokens": 4096,
        });

        let execution: StepExecution = serde_json::from_value(response).unwrap();
        let token_usage = execution.token_usage.expect("token_usage populated");
        assert_eq!(token_usage.cache_read_input_tokens, Some(4096));
    }

    #[test]
    fn test_decode_session_log() {
        let response = json!({
            "id": fid("log-1"),
            "step_execution_id": fid("exec-1"),
            "content": "Log content",
            "format": "openai",
            "logical_key": "rate_limit:sess-1",
            "inserted_at": "2024-01-01T00:00:00Z",
            "updated_at": null,
        });

        let log: SessionLog = serde_json::from_value(response).unwrap();

        assert_eq!(log.id, Some(Id::fixture("log-1")));
        assert_eq!(log.step_execution_id, Id::fixture("exec-1"));
        assert_eq!(log.content, "Log content");
        assert_eq!(log.format.as_deref(), Some("openai"));
        assert_eq!(log.logical_key.as_deref(), Some("rate_limit:sess-1"));
        assert_eq!(log.item_started_at, None);
    }

    #[test]
    fn test_decode_session_log_item_start_keeps_microseconds() {
        let log: SessionLog = serde_json::from_value(json!({
            "id": fid("log-1"),
            "step_execution_id": fid("exec-1"),
            "content": "{}",
            "format": "harness",
            "item_started_at": "2026-12-13T10:00:01.000001Z",
            "inserted_at": "2026-12-13T10:00:05Z",
        }))
        .unwrap();

        let started = log.item_started_at.expect("item start decoded");
        assert_eq!(started.timestamp_subsec_micros(), 1);
        assert_eq!(
            serde_json::to_value(&log).unwrap()["item_started_at"],
            "2026-12-13T10:00:01.000001Z"
        );
    }

    #[test]
    fn test_execution_variables_maps_token_usage() {
        use vertebrae_core::models::TokenUsage;

        let execution = StepExecution::new(Id::fixture("task-1"), Id::fixture("wf-1"), "review")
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
        let execution = StepExecution::new(Id::fixture("task-1"), Id::fixture("wf-1"), "review");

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

    fn create_wiremock_service(server_url: &str) -> GraphqlClient {
        let client = GraphqlClient::new(crate::config::SacrumConfig::new(
            server_url.to_string(),
            "test-token".to_string(),
            fid("test-proj"),
        ));
        client
    }

    #[tokio::test]
    async fn execute_execution_read_preserves_resolved_config_and_json_output() {
        let server = MockServer::start().await;
        let context = json!({"task":{"id":fid("task1")},"execution":{"previous_output":{"name": "example", "quantity": 3, "unit_price": 12, "nested": [true, null, "quotes\"\n\\ {{ untouched }}"]}},"inputs":{},"steps":{},"workflow":{},"artifacts":{}});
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
                    "id": fid("exec-transform"), "task_id": fid("task-1"), "task_run_id": fid("run-1"),
                    "workflow_id": fid("wf-1"), "step_name": "transform", "step_type": "execute",
                    "status": "completed", "config": config, "output": output, "context":{"audit":"separate"},
                    "inserted_at": "2024-01-01T00:00:00Z"
                }}
            })))
            .mount(&server)
            .await;
        let service = create_wiremock_service(&server.uri());
        let execution = service
            .get_execution(Id::fixture("exec-transform"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(execution.step_type.as_deref(), Some("execute"));
        assert_eq!(execution.task_run_id, Some(Id::fixture("run-1")));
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
    async fn task_subtree_execution_summary_sends_one_bounded_query() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "task_subtree_execution_summary": {
                        "total_runs": 4,
                        "total_executions": 19,
                        "latest_run": {
                            "task_id": fid("child-2"),
                            "task_run_id": fid("run-9")
                        }
                    }
                }
            })))
            .mount(&server)
            .await;

        let client = GraphqlClient::new(crate::config::SacrumConfig::new(
            server.uri(),
            "test-token".to_string(),
            "11111111-1111-4111-8111-111111111111".to_string(),
        ));

        let summary = client
            .task_subtree_execution_summary(Id::fixture("epic-1"))
            .await
            .unwrap();

        assert_eq!(summary.total_runs, 4);
        assert_eq!(summary.total_executions, 19);
        assert_eq!(
            summary.latest_run,
            Some(vertebrae_core::TaskSubtreeRunTarget {
                task_id: Id::fixture("child-2"),
                task_run_id: Id::fixture("run-9"),
            })
        );

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["variables"]["task_id"], json!(fid("epic-1")));
        assert!(
            body["query"]
                .as_str()
                .unwrap()
                .contains("task_subtree_execution_summary(task_id: $task_id)")
        );
    }

    #[cfg(feature = "test-support")]
    #[tokio::test]
    async fn task_subtree_execution_summary_matches_forest_oracle_across_generated_trees() {
        use std::collections::{HashMap, HashSet};
        use vertebrae_core::service::CreateTaskOptions;

        let mut seed: u64 = 0x5eed_3836_fc07_u64;
        let mut next_u64 = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            seed
        };

        for trial in 0..12 {
            let (client, seeder) = crate::test_support::mock_services_with_seeder();
            let typed_workflow_id: vertebrae_core::WorkflowId = Id::fixture(&format!("wf-{trial}"));
            let workflow_id = typed_workflow_id.to_string();
            seeder.insert_workflow(&workflow_id, &format!("wf-{trial}"));

            let mut task_ids: Vec<TaskId> = Vec::new();
            let mut parent_of: HashMap<TaskId, TaskId> = HashMap::new();
            let mut runs_by_task: HashMap<TaskId, Vec<TaskRun>> = HashMap::new();
            let mut exec_counts_by_task: HashMap<TaskId, u64> = HashMap::new();

            let node_count = 4 + (next_u64() % 10) as usize;
            for idx in 0..node_count {
                let task_id = client
                    .create_task(CreateTaskOptions {
                        title: format!("t-{trial}-{idx}"),
                        workflow_id: Some(typed_workflow_id),
                        ..Default::default()
                    })
                    .await
                    .unwrap();

                if !task_ids.is_empty() && next_u64() % 3 != 0 {
                    let parent = task_ids[(next_u64() as usize) % task_ids.len()];
                    client.set_parent(task_id, parent).await.unwrap();
                    parent_of.insert(task_id, parent);
                }

                let run_count = (next_u64() % 3) as usize;
                for _ in 0..run_count {
                    let run = client.run_workflow(task_id, None).await.unwrap();
                    runs_by_task.entry(task_id).or_default().push(run);
                    *exec_counts_by_task.entry(task_id).or_default() += 1;
                }

                task_ids.push(task_id);
            }

            for &root in &task_ids {
                let mut subtree = HashSet::from([root]);
                loop {
                    let mut added = false;
                    for (&child, &parent) in &parent_of {
                        if subtree.contains(&parent) && subtree.insert(child) {
                            added = true;
                        }
                    }
                    if !added {
                        break;
                    }
                }

                let expected_runs: Vec<&TaskRun> = subtree
                    .iter()
                    .flat_map(|id| runs_by_task.get(id).into_iter().flatten())
                    .collect();
                let expected_executions: u64 = subtree
                    .iter()
                    .map(|id| exec_counts_by_task.get(id).copied().unwrap_or(0))
                    .sum();
                let expected_latest = expected_runs
                    .iter()
                    .max_by(|a, b| (a.updated_at, &a.id).cmp(&(b.updated_at, &b.id)))
                    .map(|run| vertebrae_core::TaskSubtreeRunTarget {
                        task_id: run.task_id,
                        task_run_id: run.id,
                    });

                let actual = client.task_subtree_execution_summary(root).await.unwrap();

                assert_eq!(actual.total_runs, expected_runs.len() as u64);
                assert_eq!(actual.total_executions, expected_executions);
                assert_eq!(actual.latest_run, expected_latest);
            }

            let missing = client
                .task_subtree_execution_summary(Id::fixture("missing-task"))
                .await;
            assert!(matches!(missing, Err(ServiceError::TaskNotFound { .. })));
        }
    }

    #[tokio::test]
    async fn run_log_page_decodes_scalar_execute_and_batches_inference_usage() {
        let server = MockServer::start().await;
        let time = "2026-11-15T06:00:00.123456Z";
        let row = |id: &str, kind: &str, log: &str| {
            json!({
                "step_execution": {
                    "id": fid(id), "task_id": fid("task"), "task_run_id": fid("run"),
                    "workflow_id": fid("wf"), "step_name": "Review", "step_type": kind,
                    "status": "completed", "inserted_at": time
                },
                "session_log": {
                    "id": fid(log), "step_execution_id": fid(id),
                    "content": "execute-info", "content_bytes": 12, "oversized": false,
                    "format": "harness", "inserted_at": time, "updated_at": time
                }
            })
        };
        let script = row("script", "execute", "progress");
        // Only a history projection may omit the script.
        assert!(serde_json::from_value::<StepExecution>(script["step_execution"].clone()).is_err());
        Mock::given(method("POST"))
            .and(wiremock::matchers::body_string_contains("RunLogPage"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"task_run_log_history": {
                    "task_run": {
                        "id": fid("run"), "task_id": fid("task"), "project_id": fid("proj"),
                        "status": "executing"
                    },
                    "entries": [script, row("agent", "llm_inference", "first"),
                                row("agent", "llm_inference", "second")],
                    "has_more": false
                }}
            })))
            .mount(&server)
            .await;
        let metrics = json!({
            "input_tokens": 400, "output_tokens": 10, "cost": "0.025",
            "session_input_tokens": 420, "session_output_tokens": 20,
            "session_cache_read_input_tokens": 300, "session_total_tokens": 440,
            "context_window_input_tokens": 120, "context_window_cache_read_input_tokens": 160,
            "context_window_total_tokens": 280
        });
        Mock::given(method("POST"))
            .and(wiremock::matchers::body_string_contains("RunLogMetrics"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": {"e0": metrics}})),
            )
            .mount(&server)
            .await;
        let page = create_wiremock_service(&server.uri())
            .run_log_page(Id::fixture("run"), None)
            .await
            .unwrap();
        assert_eq!(page.entries.len(), 3);
        assert_eq!(
            page.entries[0].step_execution.step_type.as_deref(),
            Some("execute")
        );
        assert_eq!(
            page.entries[0].session_log.content.as_deref(),
            Some("execute-info")
        );
        for entry in &page.entries[1..] {
            let usage = entry.step_execution.token_usage.as_ref().unwrap();
            assert_eq!((usage.input_tokens, usage.output_tokens), (400, 10));
            assert_eq!(usage.cache_read_input_tokens, Some(300));
            assert_eq!(entry.step_execution.cost_usd, Some(0.025));
        }
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 2);
        let body: serde_json::Value = requests[1].body_json().unwrap();
        assert_eq!(body["variables"], json!({"e0": fid("agent")}));
        for field in metrics.as_object().unwrap().keys() {
            assert!(
                body["query"]
                    .as_str()
                    .unwrap()
                    .split_whitespace()
                    .any(|key| key == field)
            );
        }
    }

    #[tokio::test]
    async fn run_log_page_preserves_oversized_rows_and_opaque_cursor() {
        let server = MockServer::start().await;
        let time = "2026-11-15T06:00:00.123456Z";
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"task_run_log_history": {
                    "task_run": {
                        "id": fid("run"), "task_id": fid("task"), "project_id": fid("proj"),
                        "status": "executing"
                    },
                    "entries": [{
                        "step_execution": {
                            "id": fid("exec"), "task_id": fid("task"), "task_run_id": fid("run"),
                            "workflow_id": fid("wf"), "step_name": "Review",
                            "status": "completed", "inserted_at": time
                        },
                        "session_log": {
                            "id": fid("log"), "step_execution_id": fid("exec"),
                            "content": null, "content_bytes": 800000, "oversized": true,
                            "format": "text", "inserted_at": time, "updated_at": time
                        }
                    }],
                    "has_more": true, "next_cursor": "older"
                }}
            })))
            .mount(&server)
            .await;
        let client = GraphqlClient::new(crate::config::SacrumConfig::new(
            server.uri(),
            "test-token".to_string(),
            "11111111-1111-4111-8111-111111111111".to_string(),
        ));
        let page = client
            .run_log_page(Id::fixture("run"), Some("opaque".into()))
            .await
            .unwrap();
        assert_eq!(page.next_cursor.as_deref(), Some("older"));
        assert!(page.entries[0].session_log.oversized);
        assert_eq!(page.task_run.actual_location_id, None);
        assert_eq!(page.task_run.actual_daemon_id, None);
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let body: serde_json::Value = requests[0].body_json().unwrap();
        assert_eq!(body["variables"]["before"], "opaque");
        assert!(body["query"].as_str().unwrap().contains("limit: 50"));
    }

    #[tokio::test]
    async fn run_artifacts_name_each_attachment_once() {
        let server = MockServer::start().await;
        let link = |artifact: &str, name: Option<&str>| {
            json!({
                "artifact_id": fid(artifact), "logical_name": name,
                "subject_type": "task_run", "subject_id": fid("run")
            })
        };
        Mock::given(method("POST"))
            .and(wiremock::matchers::body_string_contains("RunArtifactLinks"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"task_run": {"project_id": fid("proj"), "artifact_links": [
                    link("report", None), link("gone", None),
                    link("report", Some("report/final")), link("notes", None)
                ]}}
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(wiremock::matchers::body_string_contains("RunArtifactFiles"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "a0": {"filename": "report.md"}, "a1": null, "a2": {"filename": "notes.md"}
                }
            })))
            .mount(&server)
            .await;

        let artifacts = create_wiremock_service(&server.uri())
            .run_artifacts(Id::fixture("run"))
            .await
            .unwrap();

        let listed = |artifact: &str, filename: &str, name: Option<&str>| RunArtifact {
            artifact_id: Id::fixture(artifact),
            filename: filename.into(),
            logical_name: name.map(Into::into),
        };
        assert_eq!(
            artifacts,
            [
                listed("report", "report.md", Some("report/final")),
                listed("notes", "notes.md", None)
            ]
        );

        let requests = server.received_requests().await.unwrap();
        let files: serde_json::Value = requests[1].body_json().unwrap();
        assert_eq!(
            files["variables"],
            json!({"a0": fid("report"), "a1": fid("gone"), "a2": fid("notes")})
        );
        assert!(!files["query"].as_str().unwrap().contains("body"));
    }

    #[tokio::test]
    async fn an_artifact_opens_only_through_a_run_that_links_it() {
        let server = MockServer::start().await;
        let metadata = json!({
            "version": 1, "content_kind": "document", "format": "markdown",
            "presentation": "rendered", "origin": "agent", "extensions": {}
        });
        Mock::given(method("POST"))
            .and(wiremock::matchers::body_string_contains("RunArtifactLinks"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"task_run": {"project_id": fid("proj"), "artifact_links": [
                    {
                        "artifact_id": fid("report"), "logical_name": "report/final",
                        "subject_type": "step_execution", "subject_id": fid("step")
                    },
                    {
                        "artifact_id": fid("notes"), "logical_name": null,
                        "subject_type": "task_run", "subject_id": fid("run")
                    }
                ]}}
            })))
            .mount(&server)
            .await;
        let stored = |id: &str| {
            json!({
                "id": fid(id), "filename": format!("{id}.md"), "body": "# Text",
                "inserted_at": "2026-11-15T06:00:00Z", "updated_at": "2026-11-15T06:00:00Z"
            })
        };
        let mut report = stored("report");
        report["metadata"] = metadata.clone();
        for (query, field, artifact) in [
            ("GetArtifactByLogicalName(", "artifactByLogicalName", report),
            ("GetArtifact(", "artifact", stored("notes")),
        ] {
            Mock::given(method("POST"))
                .and(wiremock::matchers::body_string_contains(query))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!({ "data": { field: artifact } })),
                )
                .expect(1)
                .mount(&server)
                .await;
        }
        let service = create_wiremock_service(&server.uri());

        let linked = service
            .run_artifact(Id::fixture("run"), Id::fixture("report"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(linked.filename, "report.md");
        assert_eq!(linked.project_id, Some(Id::fixture("proj")));
        assert_eq!(serde_json::to_value(linked.metadata).unwrap(), metadata);

        let unnamed = service
            .run_artifact(Id::fixture("run"), Id::fixture("notes"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(unnamed.filename, "notes.md");

        let unrelated = service
            .run_artifact(Id::fixture("run"), Id::fixture("secret"))
            .await
            .unwrap();
        assert!(unrelated.is_none());
    }

    #[tokio::test]
    async fn a_run_without_attachments_reads_no_files() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"task_run": {"project_id": fid("proj"), "artifact_links": []}}
            })))
            .mount(&server)
            .await;

        let artifacts = create_wiremock_service(&server.uri())
            .run_artifacts(Id::fixture("run"))
            .await
            .unwrap();

        assert!(artifacts.is_empty());
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    async fn server_refusing_artifact_links(error: &str) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "errors": [{ "message": error }]
            })))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn a_sacrum_without_run_artifact_links_lists_none() {
        let error = r#"Cannot query field "artifact_links" on type "TaskRun"."#;
        let server = server_refusing_artifact_links(error).await;
        let service = create_wiremock_service(&server.uri());

        let listed = service.run_artifacts(Id::fixture("run")).await.unwrap();
        let opened = service
            .run_artifact(Id::fixture("run"), Id::fixture("report"))
            .await
            .unwrap();

        assert!(listed.is_empty());
        assert!(opened.is_none());
    }

    #[tokio::test]
    async fn a_failed_artifact_links_read_is_reported() {
        let server = server_refusing_artifact_links("internal error").await;

        let listed = create_wiremock_service(&server.uri())
            .run_artifacts(Id::fixture("run"))
            .await;

        assert!(listed.is_err());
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
                            "id": fid("run-1"), "task_id": fid("task-1"), "project_id": fid("proj-1"),
                            "status": "executing",
                            "actual_location_id": fid("location"),
                            "actual_daemon_id": fid("daemon"),
                            "updated_at": "2026-11-15T06:00:00.123456Z"
                        },
                        "task": {
                            "id": fid("task-1"), "title": "Ship", "level": "ticket",
                            "parent_id": fid("epic-1"), "workflow_id": fid("wf-1"),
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
        let service = client;
        let cursor_at = chrono::DateTime::parse_from_rfc3339("2026-11-15T05:00:00.5Z")
            .unwrap()
            .with_timezone(&chrono::Utc);

        let page = service
            .task_run_history(TaskRunHistoryQuery {
                after: Some(vertebrae_core::TaskRunHistoryCursor {
                    updated_at: cursor_at,
                    id: Id::fixture("22222222-2222-4222-8222-222222222222"),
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
        assert_eq!(
            page.entries[0].task_run.actual_location_id,
            Some(Id::<()>::fixture("location").into())
        );
        assert_eq!(
            page.entries[0].task_run.actual_daemon_id,
            Some(Id::<()>::fixture("daemon").into())
        );
        assert_eq!(page.entries[0].task.level, Level::Ticket);
        assert_eq!(page.entries[0].task.parent_id, Some(Id::fixture("epic-1")));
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
        for owner in ["actual_location_id", "actual_daemon_id"] {
            assert!(body["query"].as_str().unwrap().contains(owner));
        }
    }

    /// Refuses queries for a run's owner with `error` and answers the others.
    async fn server_refusing_run_owner(error: &str, data: serde_json::Value) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(wiremock::matchers::body_string_contains("actual_"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "errors": [{ "message": error }]
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": data })))
            .mount(&server)
            .await;
        server
    }

    const NO_RUN_OWNER: &str =
        r#"Cannot query field "actual_location_id" on type "TaskRunHistoryRun"."#;

    #[tokio::test]
    async fn run_history_is_read_from_a_sacrum_without_run_owners() {
        let page = json!({"project_run_history": {
            "has_more": false, "hidden_completed_count": 0, "entries": [{
                "task_run": {
                    "id": fid("run"), "task_id": fid("task"), "project_id": fid("proj"),
                    "status": "executing"
                },
                "task": { "id": fid("task"), "title": "Ship", "level": "ticket" }
            }]
        }});
        let server = server_refusing_run_owner(NO_RUN_OWNER, page).await;

        let page = create_wiremock_service(&server.uri())
            .task_run_history(TaskRunHistoryQuery {
                search: Some("ship".into()),
                ..Default::default()
            })
            .await
            .unwrap();

        assert_eq!(page.entries[0].task_run.id, Id::fixture("run"));
        assert_eq!(page.entries[0].task_run.actual_daemon_id, None);
        let requests = server.received_requests().await.unwrap();
        let [refused, answered] = &requests[..] else {
            panic!("expected one retry, got {} requests", requests.len());
        };
        let variables = |request: &wiremock::Request| {
            request.body_json::<serde_json::Value>().unwrap()["variables"].clone()
        };
        assert_eq!(variables(refused), variables(answered));
    }

    /// Every read of a run, by the root field it asks for.
    async fn read_run(client: &GraphqlClient, field: &str) -> TaskRun {
        let run = Id::fixture("run");
        let task = Id::fixture("task");
        match field {
            "active_run" => client.active_run(task).await.unwrap().unwrap(),
            "task_runs" => client.task_runs(task).await.unwrap().remove(0),
            "task_run" => client.task_run(run).await.unwrap().unwrap(),
            "project_run_history" => {
                client
                    .task_run_history(TaskRunHistoryQuery::default())
                    .await
                    .unwrap()
                    .entries
                    .remove(0)
                    .task_run
            }
            "task_run_log_history" => client.run_log_page(run, None).await.unwrap().task_run,
            "task_run_timeline" => client
                .run_tree_page(Id::fixture("proj"), run, None)
                .await
                .unwrap()
                .runs
                .remove(0),
            "task_run_executions" => client.run_executions_page(run, None).await.unwrap().run,
            other => panic!("no read for {other}"),
        }
    }

    /// Each Sacrum refuses the fields it lacks all at once, as Absinthe does.
    #[tokio::test]
    async fn runs_say_why_they_wait_as_far_as_sacrum_knows() {
        const FIELDS: [&str; 3] = [
            "actual_location_id",
            "actual_daemon_id",
            "admission_diagnosis",
        ];
        let conflict = json!({
            "code": "child_daemon_conflict", "category": "OWNER_CONFLICT",
            "assigned_daemon_id": fid("omarchy"), "assigned_location_id": null,
            "expected_daemon_id": fid("mac"), "expected_location_id": null,
            "pinned_location_id": null, "blocker_task_ids": [],
            "next_action": "Move its workspace", "automatic_retry": false,
            "recorded_at": "2027-01-02T10:00:00Z",
        });
        // Owners came first, so no Sacrum has diagnoses without them.
        for (supported, diagnosis) in [
            (0, json!(null)),
            (2, json!(null)),
            (3, json!(null)),
            (3, conflict),
        ] {
            for field in [
                "active_run",
                "task_runs",
                "task_run",
                "project_run_history",
                "task_run_log_history",
                "task_run_timeline",
                "task_run_executions",
            ] {
                let mut row = json!({
                    "id": fid("run"), "task_id": fid("task"), "project_id": fid("proj"),
                    "status": "queued", "latest_step_execution_id": null,
                });
                if supported == 3 {
                    row["admission_diagnosis"] = diagnosis.clone();
                }
                let page = json!({
                    "task_run": row, "entries": [], "has_more": false, "next_cursor": null,
                });
                let data = match field {
                    "active_run" | "task_run" => row,
                    "task_runs" => json!([row]),
                    "project_run_history" => json!({
                        "has_more": false, "hidden_completed_count": 0, "entries": [{
                            "task_run": row,
                            "task": { "id": fid("task"), "title": "Ship", "level": "ticket" },
                        }],
                    }),
                    "task_run_timeline" => {
                        json!({ "entries": [row], "has_more": false, "next_cursor": null })
                    }
                    _ => page,
                };
                let server = MockServer::start().await;
                Mock::given(method("POST"))
                    .respond_with(move |request: &wiremock::Request| {
                        let body: serde_json::Value = request.body_json().unwrap();
                        let query = body["query"].as_str().unwrap();
                        let errors: Vec<_> = FIELDS[supported..]
                            .iter()
                            .filter(|name| query.contains(**name))
                            .map(|name| {
                                json!({ "message":
                                    format!(r#"Cannot query field "{name}" on type "TaskRun"."#) })
                            })
                            .collect();
                        let answer = if errors.is_empty() {
                            json!({ "data": { field: data } })
                        } else {
                            json!({ "errors": errors })
                        };
                        ResponseTemplate::new(200).set_body_json(answer)
                    })
                    .mount(&server)
                    .await;

                let run = read_run(&create_wiremock_service(&server.uri()), field).await;

                assert_eq!(run.latest_step_execution_id, None);
                let seen = run
                    .admission_diagnosis
                    .map(|known| known.map(|why| (why.category, why.expected_daemon_id)));
                let expected = (supported == 3).then(|| {
                    diagnosis.is_object().then(|| {
                        (
                            AdmissionCategory::OwnerConflict,
                            Some(Id::<()>::fixture("mac").into()),
                        )
                    })
                });
                assert_eq!(seen, expected, "{field} with {supported} fields");
            }
        }
    }

    #[tokio::test]
    async fn run_logs_are_read_from_a_sacrum_without_run_owners() {
        let page = json!({"task_run_log_history": {
            "task_run": {
                "id": fid("run"), "task_id": fid("task"), "project_id": fid("proj"),
                "status": "completed"
            },
            "entries": [], "has_more": false, "next_cursor": null
        }});
        let server = server_refusing_run_owner(NO_RUN_OWNER, page).await;

        let page = create_wiremock_service(&server.uri())
            .run_log_page(Id::fixture("run"), None)
            .await
            .unwrap();

        assert_eq!(page.task_run.status, TaskRunStatus::Completed);
        assert_eq!(page.task_run.actual_location_id, None);
    }

    #[tokio::test]
    async fn other_errors_are_not_taken_for_a_sacrum_without_run_owners() {
        let server = server_refusing_run_owner("internal error", json!({})).await;

        let page = create_wiremock_service(&server.uri())
            .run_log_page(Id::fixture("run"), None)
            .await;

        assert!(page.is_err());
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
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
        let service = client;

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
                        "id": fid("exec-1"),
                        "task_id": fid("task-1"),
                        "workflow_id": fid("wf-1"),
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
        let result = service.get_execution(Id::fixture("exec-1")).await.unwrap();

        let exec = result.unwrap();
        assert_eq!(exec.id, Some(Id::fixture("exec-1")));
        assert_eq!(exec.task_id, Id::fixture("task-1"));
        assert_eq!(exec.status, ExecutionStatus::Completed);
        assert_eq!(exec.model_used.as_deref(), Some("claude-opus"));
        assert_eq!(exec.prompt(), Some("rendered prompt"));
    }

    #[test]
    fn test_decode_execution_decodes_rendered_human_input_config() {
        let response = json!({
            "id": fid("exec-gate"),
            "inserted_at": "2024-01-01T00:00:00Z",
            "task_id": fid("task-1"),
            "workflow_id": fid("wf-1"),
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
                "execution_id": fid("exec-gate"),
                "values": {"approved": "yes"},
                "missing": [],
                "invalid": [{"path": "/approved", "message": "Type mismatch."}],
                "complete": false,
                "updated_at": "2026-10-19T17:15:58.123456Z"
            }
        });

        let execution = serde_json::from_value::<StepExecution>(response).unwrap();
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
        let execution_id: vertebrae_core::StepExecutionId =
            "11111111-1111-4111-8111-111111111111".parse().unwrap();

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
    fn test_decode_execution_decodes_structured_inference_config() {
        let response = json!({
            "id": fid("exec-si"),
            "inserted_at": "2024-01-01T00:00:00Z",
            "task_id": fid("task-1"),
            "workflow_id": fid("wf-1"),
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
        });

        let execution = serde_json::from_value::<StepExecution>(response).unwrap();
        let config = execution
            .config
            .as_ref()
            .and_then(StepConfig::structured_inference)
            .expect("structured_inference config");
        assert_eq!(config.state, Some(json!({"title": "Resolved"})));
        assert_eq!(execution.prompt(), None);

        let malformed = json!({
            "id": fid("exec-bad"),
            "inserted_at": "2024-01-01T00:00:00Z",
            "task_id": fid("task-1"),
            "workflow_id": fid("wf-1"),
            "step_name": "classify",
            "step_type": "structured_inference",
            "status": "completed",
            "config": {"provider": 7}
        });
        let error = serde_json::from_value::<StepExecution>(malformed).unwrap_err();
        assert!(
            error.to_string().contains(&format!(
                "Invalid structured_inference config for step execution {}",
                fid("exec-bad")
            )),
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
                        "id": fid("run-1"),
                        "task_id": fid("task-1"),
                        "project_id": fid("project-1"),
                        "user_id": fid("user-1"),
                        "max_concurrency": 3,
                        "status": "queued"
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let run = service
            .run_workflow(Id::fixture("task-1"), Some(3))
            .await
            .unwrap();
        assert_eq!(run.max_concurrency, Some(3));

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let request: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(request["variables"]["task_id"], fid("task-1"));
        assert_eq!(request["variables"]["max_concurrency"], 3);
        assert!(
            request["query"]
                .as_str()
                .unwrap()
                .contains("max_concurrency")
        );

        let _run = service
            .run_workflow(Id::fixture("task-1"), None)
            .await
            .unwrap();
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
                            "id": fid("exec-1"),
                            "task_id": fid("task-1"),
                            "workflow_id": fid("wf-1"),
                            "step_name": "backlog",
                            "status": "completed",
                            "inserted_at": "2024-01-01T00:00:00Z",
                            "updated_at": "2024-01-01T00:01:00Z"
                        },
                        {
                            "id": fid("exec-2"),
                            "task_id": fid("task-1"),
                            "workflow_id": fid("wf-1"),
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
            .list_executions_for_task(Id::fixture("task-1"))
            .await
            .unwrap();

        assert_eq!(result.len(), 2);
        assert_eq!(result[0].step_name, "backlog");
        assert_eq!(result[1].step_name, "review");
    }

    #[tokio::test]
    async fn test_add_log_returns_id() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "create_session_log": {
                        "id": fid("log-new")
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let log = SessionLog::new(Id::fixture("exec-1"), "Step completed successfully");
        let result = service.add_log(log).await.unwrap();

        assert_eq!(result, Id::fixture("log-new"));
    }

    #[tokio::test]
    async fn test_add_log_sends_logical_key_for_ephemeral_log() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "create_session_log": {
                        "id": fid("log-ephemeral")
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let log = SessionLog::new(
            Id::fixture("exec-1"),
            r#"{"type":"system","subtype":"thinking_tokens","session_id":"sess-1"}"#,
        )
        .with_format("anthropic")
        .with_logical_key("thinking:sess-1");

        let result = service.add_log(log).await.unwrap();

        assert_eq!(result, Id::fixture("log-ephemeral"));
        let variables = captured_variables(&server).await;
        assert_eq!(variables["step_execution_id"], fid("exec-1"));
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
                        "id": fid("log-durable")
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let log = SessionLog::new(
            Id::fixture("exec-1"),
            r#"{"type":"assistant","message":{}}"#,
        )
        .with_format("anthropic");

        let result = service.add_log(log).await.unwrap();

        assert_eq!(result, Id::fixture("log-durable"));
        let variables = captured_variables(&server).await;
        assert_eq!(variables["step_execution_id"], fid("exec-1"));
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
        let log = SessionLog::new(Id::fixture("bad-exec"), "This should fail");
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
                            "id": fid("log-1"),
                            "step_execution_id": fid("exec-1"),
                            "content": "First log entry",
                            "inserted_at": "2024-01-01T00:00:00Z",
                            "updated_at": "2024-01-01T00:00:00Z"
                        },
                        {
                            "id": fid("log-2"),
                            "step_execution_id": fid("exec-1"),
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
        let result = service
            .list_logs_for_execution(Id::fixture("exec-1"))
            .await
            .unwrap();

        assert_eq!(result.len(), 2);
        assert_eq!(result[0].content, "First log entry");
        assert_eq!(result[1].content, "Second log entry");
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
                        "id": fid("exec-1"), "status":"in_progress"
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let params = vertebrae_core::execution_service::UpdateExecutionStatusParams::new(
            ExecutionStatus::InProgress,
        );
        let result = service
            .update_execution_status(Id::fixture("exec-1"), params)
            .await;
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
                        "id": fid("exec-2"), "status":"completed"
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let params = vertebrae_core::execution_service::UpdateExecutionStatusParams::new(
            ExecutionStatus::Completed,
        );
        let result = service
            .update_execution_status(Id::fixture("exec-2"), params)
            .await;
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
                        "id": fid("exec-3"), "status":"failed"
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
        let result = service
            .update_execution_status(Id::fixture("exec-3"), params)
            .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn terminal_acknowledgment_requires_the_attempt_id_and_durable_disposition() {
        for (ack, accepted) in [
            (json!({"id":fid("attempt"),"status":"completed"}), true),
            // Structured output may fail server validation.
            (json!({"id":fid("attempt"),"status":"failed"}), true),
            (json!({"id":fid("other"),"status":"completed"}), false),
            (json!({"id":fid("attempt"),"status":"in_progress"}), false),
            (json!({"id":fid("attempt")}), false),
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
                    .update_execution_status(Id::fixture("attempt"), params)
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
        let result = service
            .update_execution_status(Id::fixture("nonexistent"), params)
            .await;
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
                "data": { "update_step_execution": { "id": fid("exec-meta"), "status":"in_progress" } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let params = vertebrae_core::execution_service::UpdateExecutionStatusParams::new(
            ExecutionStatus::InProgress,
        )
        .with_model("claude-sonnet-4-5")
        .with_model_provider("openrouter")
        .with_harness("claude");

        service
            .update_execution_status(Id::fixture("exec-meta"), params)
            .await
            .expect("mutation should succeed");

        let variables = captured_variables(&server).await;
        assert_eq!(variables["id"], fid("exec-meta"));
        assert_eq!(variables["status"], "in_progress");
        assert_eq!(variables["model"], "claude-sonnet-4-5");
        assert_eq!(variables["model_provider"], "openrouter");
        assert_eq!(variables["harness"], "claude");
    }

    #[tokio::test]
    async fn recording_a_native_session_id_sends_no_status() {
        for (acknowledged, accepted) in [("exec-session", true), ("other", false)] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/graphql"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": { "update_step_execution": { "id": fid(acknowledged), "status":"cancelling" } }
                })))
                .mount(&server)
                .await;

            let result = create_wiremock_service(&server.uri())
                .record_native_session_id(Id::fixture("exec-session"), "native-1")
                .await;

            assert_eq!(result.is_ok(), accepted, "{result:?}");
            assert_eq!(
                captured_variables(&server).await,
                json!({"id": fid("exec-session"), "native_session_id": "native-1"})
            );
        }
    }

    #[tokio::test]
    async fn update_execution_status_omits_model_metadata_when_unset() {
        // Absent metadata must omit the GraphQL keys entirely, not send `null`.
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "update_step_execution": { "id": fid("exec-bare"), "status":"in_progress" } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let params = vertebrae_core::execution_service::UpdateExecutionStatusParams::new(
            ExecutionStatus::InProgress,
        );

        service
            .update_execution_status(Id::fixture("exec-bare"), params)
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
                "data": { "update_step_execution": { "id": fid("exec-claude"), "status":"completed" } }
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
            .update_execution_status(Id::fixture("exec-claude"), params)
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
                        "id": fid("task-1")
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.orchestrate_task(Id::fixture("task-1")).await;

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
        let result = service.orchestrate_task(Id::fixture("task-no-wf")).await;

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
        let result = service.orchestrate_task(Id::fixture("task-done")).await;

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
                        "id": fid("task-running")
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.stop_orchestrator(Id::fixture("task-running")).await;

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
        let result = service.stop_orchestrator(Id::fixture("missing-task")).await;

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
        let result = service.orchestrate_task(Id::fixture("task-running")).await;

        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("already running"),
            "Expected error about already running, got: {}",
            err_msg
        );
    }
}
