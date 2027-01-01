use std::time::{Duration, Instant};

use cucumber::{given, then, when};

use crate::DaemonWorld;

const TIMEOUT: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(200);

#[given("a child execute workflow that succeeds via mock claude")]
pub async fn child_execute_workflow(world: &mut DaemonWorld) {
    let wf_id = world
        .create_workflow("child-wf", &["--step", "run:claude-sonnet-4-6"])
        .await;
    world.child_workflow_id = Some(wf_id.clone());

    let finish_id = world
        .add_step_ok(
            &wf_id,
            "finish",
            &[
                "--step-type",
                "finish",
                "--order",
                "1",
                "--harness",
                "claude",
            ],
        )
        .await;
    let step_id = world.step_id_by_name(&wf_id, "run").await;
    let envelope = mock_claude_envelope(world, "child");

    world
        .update_step_ok(
            &step_id,
            &[
                "--harness",
                "claude",
                "--prompt",
                &envelope,
                "--transition-to",
                &finish_id,
            ],
        )
        .await;
}

#[given("a parent wait_children workflow with a work step")]
pub async fn parent_wait_children_workflow(world: &mut DaemonWorld) {
    let wf_id = create_wait_children_workflow(world, "parent").await;
    world.workflow_id = Some(wf_id.clone());
    world.parent_workflow_id = Some(wf_id);
}

#[given("a parent task assigned to the parent workflow")]
pub async fn parent_task_assigned(world: &mut DaemonWorld) {
    let wf_id = require(&world.parent_workflow_id, "parent workflow not created");
    let task_id = create_task(world, "daemon-acc-parent", None).await;
    world.task_id = Some(task_id.clone());
    world.parent_task_id = Some(task_id.clone());
    world.assign_workflow(&task_id, &wf_id).await;
}

#[given(expr = "{int} child tasks assigned to the child workflow")]
pub async fn n_child_tasks(world: &mut DaemonWorld, n: usize) {
    let parent_id = require(&world.parent_task_id, "parent task not created");
    let child_wf = require(&world.child_workflow_id, "child workflow not created");

    for i in 0..n {
        let child_id = create_task(world, &format!("daemon-acc-child-{i}"), Some(&parent_id)).await;
        world.assign_workflow(&child_id, &child_wf).await;
        world.child_task_ids.push(child_id);
    }
}

#[given(expr = "{int} dependency-ordered child tasks assigned to the child workflow")]
pub async fn n_dependency_ordered_children(world: &mut DaemonWorld, n: usize) {
    let parent_id = require(&world.parent_task_id, "parent task not created");
    let child_wf = require(&world.child_workflow_id, "child workflow not created");

    let mut previous_id: Option<String> = None;
    for i in 0..n {
        let child_id = create_task(
            world,
            &format!("daemon-acc-ord-child-{i}"),
            Some(&parent_id),
        )
        .await;
        world.assign_workflow(&child_id, &child_wf).await;

        if let Some(prev) = &previous_id {
            world
                .run_vtb_ok(&["depend", &child_id, "--on", prev], "depend")
                .await;
        }

        previous_id = Some(child_id.clone());
        world.child_task_ids.push(child_id);
    }
}

#[given("1 intermediate child assigned to a wait_children workflow")]
pub async fn intermediate_wait_children(world: &mut DaemonWorld) {
    let parent_id = require(&world.parent_task_id, "parent task not created");
    let wf_id = create_wait_children_workflow(world, "intermediate").await;
    let child_id = create_task(world, "daemon-acc-intermediate", Some(&parent_id)).await;
    world.assign_workflow(&child_id, &wf_id).await;
    world.intermediate_task_id = Some(child_id.clone());
    world.child_task_ids.push(child_id);
}

#[given(expr = "{int} grandchildren under the intermediate child assigned to the child workflow")]
pub async fn n_grandchildren(world: &mut DaemonWorld, n: usize) {
    let inter_id = require(&world.intermediate_task_id, "intermediate task not created");
    let child_wf = require(&world.child_workflow_id, "child workflow not created");

    for i in 0..n {
        let gc_id = create_task(
            world,
            &format!("daemon-acc-grandchild-{i}"),
            Some(&inter_id),
        )
        .await;
        world.assign_workflow(&gc_id, &child_wf).await;
        world.grandchild_task_ids.push(gc_id);
    }
}

