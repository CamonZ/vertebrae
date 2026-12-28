//! Live delivery and later reads of a run's logs through the local API.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use cucumber::{gherkin::Step, given, then, when};
use daemon_acceptance::{StreamedUsage, StreamingMock};
use serde_json::{Value, json};
use vertebrae_core::execution_service::RunLogPage;
use vertebrae_core::session::UpdateSemantics;
use vertebrae_core::{ExecutionStatus, StepExecution, TaskRunTrace, TokenUsage};
use vertebrae_daemon::local_server::{LocalServerRequest, LocalServerResult, WsEventPayload};
use vertebrae_sacrum_realtime::types::SessionLogChangedPayload;

use super::execute::{connect as connect_steps, create_execute_step, create_step, create_workflow};
use super::local_api::{connect, ok};
use crate::DaemonWorld;
use crate::support::local_api::{LocalApiClient, projected};
use crate::support::run_logs::{
    LogRecord, check_delivery, check_settled, check_stream, rendered_records, texts,
};

const LOG_LIMIT: Duration = Duration::from_secs(30);
const READ_INTERVAL: Duration = Duration::from_millis(100);
/// Page size the daemon requests from Sacrum.
const PAGE_SIZE: usize = 50;

#[derive(Default)]
pub struct RunLogState {
    /// Log events of the followed execution, in arrival order.
    live: Vec<LogRecord>,
    /// The latest read of its log pages, oldest first.
    stored: Vec<LogRecord>,
    /// The entries last compared with `live` and `stored`.
    expected: Vec<(String, String)>,
    release_file: Option<PathBuf>,
    stream: Option<Stream>,
}

struct Stream {
    mock: StreamingMock,
    fragments: [String; 3],
    usage: StreamedUsage,
}

impl RunLogState {
    fn stream(&self) -> &Stream {
        self.stream.as_ref().expect("a streaming mock is scripted")
    }
}

/// Everything a client can read about the followed run.
struct RunRead {
    /// Oldest page first, and oldest record first within a page.
    pages: Vec<Vec<LogRecord>>,
    paged_executions: Vec<StepExecution>,
    trace: TaskRunTrace,
    trace_records: Vec<LogRecord>,
    execution: StepExecution,
}

fn execution_id(world: &DaemonWorld) -> String {
    world.execution_id.clone().expect("a TaskRun was started")
}

/// Move the log events of the execution from the connection to `live` until
/// `complete` accepts them.
async fn receive_live(
    world: &mut DaemonWorld,
    waiting_for: &str,
    complete: impl Fn(&[LogRecord]) -> bool,
) {
    let project_id = world.project_id.clone().expect("project configured");
    let execution_id = execution_id(world);
    let log_event = |event: &WsEventPayload| {
        ["session-log-created-event", "session-log-updated-event"]
            .iter()
            .find_map(|name| projected::<SessionLogChangedPayload>(event, name))
            .filter(|change| {
                change.scope.project_id == project_id && change.step_execution_id == execution_id
            })
    };
    let deadline = Instant::now() + LOG_LIMIT;
    // A reply follows the events queued before it, so repeats already sent
    // are read along with the records being waited for.
    ok(world
        .local_api
        .client()
        .rpc(LocalServerRequest::Health)
        .await);
    while world.local_api.client().has_buffered_event(log_event) || !complete(&world.run_logs.live)
    {
        let change = ok(world
            .local_api
            .client()
            .wait_for_event(
                waiting_for,
                deadline.saturating_duration_since(Instant::now()),
                log_event,
            )
            .await);
        let log = change.session_log.expect("log events carry their log");
        world
            .run_logs
            .live
            .push(LogRecord::parse(change.log_id, &log.content));
    }
}

