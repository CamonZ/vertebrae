/// Why a run could not start, for the types that describe one run. A Sacrum
/// that predates it is asked again without [`ADMISSION_DIAGNOSIS`].
macro_rules! admission_diagnosis {
    () => {
        "admission_diagnosis { code category assigned_daemon_id assigned_location_id \
         expected_daemon_id expected_location_id pinned_location_id blocker_task_ids \
         next_action automatic_retry recorded_at }"
    };
}
pub(crate) use admission_diagnosis;

pub const ADMISSION_DIAGNOSIS: &str = admission_diagnosis!();

/// Fragment for step execution fields.
/// Absinthe uses snake_case for all field names.
pub const EXECUTION_FIELDS: &str = r#"
    fragment ExecutionFields on StepExecution {
        id
        task_id
        task_run_id
        workflow_id
        step_id
        step_name
        step_type
        status
        context
        config {
            ... on LlmInferenceStepConfig {
                version prompt output_schema agents skills agent_config
            }
            ... on StructuredInferenceStepConfig { version provider model state questions }
            ... on ExecuteStepConfig { version script context output_schema }
            ... on RouteStepConfig { version route_config }
            ... on WaitChildrenStepConfig { version output_schema session }
            ... on HumanInputStepConfig { version role question artifact output_schema draftable }
        }
        draft { execution_id values missing invalid { path message } complete updated_at }
        output
        transition_result
        model
        model_provider
        input_tokens
        output_tokens
        session_input_tokens
        session_cache_read_input_tokens
        session_output_tokens
        session_total_tokens
        context_window_input_tokens
        context_window_cache_read_input_tokens
        context_window_total_tokens
        cost
        duration_ms
        handoff
        inserted_at
        updated_at
    }
"#;

/// Fragment for task run fields.
/// Absinthe uses snake_case for all field names.
pub const TASK_RUN_FIELDS: &str = r#"
    fragment TaskRunFields on TaskRun {
        id
        task_id
        project_id
        user_id
        max_concurrency
        status
        started_at
        ended_at
        stop_requested_at
        latest_step_execution_id
        outcome_kind
        outcome_context
        parent_task_run_id
        root_task_run_id
        triggered_by_step_execution_id
        inserted_at
        updated_at
    }
"#;

/// Fragment for session log fields.
pub const SESSION_LOG_FIELDS: &str = r#"
    fragment SessionLogFields on SessionLog {
        id
        step_execution_id
        content
        format
        logical_key
        item_started_at
        inserted_at
        updated_at
    }
"#;

/// Fragment for task run trace fields.
/// NOTE: Prepend TASK_RUN_FIELDS, EXECUTION_FIELDS, and SESSION_LOG_FIELDS when sending.
pub const TASK_RUN_TRACE_FIELDS: &str = r#"
    fragment TaskRunTraceFields on TaskRunTrace {
        root_task_run_id
        task_runs {
            ...TaskRunFields
        }
        step_executions {
            ...ExecutionFields
        }
        session_logs {
            ...SessionLogFields
        }
    }
"#;

/// Get the active TaskRun for a task, if any.
/// NOTE: Prepend TASK_RUN_FIELDS when sending.
pub const ACTIVE_RUN: &str = concat!(
    r#"
    query ActiveRun($task_id: Uuid4!) {
        active_run(task_id: $task_id) {
            ...TaskRunFields
            "#,
    admission_diagnosis!(),
    r#"
        }
    }
"#
);

/// List all TaskRuns for a task.
/// NOTE: Prepend TASK_RUN_FIELDS when sending.
pub const TASK_RUNS: &str = concat!(
    r#"
    query TaskRuns($task_id: Uuid4!) {
        task_runs(task_id: $task_id) {
            ...TaskRunFields
            "#,
    admission_diagnosis!(),
    r#"
        }
    }
"#
);

pub const TASK_SUBTREE_EXECUTION_SUMMARY: &str = r#"
    query TaskSubtreeExecutionSummary($task_id: Uuid4!) {
        task_subtree_execution_summary(task_id: $task_id) {
            total_runs
            total_executions
            latest_run {
                task_id
                task_run_id
            }
        }
    }
"#;