#[when("I orchestrate the parent task")]
pub async fn orchestrate_parent(world: &mut DaemonWorld) {
    let task_id = require(&world.parent_task_id, "parent task not set");
    let _: serde_json::Value = world
        .graphql()
        .execute(
            "mutation OrchestrateTask($task_id: Uuid4!) { orchestrate_task(task_id: $task_id) { id } }",
            serde_json::json!({ "task_id": task_id }),
            "orchestrate_task",
        )
        .await
        .expect("orchestrate_task mutation failed");
}

#[when("I wait for all children to reach completion")]
pub async fn wait_all_children_complete(world: &mut DaemonWorld) {
    assert!(!world.child_task_ids.is_empty(), "no children to wait for");
    wait_for_tasks_completed(world, &world.child_task_ids.clone(), TIMEOUT).await;
}

#[when("I wait for all grandchildren to reach completion")]
pub async fn wait_all_grandchildren_complete(world: &mut DaemonWorld) {
    assert!(
        !world.grandchild_task_ids.is_empty(),
        "no grandchildren to wait for"
    );
    wait_for_tasks_completed(world, &world.grandchild_task_ids.clone(), TIMEOUT).await;
}

#[when(expr = "I wait for the parent waiting execution to reach status {string}")]
pub async fn wait_parent_waiting_status(world: &mut DaemonWorld, target: String) {
    let parent_id = require(&world.parent_task_id, "parent task not set");
    let exec_id = wait_for_waiting_execution(world, &parent_id, TIMEOUT).await;
    world
        .poll_execution(&exec_id, &[&target], TIMEOUT)
        .await
        .expect("parent waiting execution did not reach target status");
}

#[then("every child task is completed")]
pub async fn every_child_completed(world: &mut DaemonWorld) {
    assert_all_tasks_completed(world, &world.child_task_ids.clone(), "child").await;
}

#[then("every grandchild task is completed")]
pub async fn every_grandchild_completed(world: &mut DaemonWorld) {
    assert_all_tasks_completed(world, &world.grandchild_task_ids.clone(), "grandchild").await;
}

#[then(expr = "the parent's waiting execution has status {string}")]
pub async fn parent_waiting_status_is(world: &mut DaemonWorld, expected: String) {
    let parent_id = require(&world.parent_task_id, "parent task not set");
    assert_wait_children_status(world, &parent_id, &expected, "parent").await;
}

#[then(expr = "the intermediate child's waiting execution has status {string}")]
pub async fn intermediate_waiting_status_is(world: &mut DaemonWorld, expected: String) {
    let inter_id = require(&world.intermediate_task_id, "intermediate not set");
    assert_wait_children_status(world, &inter_id, &expected, "intermediate").await;
}

#[then("the parent task has a completed step execution for the work step")]
pub async fn parent_has_work_completed(world: &mut DaemonWorld) {
    let parent_id = require(&world.parent_task_id, "parent task not set");
    wait_for_completed_step_execution(world, &parent_id, "work", TIMEOUT).await;
}

#[then("the parent task is done")]
pub async fn parent_task_is_done(world: &mut DaemonWorld) {
    let parent_id = require(&world.parent_task_id, "parent task not set");
    wait_for_tasks_completed(world, std::slice::from_ref(&parent_id), TIMEOUT).await;
}

#[then("the parent wait_children step was handled without daemon dispatch")]
pub async fn no_dispatch_for_wait_children(world: &mut DaemonWorld) {
    let parent_id = require(&world.parent_task_id, "parent task not set");
    for e in list_task_executions(world, &parent_id).await {
        if step_name(&e) != Some("wait_children") {
            continue;
        }
        let status = str_field(&e, "status");
        assert!(
            matches!(status, "waiting" | "completed" | "invalidated"),
            "wait_children execution has unexpected status {status:?}: {e}"
        );
        assert!(
            e.get("duration_ms").and_then(|v| v.as_i64()).is_none(),
            "wait_children execution has duration_ms (implies a dispatch): {e}"
        );
    }
}

#[then(expr = "child {int} completed before child {int} started")]
pub async fn child_completed_before_child_started(
    world: &mut DaemonWorld,
    earlier: usize,
    later: usize,
) {
    let (earlier_id, earlier_end) = child_run_end(world, earlier).await;
    let (later_id, later_start) = child_run_start(world, later).await;
    assert!(
        earlier_end.as_str() <= later_start.as_str(),
        "expected child {earlier} ({earlier_id}) to complete (at {earlier_end}) before child {later} ({later_id}) starts (at {later_start})"
    );
}