async fn read_run(world: &DaemonWorld) -> RunRead {
    let endpoint = ok(world.standalone_daemon().local_api_endpoint().await);
    let mut client = ok(LocalApiClient::connect(&endpoint).await);
    let task_id = world.task_id.clone().expect("task created");
    let LocalServerResult::TaskRuns(runs) = ok(client
        .rpc(LocalServerRequest::GetTaskRuns { task_id })
        .await)
    else {
        panic!("GetTaskRuns did not return runs");
    };
    let [run] = runs.as_slice() else {
        panic!("expected one TaskRun, found {}", runs.len());
    };
    let run_id = run.id.to_string();
    let execution_id = execution_id(world);

    // Read before the logs: they no longer change if it has finished.
    let LocalServerResult::Execution(Some(execution)) = ok(client
        .rpc(LocalServerRequest::GetExecution {
            execution_id: execution_id.clone(),
        })
        .await)
    else {
        panic!("GetExecution did not return an execution");
    };

    let mut pages = Vec::new();
    let mut paged_executions = Vec::new();
    for page in read_pages(&mut client, &run_id).await {
        let mut records = Vec::new();
        for entry in page.entries.into_iter().rev() {
            let log = entry.session_log;
            assert_eq!(log.step_execution_id.to_string(), execution_id);
            let content = log.content.expect("small logs are returned in full");
            records.push(LogRecord::parse(log.id.to_string(), &content));
            paged_executions.push(entry.step_execution);
        }
        pages.insert(0, records);
    }

    let LocalServerResult::TaskRunTrace(trace) = ok(client
        .rpc(LocalServerRequest::GetTaskRunTrace { run_id })
        .await)
    else {
        panic!("GetTaskRunTrace did not return a trace");
    };
    let trace_records = trace
        .session_logs
        .iter()
        .map(|log| {
            assert_eq!(log.step_execution_id.to_string(), execution_id);
            let id = log.id.expect("stored logs have an ID");
            LogRecord::parse(id.to_string(), &log.content)
        })
        .collect();
    RunRead {
        pages,
        paged_executions,
        trace,
        trace_records,
        execution,
    }
}

/// Every log page of a run, newest first.
async fn read_pages(client: &mut LocalApiClient, run_id: &str) -> Vec<RunLogPage> {
    let mut pages: Vec<RunLogPage> = Vec::new();
    let mut before = None;
    loop {
        let request = LocalServerRequest::GetRunLogPage {
            run_id: run_id.to_string(),
            before: before.clone(),
        };
        let LocalServerResult::RunLogPage(page) = ok(client.rpc(request).await) else {
            panic!("GetRunLogPage did not return a page");
        };
        assert_eq!(page.task_run.id.to_string(), run_id);
        assert!(page.entries.len() <= PAGE_SIZE, "oversized log page");
        let next = page.has_more.then(|| {
            assert_eq!(
                page.entries.len(),
                PAGE_SIZE,
                "a page before the last is short"
            );
            page.next_cursor.clone().expect("more pages have a cursor")
        });
        assert!(
            next.is_none() || pages.iter().all(|page| page.next_cursor != next),
            "a page cursor repeats"
        );
        pages.push(page);
        match next {
            Some(cursor) => before = Some(cursor),
            None => return pages,
        }
    }
}

/// Read the run into `stored` and check that its trace holds the same rows.
/// Records of an unfinished execution may be stored between or after the reads,
/// so those repeat until storage catches up. A finished one gets a single read.
async fn store_run(world: &mut DaemonWorld) -> RunRead {
    let deadline = Instant::now() + LOG_LIMIT;
    loop {
        let read = read_run(world).await;
        let stored = read.pages.concat();
        match check_settled(&world.run_logs.live, &stored, &read.trace_records) {
            Ok(()) => {
                world.run_logs.stored = stored;
                return read;
            }
            Err(_)
                if read.execution.status == ExecutionStatus::InProgress
                    && Instant::now() < deadline =>
            {
                tokio::time::sleep(READ_INTERVAL).await;
            }
            Err(error) => panic!("{error}"),
        }
    }
}

async fn check_entries(world: &mut DaemonWorld, expected: Vec<(String, String)>) -> RunRead {
    let count = expected.len();
    receive_live(world, "log events of the execution", |live| {
        live.len() >= count
    })
    .await;
    let read = store_run(world).await;
    let logs = &world.run_logs;
    check_delivery(&logs.live, &logs.stored, &expected).unwrap_or_else(|error| panic!("{error}"));
    world.run_logs.expected = expected;
    read
}

fn table_entries(step: &Step) -> Vec<(String, String)> {
    let table = step.table.as_ref().expect("a table of entries");
    table
        .rows
        .iter()
        .map(|row| (row[0].clone(), row[1].clone()))
        .collect()
}

