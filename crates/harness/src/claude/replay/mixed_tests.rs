//! Bounded newest pages of mixed-record transcripts, checked against full
//! normalization of the same revision.

use std::{cell::Cell, fs, time::Instant};

use hegel::{HealthCheck, TestCase, generators as gs};
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};
use vertebrae_core::session::{HarnessEventV1, ProviderResumeId, StreamId};

use super::*;

const MIB: usize = 1024 * 1024;

thread_local! {
    static WORK: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

/// Count transcript bytes read and records decoded on this thread.
pub(super) fn count_work(bytes: usize, records: usize) {
    WORK.with(|work| {
        let (total_bytes, total_records) = work.get();
        work.set((total_bytes + bytes, total_records + records));
    });
}

/// One transcript under its own Claude home, so every replay cache is cold.
struct Fixture {
    _home: TempDir,
    adapter: ClaudeTranscriptReplay,
    request: TranscriptReplayRequest,
}

impl Fixture {
    fn new(records: &[Value]) -> Self {
        let body: String = records.iter().map(|record| format!("{record}\n")).collect();
        Self::from_body(&body)
    }

    fn from_body(body: &str) -> Self {
        let home = tempdir().unwrap();
        let project = PathBuf::from("/workspace/mixed");
        let directory = home
            .path()
            .join(".claude/projects")
            .join(claude_project_dir_name(&project));
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("mixed.jsonl"), body).unwrap();
        Self {
            adapter: ClaudeTranscriptReplay::new(Some(home.path().to_path_buf())),
            _home: home,
            request: TranscriptReplayRequest {
                provider_resume_id: ProviderResumeId::new("mixed"),
                stream_id: StreamId::new("replay/mixed"),
                project_path: Some(project),
                created_at: None,
            },
        }
    }

    fn page(&self, cursor: Option<String>, limit: usize) -> TranscriptReplayPage {
        self.adapter
            .replay_page(
                &self.request,
                &TranscriptReplayPageRequest {
                    cursor,
                    limit: Some(limit),
                },
            )
            .unwrap()
            .unwrap()
    }

    /// Page as the GUI does until events arrive, returning how many pages it took.
    fn first_nonempty_page(&self, limit: usize) -> (TranscriptReplayPage, usize) {
        let mut page = self.page(None, limit);
        let mut pages = 1;
        while page.events.is_empty() && page.next_cursor.is_some() {
            page = self.page(page.next_cursor, limit);
            pages += 1;
        }
        (page, pages)
    }

    fn full(&self) -> Vec<HarnessEventV1> {
        self.adapter
            .replay(&self.request)
            .unwrap()
            .unwrap()
            .events
            .clone()
    }
}

fn block(message: &str, block: Value) -> Value {
    json!({"type": "assistant", "message": {"id": message, "content": [block]},
        "timestamp": "2026-01-01T00:00:00Z"})
}

fn text(message: &str, text: &str) -> Value {
    block(message, json!({"type": "text", "text": text}))
}

fn tool_use(message: &str, id: &str, name: &str, input: Value) -> Value {
    block(
        message,
        json!({"type": "tool_use", "id": id, "name": name, "input": input}),
    )
}

fn edit(message: &str, id: &str) -> Value {
    tool_use(
        message,
        id,
        "Edit",
        json!({"file_path": "a.rs", "old_string": "a", "new_string": "b"}),
    )
}

fn tool_result(id: &str, output: &str) -> Value {
    json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": id, "content": output}
    ]}, "timestamp": "2026-01-01T00:00:01Z"})
}

fn human(text: &str) -> Value {
    json!({"type": "user", "uuid": format!("u-{text}"), "message": {"content": text},
        "timestamp": "2026-01-01T00:00:02Z"})
}

/// Turns shaped like Claude Code's durable JSONL: one block per assistant
/// record, large tool results, and interleaved attachment and system records.
fn mixed_history(target_bytes: usize) -> String {
    let mut body = String::with_capacity(target_bytes + 128 * 1024);
    let mut turn = 0;
    while body.len() < target_bytes {
        let mut records = vec![
            human(&format!("prompt {turn}")),
            json!({"type": "attachment", "attachment": {"type": "file", "content": "a".repeat(2_500)}}),
        ];
        for step in 0..6 {
            let message = format!("msg-{turn}-{step}");
            let tool = format!("tool-{turn}-{step}");
            records.extend([
                block(&message, json!({"type": "thinking", "thinking": "t".repeat(400)})),
                text(&message, &format!("reply {turn}.{step}")),
                edit(&message, &tool),
                tool_result(&tool, &"r".repeat(if step == 0 { 60_000 } else { 6_000 })),
                json!({"type": "attachment", "attachment": {"type": "hook", "content": "h".repeat(1_500)}}),
                json!({"type": "last-prompt", "lastPrompt": "p".repeat(200)}),
            ]);
        }
        records.push(json!({"type": "system", "subtype": "stop_hook_summary", "hookCount": 1}));
        for record in records {
            body.push_str(&record.to_string());
            body.push('\n');
        }
        turn += 1;
    }
    body
}