/// Page through a project's run history, most recently updated first.
///
/// History uses TaskRunHistoryRun: it omits `user_id` and `max_concurrency`
/// from TaskRunFields. Do not spread the full TaskRun fragment here.
pub const TASK_RUN_HISTORY: &str = concat!(
    r#"
    query ProjectRunHistory(
        $project_id: Uuid4!
        $after_updated_at: Datetime
        $after_id: Uuid4
        $limit: Int
        $include_completed: Boolean
        $search: String
    ) {
        project_run_history(
            project_id: $project_id
            after_updated_at: $after_updated_at
            after_id: $after_id
            limit: $limit
            include_completed: $include_completed
            search: $search
        ) {
            has_more
            hidden_completed_count
            entries {
                task_run {
                    id
                    task_id
                    project_id
                    status
                    started_at
                    ended_at
                    stop_requested_at
                    latest_step_execution_id
                    outcome_kind
                    outcome_context
                    parent_task_run_id
                    root_task_run_id
                    triggered_by_step_execution_id
                    actual_location_id
                    actual_daemon_id
                    "#,
    admission_diagnosis!(),
    r#"
                    inserted_at
                    updated_at
                }
                task {
                    id
                    title
                    level
                    parent_id
                    workflow_id
                    workflow_name
                    completed_at
                }
            }
        }
    }
"#
);

/// Get one TaskRun by ID.
/// NOTE: Prepend TASK_RUN_FIELDS when sending.
pub const TASK_RUN: &str = concat!(
    r#"
    query TaskRun($id: Uuid4!) {
        task_run(id: $id) {
            ...TaskRunFields
            "#,
    admission_diagnosis!(),
    r#"
        }
    }
"#
);

/// Get the trace tree for a root TaskRun.
/// NOTE: Prepend TASK_RUN_FIELDS, EXECUTION_FIELDS, SESSION_LOG_FIELDS, and
/// TASK_RUN_TRACE_FIELDS when sending.
pub const TASK_RUN_TRACE: &str = r#"
    query TaskRunTrace($root_task_run_id: Uuid4!) {
        task_run_trace(root_task_run_id: $root_task_run_id) {
            ...TaskRunTraceFields
        }
    }
"#;

/// Start or schedule a workflow run for a task.
/// NOTE: Prepend TASK_RUN_FIELDS when sending.
pub const RUN_WORKFLOW: &str = r#"
    mutation RunWorkflow($task_id: Uuid4!, $max_concurrency: Int) {
        run_workflow(task_id: $task_id, max_concurrency: $max_concurrency) {
            ...TaskRunFields
        }
    }
"#;

/// Stop a run by task ID or explicit TaskRun ID.
/// NOTE: Prepend TASK_RUN_FIELDS when sending.
pub const STOP_RUN: &str = r#"
    mutation StopRun($task_id: Uuid4, $task_run_id: Uuid4) {
        stop_run(task_id: $task_id, task_run_id: $task_run_id) {
            ...TaskRunFields
        }
    }
"#;

/// Fields of a `HumanInputDraft`, selected inline by the draft operations.
macro_rules! human_input_draft_selection {
    () => {
        "{ execution_id values missing invalid { path message } complete updated_at }"
    };
}

/// Read the draft of a draftable human_input execution.
pub const HUMAN_INPUT_DRAFT: &str = concat!(
    "query HumanInputDraft($execution_id: Uuid4!) { human_input_draft(execution_id: $execution_id) ",
    human_input_draft_selection!(),
    " }"
);

/// Merge-patch the draft of a waiting human_input execution.
pub const SET_HUMAN_INPUT_DRAFT: &str = concat!(
    "mutation SetHumanInputDraft($execution_id: Uuid4!, $values: Json!) { set_human_input_draft(execution_id: $execution_id, values: $values) ",
    human_input_draft_selection!(),
    " }"
);

/// Resolve a waiting gate from its complete draft.
pub const SUBMIT_HUMAN_INPUT_DRAFT: &str = concat!(
    "mutation SubmitHumanInputDraft($execution_id: Uuid4!) { submit_human_input_draft(execution_id: $execution_id) ",
    human_input_draft_selection!(),
    " }"
);

/// List all executions for a task.
/// NOTE: Prepend EXECUTION_FIELDS when sending.
pub const LIST_EXECUTIONS: &str = r#"
    query ListExecutions($task_id: Uuid4!) {
        step_executions(task_id: $task_id) {
            ...ExecutionFields
        }
    }
"#;

/// Get a single execution by ID.
/// NOTE: Prepend EXECUTION_FIELDS when sending.
pub const GET_EXECUTION: &str = r#"
    query GetExecution($id: Uuid4!) {
        step_execution(id: $id) {
            ...ExecutionFields
        }
    }