async fn execute_workflow(world: &mut DaemonWorld, script: &str, schema: Value) {
    let workflow_id = create_workflow(world).await;
    let run = create_execute_step(world, &workflow_id, "run", 0, script, schema).await;
    let finish = create_step(world, &workflow_id, "finish", "finish", 1, Value::Null).await;
    connect_steps(world, &run, &finish).await;
    world.step_id = Some(run);
}

#[given("an execute step that logs around a held command")]
async fn held_command(world: &mut DaemonWorld) {
    std::fs::create_dir_all(&world.capture_dir).expect("fixture directory");
    let release_file = world.capture_dir.join("execute-release");
    let script = format!(
        r#"
            vtb::log::info("execute-info");
            let result = vtb::cmd::run("sh", [], #{{
                stdin: "printf 'execute-stdout\\n'; for i in $(seq 60); do if test -f {}; then printf final-line; printf execute-stderr >&2; exit 3; fi; sleep 1; done; exit 99"
            }});
            vtb::log::info("execute-done");
            result
        "#,
        release_file.display()
    );
    let schema = json!({
        "type": "object",
        "required": ["exit_code", "stdout", "stderr"],
        "properties": {
            "exit_code": {"const": 3},
            "stdout": {"const": "execute-stdout\nfinal-line"},
            "stderr": {"const": "execute-stderr"}
        }
    });
    execute_workflow(world, &script, schema).await;
    world.run_logs.release_file = Some(release_file);
}

#[given(expr = "an execute step that logs {string} twice")]
async fn equal_messages(world: &mut DaemonWorld, message: String) {
    let script = format!("vtb::log::info(\"{message}\");\nvtb::log::info(\"{message}\");\ntrue");
    execute_workflow(world, &script, json!({"const": true})).await;
}

#[given(expr = "an execute step that logs {int} pairs of equal messages and a last one")]
async fn message_pairs(world: &mut DaemonWorld, pairs: usize) {
    let script = format!(
        r#"
            for index in 0..{pairs} {{
                vtb::log::info("pair-" + index);
                vtb::log::info("pair-" + index);
            }}
            vtb::log::info("last");
            true
        "#
    );
    execute_workflow(world, &script, json!({"const": true})).await;
    world.run_logs.expected = (0..pairs)
        .flat_map(|index| [format!("pair-{index}"), format!("pair-{index}")])
        .chain(["last".to_string()])
        .map(|message| ("text".to_string(), message))
        .collect();
}

#[given(
    expr = "the {string} mock streams {string}, {string} and {string} reporting {int} input, {int} cached and {int} output tokens"
)]
#[allow(clippy::too_many_arguments)]
async fn streaming_mock(
    world: &mut DaemonWorld,
    harness: String,
    first: String,
    second: String,
    third: String,
    input: u64,
    cached: u64,
    output: u64,
) {
    let fragments = [format!("{first} "), format!("{second} "), third];
    let usage = StreamedUsage {
        input,
        cached,
        output,
    };
    // Outline examples share a scenario name, and fixtures are named after it.
    let response = world.mock_response(&format!("stream-{harness}"));
    let mock = StreamingMock::new(response, &harness, &fragments, usage);
    let step_id = world.step_id.clone().expect("step created");
    world
        .update_step_ok(&step_id, &["--prompt", mock.prompt()])
        .await;
    world.run_logs.stream = Some(Stream {
        mock,
        fragments,
        usage,
    });
}

#[when("I follow the run logs over the local API")]
async fn follow_logs(world: &mut DaemonWorld) {
    connect(world).await;
    ok(world.local_api.client().subscribe_realtime().await);
}

#[when("I release the held command")]
async fn release_command(world: &mut DaemonWorld) {
    let path = world.run_logs.release_file.as_ref().expect("held command");
    std::fs::write(path, "").expect("release the command");
}

#[when("I release the first streamed text")]
async fn release_first(world: &mut DaemonWorld) {
    world.run_logs.stream().mock.release_first();
}

#[when("I release the remaining streamed text")]
async fn release_remaining(world: &mut DaemonWorld) {
    world.run_logs.stream().mock.release_remaining();
}

#[then("the unfinished execution has delivered and stored exactly:")]
async fn unfinished_entries(world: &mut DaemonWorld, step: &Step) {
    let read = check_entries(world, table_entries(step)).await;
    assert_eq!(read.execution.status, ExecutionStatus::InProgress);
}