#[then(expr = "the parent's wait_children execution started before child {int} started")]
pub async fn parent_waited_before_child(world: &mut DaemonWorld, n: usize) {
    let parent_id = require(&world.parent_task_id, "parent task not set");
    let waiting = find_wait_children_execution(world, &parent_id).await;
    let waiting_start = str_field(&waiting, "inserted_at").to_string();
    let (child_id, child_start) = child_run_start(world, n).await;
    assert!(
        !waiting_start.is_empty(),
        "parent wait_children execution missing inserted_at: {waiting}"
    );
    assert!(
        waiting_start.as_str() <= child_start.as_str(),
        "expected parent to park (at {waiting_start}) before child {n} ({child_id}) starts (at {child_start})"
    );
}

#[then(expr = "the parent's work execution started after child {int} completed")]
pub async fn parent_work_started_after_child(world: &mut DaemonWorld, n: usize) {
    let parent_id = require(&world.parent_task_id, "parent task not set");
    let execs = list_task_executions(world, &parent_id).await;
    let work = execs
        .iter()
        .find(|e| step_name(e) == Some("work"))
        .unwrap_or_else(|| panic!("parent has no work execution: {execs:?}"));
    let work_start = str_field(work, "inserted_at").to_string();
    let (child_id, child_end) = child_run_end(world, n).await;
    assert!(
        !work_start.is_empty(),
        "parent work execution missing inserted_at: {work}"
    );
    assert!(
        child_end.as_str() <= work_start.as_str(),
        "expected parent work to start (at {work_start}) after child {n} ({child_id}) completes (at {child_end})"
    );
}

fn require(opt: &Option<String>, msg: &str) -> String {
    opt.as_ref().unwrap_or_else(|| panic!("{msg}")).clone()
}

fn step_name(exec: &serde_json::Value) -> Option<&str> {
    exec.get("step_name").and_then(|v| v.as_str())
}

fn str_field<'a>(exec: &'a serde_json::Value, key: &str) -> &'a str {
    exec.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn status_eq(exec: &serde_json::Value, expected: &str) -> bool {
    str_field(exec, "status").eq_ignore_ascii_case(expected)
}