"#;

pub const UPDATE_EXECUTION: &str = r#"
    mutation UpdateExecution(
        $id: Uuid4!,
        $status: String,
        $output: String,
        $transition_result: String,
        $input_tokens: Int,
        $output_tokens: Int,
        $cost: Decimal,
        $duration_ms: Int,
        $model: String,
        $model_provider: String,
        $harness: String,
        $native_session_id: String
    ) {
        update_step_execution(
            id: $id,
            status: $status,
            output: $output,
            transition_result: $transition_result,
            input_tokens: $input_tokens,
            output_tokens: $output_tokens,
            cost: $cost,
            duration_ms: $duration_ms,
            model: $model,
            model_provider: $model_provider,
            harness: $harness,
            native_session_id: $native_session_id
        ) {
            id
            status
        }
    }
"#;

/// List session logs for a step execution.
pub const LIST_LOGS: &str = r#"
    query ListLogs($step_execution_id: Uuid4!) {
        session_logs(step_execution_id: $step_execution_id) {
            id
            step_execution_id
            content
            format
            logical_key
            item_started_at
            inserted_at
        }
    }
"#;

pub const CREATE_LOG: &str = r#"
    mutation CreateLog(
        $step_execution_id: Uuid4!,
        $content: String!,
        $format: String,
        $logicalKey: String
    ) {
        create_session_log(
            step_execution_id: $step_execution_id,
            content: $content
            format: $format
            logicalKey: $logicalKey
        ) {
            id
        }
    }
"#;

/// Cancel a running step execution. Sacrum sets the status to `cancelling`
/// and broadcasts `cancel_step` to the daemon, which kills the child process.
/// NOTE: Prepend EXECUTION_FIELDS when sending.
pub const CANCEL_STEP_EXECUTION: &str = r#"
    mutation CancelStepExecution($step_execution_id: Uuid4!) {
        cancel_step_execution(step_execution_id: $step_execution_id) {
            ...ExecutionFields
        }
    }
"#;

/// Orchestrate a task through its entire workflow via the TaskOrchestrator FSM.
/// Sacrum schedules the task and drives it through all steps automatically.
pub const ORCHESTRATE_TASK: &str = r#"
    mutation OrchestrateTask($task_id: Uuid4!) {
        orchestrate_task(task_id: $task_id) {
            id
        }
    }
"#;

/// Stop the running TaskOrchestrator for a task. Idempotent.
/// Sacrum calls Sacrum.Orchestrator.stop/1, which terminates the FSM
/// and cancels any in-flight step execution. Returns the task.
pub const STOP_ORCHESTRATOR: &str = r#"
    mutation StopOrchestrator($task_id: Uuid4!) {
        stop_orchestrator(task_id: $task_id) {
            id
        }
    }
"#;

pub const RUN_LOG_PAGE: &str = concat!(
    r#"
    query RunLogPage($run: Uuid4!, $before: String) {
        task_run_log_history(task_run_id: $run, before_cursor: $before, limit: 50) {
            task_run {
                id task_id project_id status started_at ended_at stop_requested_at
                latest_step_execution_id actual_location_id actual_daemon_id
                "#,
    admission_diagnosis!(),
    r#"
                inserted_at updated_at
            }
            entries {
                step_execution {
                    id task_id task_run_id workflow_id step_id step_name step_type
                    status model model_provider duration_ms inserted_at updated_at
                }
                session_log {
                    id step_execution_id content content_bytes oversized format logical_key
                    item_started_at inserted_at updated_at
                }
            }
            has_more next_cursor
        }
    }
"#
);

/// Attachments of a run and of its step executions, newest first.
pub const RUN_ARTIFACT_LINKS: &str = r#"
    query RunArtifactLinks($run: Uuid4!) {
        task_run(id: $run) {
            project_id
            artifact_links { artifact_id logical_name subject_type subject_id }
        }
    }
"#;

// TaskRunLogHistoryExecution lacks usage fields. Select just these scalars
// on StepExecution for the distinct inference attempts in a single page.
pub const RUN_LOG_USAGE: &str = r#"
    fragment RunLogUsage on StepExecution {
        input_tokens
        output_tokens
        session_input_tokens
        session_cache_read_input_tokens
        session_output_tokens
        session_total_tokens
        context_window_input_tokens
        context_window_cache_read_input_tokens
        context_window_total_tokens
        cost
    }
"#;
