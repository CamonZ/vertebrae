use std::time::{Duration, Instant};

use cucumber::when;
use tokio::time::sleep;

use crate::DaemonWorld;

const DEFAULT_POLL_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) async fn set_prompt(world: &mut DaemonWorld, builder: daemon_acceptance::MockResponse) {
    let envelope = builder.build().expect("MockResponse envelope builds");
    let step_id = world.step_id.clone().expect("step not created");
    world
        .update_step_ok(&step_id, &["--prompt", &envelope])
        .await;
}

async fn script_stdout(world: &mut DaemonWorld, label: &str, lines: &[&str]) {
    let mut builder = world.mock_response(label).with_exit_code(0);
    for line in lines {
        builder = builder.with_stdout_line(*line);
    }
    set_prompt(world, builder).await;
}

#[when("the mock is scripted to succeed with full metrics")]
pub async fn script_success_with_metrics(world: &mut DaemonWorld) {
    script_stdout(
        world,
        "happy",
        &[
            r#"{"type":"system","subtype":"init","session_id":"sess-1"}"#,
            r#"{"type":"result","subtype":"success","cost_usd":0.00425,"duration_ms":1234.0,"is_error":false,"num_turns":2,"result":"computed-answer","session_id":"sess-1","total_cost_usd":0.00425,"usage":{"input_tokens":1500,"output_tokens":200} }"#,
        ],
    )
    .await;
}

#[when("the mock is scripted to exit non-zero with an error message")]
pub async fn script_failure(world: &mut DaemonWorld) {
    let builder = world
        .mock_response("failure")
        .with_exit_code(17)
        .with_stderr_line("mock-claude: scripted-failure");
    set_prompt(world, builder).await;
}

#[when("the mock is scripted to succeed without a result line")]
pub async fn script_success_without_result(world: &mut DaemonWorld) {
    script_stdout(
        world,
        "no-result",
        &[r#"{"type":"system","subtype":"init","session_id":"sess-nr"}"#],
    )
    .await;
}

#[when("the mock is scripted to emit three stream-json lines")]
pub async fn script_three_lines(world: &mut DaemonWorld) {
    script_stdout(
        world,
        "three-lines",
        &[
            r#"{"type":"system","subtype":"init","session_id":"sess-3"}"#,
            r#"{"type":"assistant","session_id":"sess-3","message":{"content":[{"type":"text","text":"intermediate"}] } }"#,
            r#"{"type":"result","subtype":"success","cost_usd":0.0,"duration_ms":1.0,"is_error":false,"result":"done","session_id":"sess-3","usage":{"input_tokens":1,"output_tokens":1} }"#,
        ],
    )
    .await;
}

#[when("the mock is scripted to succeed with only stderr output")]
pub async fn script_stderr_only(world: &mut DaemonWorld) {
    let builder = world
        .mock_response("stderr-only")
        .with_exit_code(0)
        .with_stderr_line("informational: nothing to report on stdout");
    set_prompt(world, builder).await;
}

#[when("the mock is scripted to exit with code 137")]
pub async fn script_exit_137(world: &mut DaemonWorld) {
    let builder = world.mock_response("sigkill").with_exit_code(137);
    set_prompt(world, builder).await;
}

#[when("the mock is scripted to emit malformed JSON inside a fence")]
pub async fn script_malformed_fence(world: &mut DaemonWorld) {
    script_stdout(
        world,
        "malformed-fence",
        &[r#"{"type":"result","subtype":"success","cost_usd":0.0,"duration_ms":1.0,"is_error":false,"result":"Here:\n```json\n{not valid}\n```","session_id":"sess-bad","usage":{"input_tokens":1,"output_tokens":1} }"#],
    )
    .await;
}

#[when("the mock emits valid fenced JSON with surrounding prose")]
pub async fn script_valid_fence_with_prose(world: &mut DaemonWorld) {
    script_stdout(
        world,
        "prose-fence",
        &[r#"{"type":"result","subtype":"success","cost_usd":0.0,"duration_ms":1.0,"is_error":false,"result":"Some preamble.\n\n```json\n{\"answer\":\"ok\"}\n```\n\nTrailing thoughts.","session_id":"sess-prose","usage":{"input_tokens":1,"output_tokens":1} }"#],
    )
    .await;
}

#[when("the mock emits structured JSON output")]
pub async fn script_structured_json_output(world: &mut DaemonWorld) {
    script_stdout(
        world,
        "structured-output",
        &[r#"{"type":"result","subtype":"success","cost_usd":0.0,"duration_ms":1.0,"is_error":false,"result":"computed answer","structured_output":{"answer":"ok"},"session_id":"sess-structured","usage":{"input_tokens":1,"output_tokens":1} }"#],
    )
    .await;
}

#[when("the mock is scripted to emit output that violates the schema")]
pub async fn script_schema_violation(world: &mut DaemonWorld) {
    script_stdout(
        world,
        "schema",
        &[r#"{"type":"result","subtype":"success","cost_usd":0.0,"duration_ms":10.0,"is_error":false,"result":"not-valid-json","session_id":"sess-1","usage":{"input_tokens":1,"output_tokens":1} }"#],
    )
    .await;
}

#[when("the mock is scripted to succeed with an empty result")]
pub async fn script_empty_result(world: &mut DaemonWorld) {
    script_stdout(
        world,
        "empty-result",
        &[
            r#"{"type":"system","subtype":"init","session_id":"sess-empty"}"#,
            r#"{"type":"result","subtype":"success","cost_usd":0.0,"duration_ms":1.0,"is_error":false,"result":"","session_id":"sess-empty","usage":{"input_tokens":1,"output_tokens":1} }"#,
        ],
    )
    .await;
}

#[when(expr = "the mock is scripted to sleep {int} milliseconds")]
pub async fn script_sleep(world: &mut DaemonWorld, ms: u64) {
    let builder = world
        .mock_response("cancel")
        .with_exit_code(0)
        .with_stdout_line(r#"{"type":"system","subtype":"init","session_id":"sess-cancel"}"#)
        .with_stdout_pause(ms)
        .with_stdout_line(r#"{"type":"result","subtype":"success","cost_usd":0.0,"duration_ms":1.0,"is_error":false,"result":"done","session_id":"sess-cancel","usage":{"input_tokens":1,"output_tokens":1} }"#);
    set_prompt(world, builder).await;
}

#[when("I start a TaskRun")]
pub async fn start_task_run(world: &mut DaemonWorld) {
    let task_id = world.task_id.clone().expect("task not created");
    world
        .run_vtb_ok(&["start-taskrun", &task_id], "vtb start-taskrun")
        .await;

    let deadline = Instant::now() + DEFAULT_POLL_TIMEOUT;
    let execution_id = loop {
        match world.latest_execution_id(&task_id).await {
            Ok(id) => break id,
            Err(error) if error == "no step_executions for task" && Instant::now() < deadline => {
                sleep(Duration::from_millis(100)).await;
            }
            Err(error) => panic!("could not resolve execution id after TaskRun start: {error}"),
        }
    };
    world.execution_id = Some(execution_id);
}

#[when(expr = "I wait for the execution to reach status {string}")]
pub async fn wait_for_status(world: &mut DaemonWorld, target: String) {
    let execution_id = world
        .execution_id
        .clone()
        .expect("no execution id recorded");
    let result = world
        .poll_execution(&execution_id, &[&target], DEFAULT_POLL_TIMEOUT)
        .await
        .expect("polling did not observe target status");
    world.last_execution = Some(result);
}