pub(crate) fn mock_claude_envelope(world: &DaemonWorld, label: &str) -> String {
    let init_line = format!(r#"{{"type":"system","subtype":"init","session_id":"sess-{label}"}}"#);
    let result_line = format!(
        r#"{{"type":"result","subtype":"success","cost_usd":0.001,"duration_ms":5.0,"is_error":false,"result":"{label}-ok","session_id":"sess-{label}","usage":{{"input_tokens":1,"output_tokens":1}} }}"#
    );
    world
        .mock_response(label)
        .with_exit_code(0)
        .with_stdout_line(&init_line)
        .with_stdout_line(&result_line)
        .build()
        .expect("mock envelope builds")
}

async fn create_wait_children_workflow(world: &mut DaemonWorld, label: &str) -> String {
    let wf_id = world.create_workflow(&format!("{label}-wf"), &[]).await;

    let wait_id = world
        .add_step_ok(
            &wf_id,
            "wait_children",
            &[
                "--step-type",
                "wait_children",
                "--order",
                "0",
                "--harness",
                "claude",
            ],
        )
        .await;
    let work_id = world
        .add_step_ok(
            &wf_id,
            "work",
            &[
                "--model",
                "claude-sonnet-4-6",
                "--harness",
                "claude",
                "--order",
                "1",
            ],
        )
        .await;
    let finish_id = world
        .add_step_ok(
            &wf_id,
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

    world
        .update_step_ok(&wait_id, &["--transition-to", &work_id])
        .await;

    let envelope = mock_claude_envelope(world, &format!("{label}-work"));
    world
        .update_step_ok(
            &work_id,
            &["--prompt", &envelope, "--transition-to", &finish_id],
        )
        .await;

    wf_id
}

pub(crate) async fn create_task(
    world: &mut DaemonWorld,
    title: &str,
    parent: Option<&str>,
) -> String {
    let mut args = vec!["add", title];
    if let Some(p) = parent {
        args.extend(["--parent", p]);
    }
    world.run_vtb_ok(&args, "task add").await;
    let id = world
        .last_stdout
        .trim()
        .strip_prefix("Created task: ")
        .unwrap_or_else(|| panic!("unexpected task output: {}", world.last_stdout))
        .trim()
        .to_string();
    world.created_task_ids.push(id.clone());
    id
}

async fn fetch_task(world: &DaemonWorld, task_id: &str) -> serde_json::Value {
    let query = vertebrae_sacrum_client::client::with_fragments(
        vertebrae_sacrum_client::queries::tasks::GET_TASK,
        &[vertebrae_sacrum_client::queries::tasks::TASK_FIELDS],
    );
    world
        .graphql()
        .execute(&query, serde_json::json!({ "id": task_id }), "task")
        .await
        .expect("task query failed")
}

async fn list_task_executions(world: &DaemonWorld, task_id: &str) -> Vec<serde_json::Value> {
    let query = vertebrae_sacrum_client::client::with_fragments(
        vertebrae_sacrum_client::queries::executions::LIST_EXECUTIONS,
        &[vertebrae_sacrum_client::queries::executions::EXECUTION_FIELDS],
    );
    let resp: serde_json::Value = world
        .graphql()
        .execute(
            &query,
            serde_json::json!({ "task_id": task_id }),
            "step_executions",
        )
        .await
        .expect("list executions failed");
    resp.as_array().cloned().unwrap_or_default()
}

fn child_id(world: &DaemonWorld, n: usize) -> String {
    assert!(n >= 1, "child indices are 1-based");
    world
        .child_task_ids
        .get(n - 1)
        .unwrap_or_else(|| panic!("child {n} out of range: {:?}", world.child_task_ids))
        .clone()
}

async fn assert_all_tasks_completed(world: &DaemonWorld, ids: &[String], kind: &str) {
    for id in ids {
        let task = fetch_task(world, id).await;
        assert!(
            !str_field(&task, "completed_at").is_empty(),
            "{kind} {id} has no completed_at: {task}"
        );
    }
}

async fn assert_wait_children_status(
    world: &DaemonWorld,
    task_id: &str,
    expected: &str,
    label: &str,
) {
    let execs = list_task_executions(world, task_id).await;
    assert!(
        execs
            .iter()
            .any(|e| step_name(e) == Some("wait_children") && status_eq(e, expected)),
        "{label} has no wait_children execution with status={expected}: {execs:?}"
    );
}

async fn child_run_start(world: &DaemonWorld, n: usize) -> (String, String) {
    let id = child_id(world, n);
    let execs = list_task_executions(world, &id).await;
    let run = execs
        .iter()
        .find(|e| step_name(e) == Some("run"))
        .unwrap_or_else(|| panic!("child {n} ({id}) has no run execution: {execs:?}"));
    let inserted = str_field(run, "inserted_at");
    let updated = str_field(run, "updated_at");
    assert!(
        !inserted.is_empty() && !updated.is_empty(),
        "child {n} ({id}) execution missing timestamps: {run}"
    );
    (id, inserted.to_string())
}

async fn child_run_end(world: &DaemonWorld, n: usize) -> (String, String) {
    let id = child_id(world, n);
    let task = fetch_task(world, &id).await;
    let completed_at = str_field(&task, "completed_at").to_string();
    assert!(
        !completed_at.is_empty(),
        "child {n} ({id}) task has no completed_at: {task}"
    );
    (id, completed_at)
}

async fn find_wait_children_execution(world: &DaemonWorld, task_id: &str) -> serde_json::Value {
    let execs = list_task_executions(world, task_id).await;
    execs
        .iter()
        .find(|e| step_name(e) == Some("wait_children"))
        .unwrap_or_else(|| panic!("task {task_id} has no wait_children execution: {execs:?}"))
        .clone()
}

pub(crate) async fn wait_for_tasks_completed(
    world: &DaemonWorld,
    ids: &[String],
    timeout: Duration,
) {
    let deadline = Instant::now() + timeout;
    loop {
        let mut pending = None;
        for id in ids {
            if str_field(&fetch_task(world, id).await, "completed_at").is_empty() {
                pending = Some(id.clone());
                break;
            }
        }
        if pending.is_none() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out after {timeout:?} waiting for tasks {ids:?} (pending: {})",
            pending.unwrap_or_default()
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn wait_for_completed_step_execution(
    world: &DaemonWorld,
    task_id: &str,
    step_name_expected: &str,
    timeout: Duration,
) {
    let deadline = Instant::now() + timeout;
    loop {
        let execs = list_task_executions(world, task_id).await;
        if execs
            .iter()
            .any(|e| step_name(e) == Some(step_name_expected) && status_eq(e, "completed"))
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out after {timeout:?} waiting for completed {step_name_expected:?} on {task_id}: {execs:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn wait_for_waiting_execution(
    world: &DaemonWorld,
    task_id: &str,
    timeout: Duration,
) -> String {
    let deadline = Instant::now() + timeout;
    loop {
        let execs = list_task_executions(world, task_id).await;
        if let Some(id) = execs
            .iter()
            .find(|e| step_name(e) == Some("wait_children"))
            .and_then(|e| e.get("id"))
            .and_then(|v| v.as_str())
        {
            return id.to_string();
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for wait_children execution on {task_id}: {execs:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
