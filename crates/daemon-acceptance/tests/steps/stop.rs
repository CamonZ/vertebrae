use std::time::{Duration, Instant};

use cucumber::{given, then, when};
use vertebrae_core::{Task, TaskRun};

use crate::DaemonWorld;

const STOP_RUN_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(200);

#[given("a workflow with a stop step and a finish continuation")]
pub async fn stop_boundary_workflow(world: &mut DaemonWorld) {
    let workflow_id = world
        .create_workflow("stop-wf", &["--step", "work:claude-sonnet-4-6"])
        .await;
    world.workflow_id = Some(workflow_id.clone());

    let finish_id = world
        .add_step_ok(
            &workflow_id,
            "finish",
            &[
                "--step-type",
                "finish",
                "--order",
                "2",
                "--harness",
                "claude",
            ],
        )
        .await;
    let pause_id = world
        .add_step_ok(
            &workflow_id,
            "pause",
            &[
                "--step-type",
                "stop",
                "--order",
                "1",
                "--transition-to",
                &finish_id,
                "--harness",
                "claude",
            ],
        )
        .await;
    let work_id = world.step_id_by_name(&workflow_id, "work").await;

    let prompt = world
        .mock_response("stop-work")
        .with_stdout_line(
            r#"{"type":"result","subtype":"success","result":"work complete","session_id":"stop-work"}"#,
        )
        .build()
        .expect("stop boundary work response builds");
    world
        .update_step_ok(
            &work_id,
            &[
                "--harness",
                "claude",
                "--prompt",
                &prompt,
                "--transition-to",
                &pause_id,
            ],
        )
        .await;

    world.step_id = Some(pause_id);
}

#[when("I start a TaskRun for the task")]
pub async fn start_task_run(world: &mut DaemonWorld) {
    let task_id = world.task_id.clone().expect("task not created");
    world
        .run_vtb_ok(&["start-taskrun", &task_id], "start-taskrun")
        .await;
}

#[when(expr = "I wait for the TaskRun to reach status {string} with outcome {string}")]
pub async fn wait_for_task_run_outcome(
    world: &mut DaemonWorld,
    expected_status: String,
    expected_outcome: String,
) {
    wait_for_run(world, None, &expected_status, Some(&expected_outcome)).await;
}

#[when(expr = "I wait for the TaskRun to reach status {string}")]
pub async fn wait_for_task_run_status(world: &mut DaemonWorld, expected_status: String) {
    wait_for_run(world, None, &expected_status, None).await;
}

#[when(expr = "I wait for its TaskRun to reach status {string}")]
pub async fn wait_for_execution_run_status(world: &mut DaemonWorld, expected_status: String) {
    let run_id = world
        .last_execution
        .as_ref()
        .and_then(|e| e.execution.task_run_id)
        .expect("polled execution must belong to a TaskRun");
    wait_for_run(world, Some(run_id), &expected_status, None).await;
}

async fn wait_for_run(
    world: &DaemonWorld,
    run_id: Option<vertebrae_core::TaskRunId>,
    expected_status: &str,
    expected_outcome: Option<&str>,
) {
    let task_id = world.task_id.as_ref().expect("task not created").clone();
    let deadline = Instant::now() + STOP_RUN_TIMEOUT;
    loop {
        let runs = list_task_runs(world, &task_id).await;
        if runs.iter().any(|run| {
            run_id.is_none_or(|id| id == run.id)
                && run.status.as_str().eq_ignore_ascii_case(expected_status)
                && expected_outcome.is_none_or(|o| run.outcome_kind.as_deref() == Some(o))
        }) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for TaskRun {run_id:?} status={expected_status:?} outcome={expected_outcome:?}; runs={runs:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

#[then("the stop boundary was never dispatched to the daemon")]
pub async fn stop_boundary_was_not_dispatched(world: &mut DaemonWorld) {
    let task_id = world.task_id.as_ref().expect("task not created").clone();
    let query = vertebrae_sacrum_client::client::with_fragments(
        vertebrae_sacrum_client::queries::executions::LIST_EXECUTIONS,
        &[vertebrae_sacrum_client::queries::executions::EXECUTION_FIELDS],
    );
    let executions: Vec<serde_json::Value> = world
        .graphql()
        .execute(
            &query,
            serde_json::json!({ "task_id": task_id }),
            "step_executions",
        )
        .await
        .expect("step_executions query failed");
    assert!(
        executions
            .iter()
            .all(|e| e["step_id"].as_str() != world.step_id.as_deref()),
        "stop boundary should not create a step execution: {executions:?}"
    );
}

#[then("the task is still incomplete")]
pub async fn task_is_still_incomplete(world: &mut DaemonWorld) {
    let task = get_task(world).await;
    assert!(
        task.completed_at.is_none(),
        "stop boundary completed the task unexpectedly: {task:?}"
    );
}

#[then("the task is complete")]
pub async fn task_is_complete(world: &mut DaemonWorld) {
    let deadline = Instant::now() + STOP_RUN_TIMEOUT;
    loop {
        let task = get_task(world).await;
        if task.completed_at.is_some() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "task did not complete after the continuation run: {task:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

pub(crate) async fn list_task_runs(world: &DaemonWorld, task_id: &str) -> Vec<TaskRun> {
    let query = vertebrae_sacrum_client::client::with_fragments(
        vertebrae_sacrum_client::queries::executions::TASK_RUNS,
        &[vertebrae_sacrum_client::queries::executions::TASK_RUN_FIELDS],
    );
    world
        .graphql()
        .execute(
            &query,
            serde_json::json!({ "task_id": task_id }),
            "task_runs",
        )
        .await
        .expect("task_runs query failed")
}

async fn get_task(world: &DaemonWorld) -> Task {
    let task_id = world.task_id.as_ref().expect("task not created").clone();
    let query = vertebrae_sacrum_client::client::with_fragments(
        vertebrae_sacrum_client::queries::tasks::GET_TASK_SUMMARY,
        &[vertebrae_sacrum_client::queries::tasks::TASK_SUMMARY_FIELDS],
    );
    world
        .graphql()
        .execute(&query, serde_json::json!({ "id": task_id }), "task")
        .await
        .expect("task query failed")
}