#[then("the finished execution has delivered and stored exactly:")]
async fn finished_entries(world: &mut DaemonWorld, step: &Step) {
    let read = check_entries(world, table_entries(step)).await;
    assert_eq!(read.execution.status, ExecutionStatus::Completed);
}

#[then("the finished execution has delivered and stored every message in order")]
async fn finished_messages(world: &mut DaemonWorld) {
    let expected = world.run_logs.expected.clone();
    let read = check_entries(world, expected).await;
    assert_eq!(read.execution.status, ExecutionStatus::Completed);
}

#[then("a page boundary separates two equal messages")]
async fn boundary_separates_equal(world: &mut DaemonWorld) {
    let pages = read_run(world).await.pages;
    let sizes: Vec<_> = pages.iter().map(Vec::len).collect();
    assert_eq!(sizes, [21, PAGE_SIZE, PAGE_SIZE]);
    let split = pages.windows(2).any(|pair| {
        let older = texts(&pair[0], UpdateSemantics::Snapshot);
        let newer = texts(&pair[1], UpdateSemantics::Snapshot);
        older.last() == newer.first()
    });
    assert!(split, "no page boundary falls between equal messages");
}

#[then("no delivered or stored record contains the command's output")]
async fn output_is_excluded(world: &mut DaemonWorld) {
    let logs = &world.run_logs;
    for record in logs.live.iter().chain(&logs.stored) {
        let content = serde_json::to_string(&record.event).expect("events serialize");
        for output in ["execute-stdout", "final-line", "execute-stderr"] {
            assert!(
                !content.contains(output),
                "log {} contains {output:?}",
                record.log_id
            );
        }
    }
}

/// Assert that `accepts` takes the observed `records` and refuses them with
/// any single record dropped or repeated.
fn assert_exact(records: &[LogRecord], accepts: impl Fn(&[LogRecord]) -> bool) {
    assert!(accepts(records), "the observed records are rejected");
    for index in 0..records.len() {
        let mut missing = records.to_vec();
        let record = missing.remove(index);
        assert!(!accepts(&missing), "record {index} can go missing");

        let mut repeated = records.to_vec();
        repeated.insert(index, record.clone());
        assert!(!accepts(&repeated), "record {index} can repeat");

        // The same content stored or sent again as a new, later record.
        let mut copy = record;
        copy.log_id = uuid::Uuid::new_v4().to_string();
        copy.event.event_id = copy.log_id.clone().into();
        copy.event.sequence = records.last().map_or(0, |last| last.event.sequence) + 1;
        let mut copied = records.to_vec();
        copied.push(copy);
        assert!(!accepts(&copied), "record {index} can be duplicated");
    }
}

/// Assert that reads taken before every record was stored are refused, whether
/// the pages and trace differ or both miss the same records.
fn assert_settling(logs: &RunLogState) {
    let settled = |paged: &[LogRecord], traced: &[LogRecord]| {
        check_settled(&logs.live, paged, traced).is_ok()
    };
    let stored = &logs.stored;
    assert!(settled(stored, stored), "the observed reads are rejected");
    for count in 0..stored.len() {
        let partial = &stored[..count];
        assert!(!settled(partial, stored), "pages can miss records");
        assert!(!settled(stored, partial), "the trace can miss records");
        assert!(!settled(partial, partial), "both can miss live records");
    }
}

#[then("the delivery check fails for any missing, repeated or changed record")]
async fn delivery_check_is_strict(world: &mut DaemonWorld) {
    let logs = &world.run_logs;
    let accepts = |live: &[LogRecord], stored: &[LogRecord]| {
        check_delivery(live, stored, &logs.expected).is_ok()
    };
    assert_exact(&logs.live, |live| accepts(live, &logs.stored));
    assert_exact(&logs.stored, |stored| accepts(&logs.live, stored));
    for index in 1..logs.stored.len() {
        let mut swapped = logs.stored.clone();
        swapped.swap(index - 1, index);
        assert!(!accepts(&logs.live, &swapped), "stored order is unchecked");
    }
    let mut changed = logs.stored.clone();
    changed[0].event.payload = changed[2].event.payload.clone();
    assert!(!accepts(&logs.live, &changed), "stored text is unchecked");
    assert_settling(logs);
}