/// Records that push whatever precedes them out of every bounded window.
fn padding() -> Vec<Value> {
    (0..12)
        .map(|index| tool_result(&format!("pad-{index}"), &"x".repeat(100_000)))
        .collect()
}

fn padded(before: Vec<Value>, tail: Vec<Value>) -> Fixture {
    let mut records = before;
    records.extend(padding());
    records.extend(tail);
    Fixture::new(&records)
}

/// Page to the start, requiring progress, and return events in source order.
fn all_pages(fixture: &Fixture, limit: usize, event_count: usize) -> Vec<HarnessEventV1> {
    let mut events = Vec::new();
    let mut cursor = None;
    let mut empty_pages = 0;
    for _ in 0..event_count + 2 {
        let page = fixture.page(cursor.clone(), limit);
        assert_eq!(page.has_more, page.next_cursor.is_some());
        assert!(page.events.len() <= limit);
        empty_pages += usize::from(page.events.is_empty());
        assert!(empty_pages <= 1, "only the first page may defer");
        events.splice(0..0, page.events);
        if page.next_cursor.is_none() {
            return events;
        }
        assert_ne!(page.next_cursor, cursor, "cursor did not advance");
        cursor = page.next_cursor;
    }
    panic!("paging did not terminate");
}

/// Every page and the whole bounded tail must match full normalization.
fn assert_matches_full_replay(fixture: &Fixture, limit: usize) {
    // The tail and newest page never use the normalized replay cache.
    let tail = fixture
        .adapter
        .read_tail(&fixture.request, Some(limit))
        .unwrap();
    let full = fixture.full();
    let tail = sequence_replay_drafts(&claude_projection_key(&fixture.request), tail.drafts);
    assert_eq!(tail, full[full.len() - tail.len()..], "bounded tail");
    assert_eq!(all_pages(fixture, limit, full.len()), full, "joined pages");
}

