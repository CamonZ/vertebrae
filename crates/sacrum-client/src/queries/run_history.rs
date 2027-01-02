//! Queries for the original history of runs and their step executions.

use super::executions::admission_diagnosis;

/// Scalar run fields shared by Sacrum's bounded history reads.
pub const HISTORY_RUN_FIELDS: &str = concat!(
    r#"
    fragment HistoryRunFields on TaskRunHistoryRun {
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
"#
);

pub const RUN_EXECUTION_FIELDS: &str = r#"
    fragment RunExecutionFields on TaskRunLogHistoryExecution {
        id
        task_id
        task_run_id
        workflow_id
        step_id
        step_name
        step_type
        status
        attempt
        retry_of_execution_id
        model
        model_provider
        harness
        duration_ms
        inserted_at
        updated_at
    }
"#;

/// A root run and all its descendants, in every status.
/// NOTE: Prepend HISTORY_RUN_FIELDS when sending.
pub const RUN_TREE: &str = r#"
    query RunTree($project: Uuid4!, $root: Uuid4!, $before: String, $limit: Int!) {
        task_run_timeline(
            project_id: $project
            root_task_run_id: $root
            before_cursor: $before
            limit: $limit
        ) {
            entries { ...HistoryRunFields }
            has_more
            next_cursor
        }
    }
"#;

/// NOTE: Prepend HISTORY_RUN_FIELDS and RUN_EXECUTION_FIELDS when sending.
pub const RUN_EXECUTIONS: &str = r#"
    query RunExecutions($run: Uuid4!, $before: String, $limit: Int!) {
        task_run_executions(task_run_id: $run, before_cursor: $before, limit: $limit) {
            task_run { ...HistoryRunFields }
            entries { ...RunExecutionFields }
            has_more
            next_cursor
        }
    }
"#;

/// NOTE: Prepend RUN_EXECUTION_FIELDS when sending.
pub const STEP_EVIDENCE: &str = r#"
    query StepEvidence($run: Uuid4!, $execution: Uuid4!) {
        step_execution_evidence(task_run_id: $run, step_execution_id: $execution) {
            step_execution { ...RunExecutionFields }
            redacted
            rendered_config
            session {
                resume_session_id
                conversation_root_execution_id
                forked_from_execution_id
            }
            native_session_id
            routing {
                mode
                config_version
                matched_rule_id
                used_default
                source_execution_id
                destination_type
                destination_id
                context
                session
                handoff
            }
            source_revision
            artifacts { artifact_id revision filename written_at }
            unavailable { field reason }
        }
    }
"#;

pub const ARTIFACT_REVISION: &str = r#"
    query ArtifactRevision($artifact: Uuid4!, $revision: Int!) {
        artifact_revision(artifact_id: $artifact, revision: $revision) {
            artifact_id
            revision
            filename
            body
            written_at
            producing_execution_id
        }
    }
"#;