#[then("only the first text delta is delivered and no text is stored")]
async fn first_delta_only(world: &mut DaemonWorld) {
    receive_live(world, "the first text delta", |live| {
        !texts(live, UpdateSemantics::Delta).is_empty()
    })
    .await;
    let read = store_run(world).await;
    assert_eq!(read.execution.status, ExecutionStatus::InProgress);
    receive_live(world, "log events", |_| true).await;
    let logs = &world.run_logs;
    assert_eq!(
        texts(&logs.live, UpdateSemantics::Delta),
        [logs.stream().fragments[0].as_str()]
    );
    for semantics in [UpdateSemantics::Delta, UpdateSemantics::Snapshot] {
        assert!(texts(&logs.stored, semantics).is_empty());
    }
    assert!(texts(&logs.live, UpdateSemantics::Snapshot).is_empty());
}

#[then("the deltas are delivered in order and the final text is stored once")]
async fn stream_is_exact(world: &mut DaemonWorld) {
    let read = store_run(world).await;
    assert_eq!(read.execution.status, ExecutionStatus::Completed);
    let stored = world.run_logs.stored.clone();
    receive_live(world, "a live event for every stored log", |live| {
        stored
            .iter()
            .all(|row| live.iter().any(|record| record.log_id == row.log_id))
    })
    .await;
    let logs = &world.run_logs;
    check_stream(&logs.live, &logs.stored, &logs.stream().fragments)
        .unwrap_or_else(|error| panic!("{error}"));
}

#[then("the log pages, trace and execution report the streamed usage")]
async fn usage_is_reported(world: &mut DaemonWorld) {
    let usage = world.run_logs.stream().usage;
    let expected = TokenUsage::new(usage.input, usage.output).with_cache_read(usage.cached);
    let read = read_run(world).await;
    let traced = read
        .trace
        .step_executions
        .iter()
        .find(|execution| execution.id == read.execution.id)
        .expect("the trace includes the execution");
    assert!(!read.paged_executions.is_empty());
    for execution in read
        .paged_executions
        .iter()
        .chain([traced, &read.execution])
    {
        assert_eq!(execution.id, read.execution.id);
        assert_eq!(execution.token_usage.as_ref(), Some(&expected));
    }
}

#[then("the stream check fails for any missing or repeated record or stored text delta")]
async fn stream_check_is_strict(world: &mut DaemonWorld) {
    let logs = &world.run_logs;
    let fragments = &logs.stream().fragments;
    let accepts =
        |live: &[LogRecord], stored: &[LogRecord]| check_stream(live, stored, fragments).is_ok();
    let is_text = |record: &LogRecord| record.event.payload.event_type() == "text";
    assert_exact(&logs.live, |live| accepts(live, &logs.stored));
    assert_exact(&logs.stored, |stored| accepts(&logs.live, stored));
    let delta = logs
        .live
        .iter()
        .find(|record| is_text(record) && record.event.semantics == UpdateSemantics::Delta)
        .expect("a live delta");
    let mut stored = logs.stored.clone();
    stored.push(delta.clone());
    assert!(!accepts(&logs.live, &stored), "stored deltas are unchecked");
    assert_settling(logs);
}

/// Keeps the frontend's rendering tests on records the daemon really delivers.
#[then(expr = "the records match the {string} fixture that the desktop app's tests render")]
async fn matches_rendered_fixture(world: &mut DaemonWorld, name: String) {
    let fixture = match name.as_str() {
        "execute" => include_str!("../../../gui/src/test/fixtures/runLogs.execute.json"),
        "equal-messages" => {
            include_str!("../../../gui/src/test/fixtures/runLogs.equal-messages.json")
        }
        "claude" => include_str!("../../../gui/src/test/fixtures/runLogs.claude.json"),
        "codex" => include_str!("../../../gui/src/test/fixtures/runLogs.codex.json"),
        other => panic!("unknown run log fixture {other:?}"),
    };
    let fixture: Value = serde_json::from_str(fixture).expect("fixtures are JSON");
    let execution = read_run(world).await.execution;
    let logs = &world.run_logs;
    let delivered = json!({
        "output": execution.output,
        "token_usage": execution.token_usage,
        "records": rendered_records(&logs.live, &logs.stored),
    });
    assert!(
        delivered == fixture,
        "update runLogs.{name}.json if this change is intended; delivered {delivered:#}"
    );
}