fn texts(events: &[HarnessEventV1]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match &event.payload {
            HarnessEventPayloadV1::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn mixed_history_shows_messages_without_reading_the_whole_transcript() {
    let body = mixed_history(11 * MIB);
    let total_records = body.lines().count();
    let fixture = Fixture::from_body(&body);

    WORK.set((0, 0));
    let (page, pages) = fixture.first_nonempty_page(200);
    let (bytes, records) = WORK.get();

    assert_eq!(pages, 1);
    assert!(!texts(&page.events).is_empty());
    assert!(bytes <= tail_read_budget(200), "read {bytes} bytes");
    assert!(
        records * 10 < total_records,
        "decoded {records} of {total_records} records"
    );
    assert_matches_full_replay(&fixture, 200);
}

#[test]
fn tail_starts_after_a_tool_result_whose_call_is_outside_the_window() {
    let fixture = padded(
        vec![human("start"), edit("m1", "spanning")],
        vec![
            tool_result("spanning", "edited"),
            text("m2", "first"),
            text("m3", "second"),
            edit("m3", "inside"),
            tool_result("inside", "edited"),
        ],
    );
    let page = fixture.page(None, 200);
    assert_eq!(texts(&page.events), ["second"]);
    let changes = |events: &[HarnessEventV1], id: &str| {
        events
            .iter()
            .filter(|event| {
                matches!(&event.payload, HarnessEventPayloadV1::FileChange(change)
                    if change.tool_call_id.as_ref().is_some_and(|call| call.as_str() == id))
            })
            .count()
    };
    assert_eq!(changes(&page.events, "inside"), 2);
    let all = all_pages(&fixture, 200, 1_000);
    assert_eq!(changes(&all, "spanning"), 2);
    assert_matches_full_replay(&fixture, 200);
}

/// Shrunk from `bounded_pages_match_full_normalization`.
#[test]
fn reused_tool_call_id_does_not_complete_an_earlier_file_change() {
    let fixture = padded(
        vec![edit("m0", "reused")],
        vec![
            text("m1", "one"),
            tool_use("m2", "reused", "Bash", json!({"command": "ls"})),
            tool_result("reused", "output"),
            text("m3", "two"),
        ],
    );
    assert_eq!(texts(&fixture.page(None, 200).events), ["two"]);
    assert_matches_full_replay(&fixture, 200);
}

#[test]
fn tail_keeps_block_positions_of_a_message_split_by_the_window() {
    let fixture = padded(
        vec![text("split", "one")],
        vec![
            text("split", "two"),
            text("split", "three"),
            text("m2", "next"),
        ],
    );
    let page = fixture.page(None, 200);
    assert_eq!(texts(&page.events), ["next"]);
    assert_matches_full_replay(&fixture, 200);
}

#[test]
fn short_window_without_messages_is_read_once_more_before_deferring() {
    let mut records = padding();
    records.extend([text("m1", "one"), text("m2", "visible")]);
    records.push(tool_result("big", &"x".repeat(500_000)));
    let fixture = Fixture::new(&records);

    WORK.set((0, 0));
    let page = fixture.page(None, 200);
    assert_eq!(WORK.get().0, tail_read_budget(200) + MAX_TAIL_READ_BYTES);
    // The oversized result's call is unknown, so nothing after it is safe.
    assert!(page.events.is_empty() && page.has_more);

    records.insert(records.len() - 1, edit("m2", "big"));
    let fixture = Fixture::new(&records);
    let page = fixture.page(None, 200);
    assert_eq!(texts(&page.events), ["visible"]);
    assert_matches_full_replay(&fixture, 200);
}

#[test]
fn unsafe_tails_defer_to_full_normalization() {
    let stream = json!({"type": "stream_event", "event": {"type": "message_start",
        "message": {"id": "live"}}});
    let child = json!({"type": "assistant", "agentId": "child", "parent_tool_use_id": "spawn",
        "message": {"id": "c", "content": [{"type": "text", "text": "child"}]}});
    for tail in [
        vec![stream, text("m1", "one"), text("m2", "two")],
        vec![text("m1", "one"), text("m2", "two"), child],
        vec![
            text("m1", "one"),
            text("m2", "two"),
            tool_result("spanning", "done"),
        ],
        vec![
            json!({"type": "attachment"}),
            json!({"type": "last-prompt"}),
        ],
    ] {
        let fixture = padded(
            vec![
                json!({"type": "system", "subtype": "init", "session_id": "mixed"}),
                tool_use("m0", "spawn", "Agent", json!({"prompt": "go"})),
                edit("m0", "spanning"),
            ],
            tail,
        );
        let page = fixture.page(None, 200);
        assert!(page.events.is_empty() && page.has_more);
        assert_matches_full_replay(&fixture, 200);
    }
}

#[test]
fn task_notification_opens_each_continuation_without_labelling_later_turns() {
    let notification = || {
        json!({"type": "system", "subtype": "task_notification", "task_id": "bg",
            "status": "completed"})
    };
    let init = json!({"type": "system", "subtype": "init", "session_id": "mixed"});
    let fixture = padded(
        vec![init, notification(), text("m0", "continued")],
        vec![
            text("m1", "one"),
            text("m2", "two"),
            notification(),
            text("m3", "continued again"),
            text("m4", "newest"),
        ],
    );
    let full = fixture.full();
    let turns = full
        .iter()
        .filter(|event| matches!(event.payload, HarnessEventPayloadV1::TurnStarted(_)))
        .count();
    assert_eq!(turns, 2);
    assert!(full.iter().all(|event| event.correlation.turn_id.is_none()));
    assert_eq!(texts(&fixture.page(None, 200).events), ["newest"]);
    assert_matches_full_replay(&fixture, 200);
}

#[test]
fn unresolved_agent_report_keeps_the_position_of_its_newest_record() {
    let fixture = padded(
        vec![json!({"type": "assistant", "agentId": "lost",
            "timestamp": "2026-01-01T00:00:05Z",
            "message": {"id": "c", "content": [{"type": "text", "text": "child"}]}})],
        vec![text("m1", "one"), text("m2", "two")],
    );
    let full = fixture.full();
    assert!(
        matches!(&full[0].payload, HarnessEventPayloadV1::Warning(warning)
        if warning.code.as_deref() == Some("claude_unresolved_agent"))
    );
    assert_eq!(full[0].timestamp.to_rfc3339(), "2026-01-01T00:00:05+00:00");
    assert_eq!(texts(&fixture.page(None, 200).events), ["two"]);
    assert_matches_full_replay(&fixture, 200);
}

/// One generated record. Small ID ranges make calls, results, and messages
/// collide across read and page boundaries.
fn draw_record(tc: &TestCase, index: usize) -> Value {
    let pick = |max: u64| tc.draw(gs::integers::<u64>().max_value(max));
    let message = format!("m{}", index as u64 / 12 + pick(1));
    let tool = format!("t{}", index as u64 / 6 + pick(2));
    let mut record = match pick(23) {
        0..=3 => text(&message, &format!("text {}", pick(2))),
        4 => block(&message, json!({"type": "thinking", "thinking": "hm"})),
        5..=6 => edit(&message, &tool),
        7 => tool_use(&message, &tool, "Bash", json!({"command": "ls"})),
        8..=10 => tool_result(&tool, "output"),
        11 => human(&format!("prompt {index}")),
        12 => json!({"type": "result", "result": format!("text {}", pick(2))}),
        13 => json!({"type": "system", "subtype": "compact_boundary",
            "compact_metadata": {"trigger": "auto", "pre_tokens": 10}}),
        14 => {
            let status = if pick(1) == 0 { "compacting" } else { "idle" };
            json!({"type": "system", "subtype": "status", "status": status})
        }
        15 => json!({"type": "user", "isCompactSummary": true, "message": {"content": "summary"}}),
        16 => json!({"type": "system", "subtype": "stop_hook_summary"}),
        17 => tool_use(&message, &tool, "Agent", json!({"prompt": "go"})),
        18 => json!({"type": "assistant", "agentId": format!("a{}", pick(1)),
            "parent_tool_use_id": tool,
            "message": {"id": message, "content": [{"type": "text", "text": "child"}]}}),
        19 => json!({"type": "system", "subtype": "task_notification", "task_id": "bg",
            "status": "completed"}),
        20 => json!({"type": "assistant", "message": {"id": message, "content": [
            {"type": "text", "text": "text 0"},
            {"type": "tool_use", "id": tool, "name": "Bash", "input": {}}
        ]}}),
        21 => json!({"type": "tool_progress", "tool_use_id": tool, "tool_name": "Bash",
            "elapsed_time_seconds": 1}),
        22 => json!({"type": "assistant",
            "message": {"content": [{"type": "text", "text": "no id"}]}}),
        _ => json!({"type": "attachment"}),
    };
    // Unread padding moves the read boundary without changing the events.
    let padding = [0, 0, 300, 3_000, 30_000, 200_000][pick(5) as usize];
    record["padding"] = json!("x".repeat(padding));
    record["timestamp"] = json!("2026-01-01T00:00:00Z");
    record
}

#[hegel::test(test_cases = 200, suppress_health_check = [HealthCheck::TooSlow])]
fn bounded_pages_match_full_normalization(tc: TestCase) {
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(60));
    let mut records: Vec<_> = (0..count).map(|index| draw_record(&tc, index)).collect();
    if tc.draw(gs::booleans()) {
        records.insert(
            0,
            json!({"type": "system", "subtype": "init", "session_id": "mixed",
                "timestamp": "2026-01-01T00:00:00Z"}),
        );
    }
    let limit = tc.draw(gs::integers::<usize>().min_value(1).max_value(80));
    assert_matches_full_replay(&Fixture::new(&records), limit);
}

#[test]
#[ignore = "repeatable performance profiling workload; run with --release --ignored --nocapture"]
fn profile_first_nonempty_page_of_mixed_histories() {
    for mebibytes in [11, 60] {
        let body = mixed_history(mebibytes * MIB);
        let mut times = Vec::new();
        let mut summary = None;
        for _ in 0..7 {
            let fixture = Fixture::from_body(&body);
            WORK.set((0, 0));
            let started = Instant::now();
            let (page, pages) = fixture.first_nonempty_page(200);
            times.push(started.elapsed());
            summary = Some((WORK.get(), pages, page.events.len()));
        }
        times.sort_unstable();
        let ((bytes, records), pages, events) = summary.unwrap();
        println!(
            "{mebibytes} MiB: bytes_read={bytes} records_decoded={records} pages={pages} \
             events={events} median={:?} max={:?}",
            times[3], times[6]
        );
    }
}
