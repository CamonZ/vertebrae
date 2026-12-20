use std::sync::Arc;

use crate::claude::{ClaudeDecodeContext, ClaudeStreamDecoder};
use serde_json::{Value, json};
use vertebrae_core::session::{
    CompactionState, CompletionStatus, ControlDecision, ControlRequest, FileChangeKind,
    HarnessEventDraftV1, HarnessEventPayloadV1 as P, ProviderThreadRef, ResolutionSource, RunId,
    SessionId, SpeedTier, SpeedTierStatus, StreamId, ThreadKind, ToolStatus, TurnInputProvenance,
    UpdateSemantics,
};

macro_rules! payloads {
    ($drafts:expr, $variant:ident) => {
        $drafts.iter().filter_map(|d| {
            if let P::$variant(v) = &d.payload {
                Some((d, v))
            } else {
                None
            }
        })
    };
}

macro_rules! first_payload {
    ($drafts:expr, $variant:ident) => {
        payloads!($drafts, $variant).next().unwrap()
    };
}

struct Dec(ClaudeStreamDecoder);

impl Dec {
    fn configured(ctx: ClaudeDecodeContext) -> Self {
        Self(ClaudeStreamDecoder::with_root_locator_resolver(
            ctx,
            Some(Arc::new(|id: &SessionId| {
                Ok(Some(ProviderThreadRef::new(format!(
                    "fixture://root/{}",
                    id.as_str()
                ))))
            })),
        ))
    }

    fn one_shot(run: &str, stream: &str) -> Self {
        Self::configured(ClaudeDecodeContext::one_shot(
            RunId::from(run),
            StreamId::from(stream),
        ))
    }

    fn with_speed_tier(tier: SpeedTier) -> Self {
        let mut ctx = ClaudeDecodeContext::one_shot(RunId::from("run"), StreamId::from("stream"));
        ctx.requested_speed_tier = Some(tier);
        Self::configured(ctx)
    }

    fn init(session: &str) -> Self {
        let mut d = Self::one_shot("run", "stream");
        d.json(json!({"type": "system", "subtype": "init", "session_id": session}));
        d
    }

    fn line(&mut self, line: &str) -> Vec<HarnessEventDraftV1> {
        self.0.decode_line(line).unwrap()
    }

    fn json(&mut self, value: Value) -> Vec<HarnessEventDraftV1> {
        self.line(&value.to_string())
    }

    fn silent(&mut self, lines: &[&str]) {
        for line in lines {
            assert!(self.line(line).is_empty(), "expected silent: {line}");
        }
    }

    fn assert_errors(&mut self, cases: &str) {
        for entry in cases.lines().filter(|l| !l.trim().is_empty()) {
            let (line, expected) = entry.split_once(" => ").unwrap();
            let err = self.0.decode_line(line.trim()).expect_err(line);
            assert!(err.to_string().contains(expected), "{line}: {err}");
        }
    }
}

fn decode_all<S: AsRef<str>>(lines: &[S]) -> Vec<HarnessEventDraftV1> {
    let mut d = Dec::init("session");
    lines.iter().flat_map(|l| d.line(l.as_ref())).collect()
}

fn has_warning(drafts: &[HarnessEventDraftV1], code: &str, needle: &str) -> bool {
    payloads!(drafts, Warning)
        .any(|(_, w)| w.code.as_deref() == Some(code) && w.message.contains(needle))
}

fn item_id_of(draft: &HarnessEventDraftV1) -> Option<&str> {
    draft.correlation.item_id.as_ref().map(|id| id.as_str())
}

fn item_ids(drafts: &[HarnessEventDraftV1]) -> Vec<(String, String)> {
    drafts
        .iter()
        .filter_map(|d| {
            let kind = if matches!(d.payload, P::Text(_)) {
                "text"
            } else if matches!(d.payload, P::Reasoning(_)) {
                "reasoning"
            } else if matches!(d.payload, P::Plan(_)) {
                "plan"
            } else {
                return None;
            };
            Some((kind.to_owned(), item_id_of(d)?.to_owned()))
        })
        .collect()
}

fn id_list(drafts: &[HarnessEventDraftV1]) -> Vec<String> {
    item_ids(drafts).into_iter().map(|(_, id)| id).collect()
}

fn msg_start(id: Option<&str>) -> String {
    let message = id.map_or_else(|| json!({}), |id| json!({"id": id}));
    json!({"type": "stream_event", "event": {"type": "message_start", "message": message}})
        .to_string()
}

fn stream_delta(index: usize, delta_type: &str, field: &str, value: &str) -> String {
    json!({
        "type": "stream_event",
        "event": {"type": "content_block_delta", "index": index, "delta": {"type": delta_type, field: value}}
    })
    .to_string()
}

fn assistant_snap(id: &str, block_type: &str, field: &str, value: &str) -> String {
    json!({"type": "assistant", "message": {"id": id, "content": [{"type": block_type, field: value}]}})
        .to_string()
}

const MSG_STOP: &str = r#"{"type":"stream_event","event":{"type":"message_stop"}}"#;
const THINKING_SNAP: &str = r#"{"type":"assistant","message":{"id":"msg","content":[{"type":"thinking","thinking":"plan it","signature":"sig"}]}}"#;
const FIRST_TEXT_SNAP: &str =
    r#"{"type":"assistant","message":{"id":"msg","content":[{"type":"text","text":"first"}]}}"#;
const TODO_SNAP: &str = r#"{"type":"assistant","message":{"id":"msg","content":[{"type":"tool_use","id":"todo-1","name":"TodoWrite","input":{"todos":[{"content":"step","status":"pending"}]}}]}}"#;
const SECOND_TEXT_SNAP: &str =
    r#"{"type":"assistant","message":{"id":"msg","content":[{"type":"text","text":"second"}]}}"#;

#[test]
fn init_preserves_advertised_string_and_object_tool_names() {
    let mut d = Dec::one_shot("run-tools", "stream-tools");
    let init = d.line(r#"{"type":"system","subtype":"init","session_id":"conversation-tools","tools":["Read",{"name":"Bash","description":"Run commands"},42,{"missing":"name"}]}"#);
    assert_eq!(
        first_payload!(init, SessionStarted).1.tools,
        ["Read", "Bash"]
    );
}

#[test]
fn init_fast_mode_and_cooldown_decode_tiers_and_fallbacks() {
    let mut d = Dec::with_speed_tier(SpeedTier::Fast);
    let init = d.line(r#"{"type":"system","subtype":"init","session_id":"fast-session","model":"claude-opus-5","fast_mode_state":"on"}"#);
    assert_eq!(
        first_payload!(init, SessionStarted).1.speed_tier_status,
        Some(SpeedTierStatus {
            requested: Some(SpeedTier::Fast),
            active: Some(SpeedTier::Fast),
            eligible: true,
            available: true,
            diagnostic: None,
        })
    );
    let res = d.line(
        r#"{"type":"result","subtype":"success","result":"done","fast_mode_state":"cooldown"}"#,
    );
    assert!(has_warning(&res, "claude_fast_mode_fallback", ""));

    for (state, expected) in [
        (Some("on"), Some(SpeedTier::Fast)),
        (Some("off"), Some(SpeedTier::Default)),
        (Some("cooldown"), Some(SpeedTier::Default)),
        (Some("future"), None),
        (None, None),
    ] {
        let mut h = Dec::one_shot("history", "history");
        let mut init = json!({"type":"system","subtype":"init","session_id":"history","model":"claude-opus-5"});
        if let Some(state) = state {
            init["fast_mode_state"] = json!(state);
        }
        let events = h.json(init);
        let status = first_payload!(events, SessionStarted)
            .1
            .speed_tier_status
            .as_ref();
        assert_eq!(status.and_then(|s| s.active), expected);
        assert!(status.is_none_or(|s| s.requested.is_none()));
    }

    let mut req = Dec::with_speed_tier(SpeedTier::Default);
    let events = req.line(r#"{"type":"system","subtype":"init","session_id":"request"}"#);
    let status = first_payload!(events, SessionStarted)
        .1
        .speed_tier_status
        .as_ref()
        .unwrap();
    assert_eq!(status.requested, Some(SpeedTier::Default));
    assert_eq!(status.active, None);
}

#[test]
fn file_tools_emit_a_terminal_structured_file_change() {
    let mut d = Dec::one_shot("run-file-change", "stream-file-change");
    let started = d.line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"edit-1","name":"Edit","input":{"file_path":"src/lib.rs","old_string":"old","new_string":"new"}},{"type":"tool_use","id":"write-1","name":"Write","input":{"file_path":"src/new.rs","content":"fn new() {}\n"}}]}}"#);
    assert_eq!(payloads!(started, ToolCall).count(), 2);

    let completed = d.line(r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"edit-1","content":"ok"},{"type":"tool_result","tool_use_id":"write-1","content":"ok"}]}}"#);
    let changes: Vec<_> = payloads!(completed, FileChange).map(|(_, v)| v).collect();
    assert_eq!(changes.len(), 2);
    assert!(changes.iter().all(|c| c.status == ToolStatus::Completed));
    assert_eq!(changes[0].tool_call_id.as_ref().unwrap().as_str(), "edit-1");
    assert_eq!(changes[0].changes[0].kind, FileChangeKind::Modified);
    assert_eq!(changes[0].changes[0].path, "src/lib.rs");
    assert!(
        changes[0].changes[0]
            .patch
            .as_deref()
            .is_some_and(|p| p.contains("-old") && p.contains("+new"))
    );
    assert_eq!(changes[1].changes[0].kind, FileChangeKind::Added);
    assert_eq!(changes[1].changes[0].path, "src/new.rs");
}

#[test]
fn protocol_control_and_silent_records_filter_noise_and_surface_errors() {
    let mut d = Dec::init("protocol-session");
    d.silent(&[
        r#"{"type":"control_response","response":{"subtype":"success","request_id":"vertebrae-settings:turn:flags"}}"#,
        r#"{"type":"system","subtype":"status","status":"requesting"}"#,
        r#"{"type":"rate_limit_event","session_id":"protocol-session","rate_limit_info":{"status":"allowed"}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"signature_delta","signature":"opaque"}}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"path\": \"src/lib.rs\"}"}}}"#,
        r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"command\": \"pwd\"}"}}"#,
        r#"{"type":"user","isCompactSummary":true,"message":{"role":"user","content":"This session is being continued from a previous conversation that ran out of context.\n\nContinue the conversation from where it left off."}}"#,
        r#"{"type":"user","message":{"role":"user","content":"<command-name>/compact</command-name>\n<command-message>compact</command-message>\n<command-args></command-args>"}}"#,
        r#"{"type":"user","message":{"role":"user","content":"<local-command-stdout>Compacted </local-command-stdout>"}}"#,
        r#"{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>\n<command-message>clear</command-message>\n<command-args></command-args>"}}"#,
        r#"{"type":"user","message":{"role":"user","content":"<local-command-stdout>Cleared </local-command-stdout>"}}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"redacted_thinking","data":"opaque"},{"type":"image","source":{"type":"base64","data":"opaque"}},{"type":"document","source":{"type":"text","data":"opaque"}},{"type":"tool_result","tool_use_id":"tool-ignored","content":"ok"}]}}"#,
        r#"{"type":"user","message":{"content":[{"type":"text","text":"echo"},{"type":"tool_use","id":"ignored-use","name":"Read","input":{}}]}}"#,
    ]);

    let rejected = d.line(r#"{"type":"control_response","response":{"subtype":"error","request_id":"vertebrae-settings:turn:permission_mode","error":"invalid_mode"}}"#);
    assert!(has_warning(
        &rejected,
        "claude_settings_rejected",
        "invalid_mode"
    ));

    let warn = d.line(r#"{"type":"rate_limit_event","session_id":"protocol-session","rate_limit_info":{"status":"allowed_warning","resetsAt":1772500000,"rateLimitType":"five_hour","utilization":0.8}}"#);
    assert!(has_warning(
        &warn,
        "claude_rate_limit_warning",
        "allowed_warning"
    ));
    assert_eq!(payloads!(warn, Error).count(), 0);

    let text = d.line(
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"still running"}]}}"#,
    );
    assert!(payloads!(text, Text).any(|(_, t)| t.text == "still running"));

    let tool = d.line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tool-input-1","name":"Bash","input":{"command":"pwd"}}]}}"#);
    assert!(
        payloads!(tool, ToolCall)
            .any(|(_, t)| t.tool_call_id.as_str() == "tool-input-1" && t.name == "Bash")
    );

    let output = d.line(r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tool-1","content":"ok"}]}}"#);
    assert_eq!(payloads!(output, ToolOutput).count(), 1);

    let unknown_block = d.line(r#"{"type":"assistant","message":{"content":[{"type":"future_content","payload":{"ok":true}},{"type":"text","text":"continued"}]}}"#);
    assert!(has_warning(
        &unknown_block,
        "claude_unknown_content_block",
        ""
    ));
    assert!(payloads!(unknown_block, Text).any(|(_, t)| t.text == "continued"));

    let fail = d.line(r#"{"type":"rate_limit_event","session_id":"protocol-session","rate_limit_info":{"status":"rejected"}}"#);
    assert!(
        payloads!(fail, Error).any(|(_, e)| e.code.as_deref() == Some("claude_rate_limited")
            && e.message.contains("rejected"))
    );
}

#[test]
fn task_notification_continuation_gets_a_correlated_root_turn() {
    let mut d = Dec::configured(ClaudeDecodeContext::interactive(
        SessionId::from("task-notification-session"),
        StreamId::from("task-notification-stream"),
    ));
    d.line(r#"{"type":"system","subtype":"init","session_id":"task-notification-session"}"#);

    let note = d.line(r#"{"type":"system","subtype":"task_notification","task_id":"task-1","status":"completed","session_id":"task-notification-session"}"#);
    assert!(
        note.iter()
            .all(|e| matches!(&e.payload, P::BackgroundWork(w) if w.work_id.as_str() == "task-1"))
    );

    let started = d.line(r#"{"type":"stream_event","session_id":"task-notification-session","parent_tool_use_id":null,"event":{"type":"message_start"}}"#);
    let turn_id = first_payload!(started, TurnStarted)
        .0
        .correlation
        .turn_id
        .as_ref()
        .unwrap();
    let cont = d.line(r#"{"type":"stream_event","session_id":"task-notification-session","parent_tool_use_id":null,"event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"background result"}}}"#);
    let text = first_payload!(cont, Text).0;
    assert_eq!(text.correlation.turn_id.as_ref(), Some(turn_id));
    assert_eq!(
        text.correlation.thread_id.as_ref().unwrap().as_str(),
        "task-notification-session"
    );

    let terminal = d.line(r#"{"type":"result","subtype":"success","session_id":"task-notification-session","result":"done","is_error":false}"#);
    assert_eq!(
        first_payload!(terminal, TurnFinished)
            .0
            .correlation
            .turn_id
            .as_ref(),
        Some(turn_id)
    );
}

#[test]
fn compaction_status_boundary_and_clear_decode_in_provider_order() {
    let mut d = Dec::init("compaction-session");
    let active_ev = d.line(r#"{"type":"system","subtype":"status","status":"compacting"}"#);
    let (active_draft, active) = first_payload!(active_ev, Compaction);
    assert_eq!(active.state, CompactionState::Active);
    assert_eq!(active_draft.provider_sequence, Some(2));
    d.silent(&[r#"{"type":"system","subtype":"status","status":"compacting"}"#]);

    let done_ev = d.line(r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"manual","pre_tokens":9876}}"#);
    let (done_draft, done) = first_payload!(done_ev, Compaction);
    assert_eq!(done.state, CompactionState::Completed);
    assert_eq!(done.trigger.as_deref(), Some("manual"));
    assert_eq!(done.pre_tokens, Some(9876));
    assert_eq!(done_draft.provider_sequence, Some(4));
    assert_eq!(
        done_draft.correlation.session_id.as_ref().unwrap().as_str(),
        "compaction-session"
    );
    d.silent(&[
        r#"{"type":"system","subtype":"compact_boundary"}"#,
        r#"{"type":"user","isCompactSummary":true,"message":{"content":"continued"}}"#,
    ]);

    let mut clear_d = Dec::init("compaction-clear-session");
    clear_d.silent(&[r#"{"type":"system","subtype":"status","status":"working"}"#]);
    clear_d.line(r#"{"type":"system","subtype":"status","status":"compacting"}"#);
    let cleared = clear_d.line(r#"{"type":"system","subtype":"status","status":null}"#);
    assert_eq!(
        first_payload!(cleared, Compaction).1.state,
        CompactionState::Cleared
    );
}

#[test]
fn root_child_and_grandchild_are_separate_canonical_streams() {
    let mut d = Dec::one_shot("run-1", "root-stream");
    let init = d.line(r#"{"type":"system","subtype":"init","session_id":"conversation-1","model":"claude-sonnet","transcript_path":"opaque://root/%2Fconversation.jsonl"}"#);
    let root = first_payload!(init, ThreadDeclared).1;
    assert_eq!(root.thread_id.as_str(), "conversation-1");
    assert_eq!(root.kind, ThreadKind::Root);
    assert_eq!(
        root.provider_thread_ref.as_ref().unwrap().as_str(),
        "opaque://root/%2Fconversation.jsonl"
    );

    d.line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"spawn-child","name":"Task","input":{"prompt":"exact child prompt\nline two","subagent_type":"researcher","description":"Find evidence","model":"haiku"}}]}}"#);
    let child = d.line(r#"{"type":"assistant","agent_id":"child-agent","parent_tool_use_id":"spawn-child","transcript_path":"subagents/agent-child-agent.jsonl","message":{"content":[{"type":"text","text":"child answer"},{"type":"tool_use","id":"spawn-grandchild","name":"Task","input":{"prompt":"exact grandchild prompt","subagent_type":"reader"}}]}}"#);
    let cd = first_payload!(child, ThreadDeclared).1;
    assert_eq!(cd.thread_id.as_str(), "child-agent");
    assert_eq!(
        cd.parent_thread_id.as_ref().unwrap().as_str(),
        "conversation-1"
    );
    assert_eq!(
        cd.caused_by_tool_call_id.as_ref().unwrap().as_str(),
        "spawn-child"
    );
    assert_eq!(
        (
            cd.provider_thread_ref.as_ref().unwrap().as_str(),
            cd.agent_metadata.as_ref().unwrap().role.as_deref(),
        ),
        ("subagents/agent-child-agent.jsonl", Some("Find evidence"))
    );
    assert!(
        child
            .iter()
            .all(|e| e.stream_id.as_str() == "root-stream/agent/child-agent")
    );
    let input = first_payload!(child, TurnInput).1;
    assert_eq!(input.content, "exact child prompt\nline two");
    assert_eq!(input.provenance, TurnInputProvenance::Agent);

    let grandchild = d.line(r#"{"type":"assistant","agent_id":"grandchild-agent","parent_tool_use_id":"spawn-grandchild","transcript_path":"subagents/agent-grandchild-agent.jsonl","message":{"content":[{"type":"text","text":"grandchild answer"}]}}"#);
    let gd = first_payload!(grandchild, ThreadDeclared).1;
    assert_eq!(
        gd.parent_thread_id.as_ref().unwrap().as_str(),
        "child-agent"
    );
    assert_eq!(
        gd.caused_by_tool_call_id.as_ref().unwrap().as_str(),
        "spawn-grandchild"
    );
    assert!(
        grandchild
            .iter()
            .all(|e| e.stream_id.as_str() == "root-stream/agent/grandchild-agent")
    );
    assert_ne!(child[0].stream_id, grandchild[0].stream_id);
}

#[test]
fn live_content_reasoning_plan_tools_usage_and_terminal_outcome_map_neutrally() {
    let mut d = Dec::init("conversation-2");
    d.line(&msg_start(Some("assistant-item-1")));
    let delta = d.line(&stream_delta(0, "text_delta", "text", "part"));
    assert!(matches!(delta[0].payload, P::Text(_)));
    assert_eq!(delta[0].semantics, UpdateSemantics::Delta);
    assert_eq!(item_id_of(&delta[0]), Some("assistant-item-1:block:0"));

    let thinking = d.line(
        r#"{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"reason"}}"#,
    );
    assert!(matches!(thinking[0].payload, P::Reasoning(_)));

    let assistant = d.line(r#"{"type":"assistant","message":{"usage":{"input_tokens":10,"cache_read_input_tokens":4,"cache_creation_input_tokens":2,"output_tokens":3},"content":[{"type":"text","text":"snapshot"},{"type":"tool_use","id":"todo","name":"TodoWrite","input":{"todos":[{"id":"a","content":"First","status":"in_progress"}]}},{"type":"tool_use","id":"bash","name":"Bash","input":{"command":"pwd"}}]}}"#);
    assert_eq!(
        (
            payloads!(assistant, Usage).count(),
            payloads!(assistant, Plan).count(),
            payloads!(assistant, ToolCall).count(),
        ),
        (1, 1, 2)
    );

    let result = d.line(r#"{"type":"result","subtype":"success","result":"done","structured_output":{"ok":true},"duration_ms":4321,"num_turns":7,"total_cost_usd":0.42,"modelUsage":{"sonnet":{"contextWindow":180000},"opus":{"contextWindow":200000}},"usage":{"input_tokens":20,"output_tokens":5}}"#);
    let o = first_payload!(result, RunFinished).1;
    assert_eq!(o.status, CompletionStatus::Completed);
    assert_eq!(o.result_text.as_deref(), Some("done"));
    assert_eq!(o.structured_output.as_ref().unwrap()["ok"], true);
    assert_eq!(o.usage.as_ref().unwrap().tokens.output_tokens, 5);
    assert_eq!(
        (
            o.metrics.duration_ms,
            o.metrics.turn_count,
            o.metrics.total_cost_usd
        ),
        (Some(4321), Some(7), Some(0.42))
    );
    assert_eq!(
        (o.metrics.context_tokens, o.metrics.context_window),
        (Some(0), Some(200_000))
    );
}

#[test]
fn tool_progress_is_a_running_delta_and_terminal_result_remains_a_snapshot() {
    let mut d = Dec::init("tool-progress-session");
    d.line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tool-1","name":"Bash","input":{"command":"sleep 2"}}]}}"#);

    let mut progress_ev = d.line(r#"{"type":"tool_progress","tool_use_id":"tool-1","tool_name":"Bash","parent_tool_use_id":null,"elapsed_time_seconds":1.25,"task_id":"task-1","uuid":"event-1","session_id":"tool-progress-session"}"#);
    progress_ev.extend(d.line(r#"{"type":"tool_progress","tool_use_id":"tool-1","tool_name":"Bash","parent_tool_use_id":null,"elapsed_time_seconds":2.5,"task_id":"task-1","uuid":"event-2","session_id":"tool-progress-session"}"#));
    let progress: Vec<_> = payloads!(progress_ev, ToolOutput).collect();
    assert_eq!(progress.len(), 2);
    assert!(progress[0].0.provider_sequence < progress[1].0.provider_sequence);
    for (draft, out) in &progress {
        assert_eq!(
            (
                out.tool_call_id.as_str(),
                out.status,
                draft.semantics,
                out.content_semantics
            ),
            (
                "tool-1",
                ToolStatus::Running,
                UpdateSemantics::Delta,
                UpdateSemantics::Delta
            )
        );
        assert_eq!(
            (
                &out.output["kind"],
                &out.output["tool_name"],
                &out.output["task_id"]
            ),
            (&json!("progress"), &json!("Bash"), &json!("task-1"))
        );
        assert!(out.output.get("elapsed_time_seconds").is_none());
    }
    assert_eq!(progress[0].1.output["elapsed_seconds"], 1.25);
    assert_eq!(progress[1].1.output["elapsed_seconds"], 2.5);

    let term_ev = d.line(r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool-1","content":"done"}]}}"#);
    let (term_draft, term) = first_payload!(term_ev, ToolOutput);
    assert!(progress[1].0.provider_sequence < term_draft.provider_sequence);
    assert_eq!(term.status, ToolStatus::Completed);
    assert_eq!(term.content_semantics, UpdateSemantics::Snapshot);
    assert_eq!(term.output, "done");
}

#[test]
fn tool_progress_rejects_malformed_identity_and_metadata_deterministically() {
    let mut d = Dec::init("malformed-tool-progress");
    d.assert_errors(
        r#"
        {"type":"tool_progress","tool_name":"Bash","elapsed_time_seconds":1} => tool_progress has no tool_use_id
        {"type":"tool_progress","tool_use_id":"","tool_name":"Bash","elapsed_time_seconds":1} => tool_progress tool_use_id is empty
        {"type":"tool_progress","tool_use_id":"tool-1","tool_name":"Bash","elapsed_time_seconds":"1"} => tool_progress elapsed_time_seconds is not a non-negative number
        {"type":"tool_progress","tool_use_id":"tool-1","tool_name":"Bash","elapsed_time_seconds":-1} => tool_progress elapsed_time_seconds is not a non-negative number
        {"type":"tool_progress","tool_use_id":"tool-1","tool_name":"Bash","elapsed_time_seconds":1,"task_id":42} => tool_progress task_id is not a string
        "#,
    );
    let orphan = d.line(r#"{"type":"tool_progress","tool_use_id":"unknown-tool","tool_name":"FutureTool","elapsed_time_seconds":0}"#);
    assert!(
        payloads!(orphan, ToolOutput).any(|(_, o)| o.tool_call_id.as_str() == "unknown-tool"
            && o.output["tool_name"] == "FutureTool")
    );
}

#[test]
fn result_cost_and_command_lifecycle_and_unknown_records() {
    let mut d = Dec::init("cost-only");
    let res = d.line(r#"{"type":"result","subtype":"success","result":"done","duration_ms":9,"num_turns":2,"total_cost_usd":0.375}"#);
    let o = first_payload!(res, RunFinished).1;
    assert!(o.usage.is_none());
    assert_eq!(o.metrics.total_cost_usd, Some(0.375));
    assert_eq!(o.metrics.duration_ms, Some(9));
    assert_eq!(o.metrics.turn_count, Some(2));

    let mut replay = Dec::one_shot("run", "stream");
    for status in ["queued", "started", "completed"] {
        assert!(replay.json(json!({"type": "command_lifecycle", "subtype": status, "uuid": "steering-command", "session_id": "provider-session"})).is_empty());
    }
    let unknown = replay.line(r#"{"type":"future_record","new":true}"#);
    assert_eq!(unknown.len(), 1);
    assert!(matches!(unknown[0].payload, P::Warning(_)));
    assert!(unknown[0].correlation.thread_id.is_none());
    assert!(unknown[0].correlation.session_id.is_none());
    assert_eq!(
        unknown[0].correlation.run_id.as_ref().unwrap().as_str(),
        "run"
    );
    assert!(replay.0.decode_line("{broken").is_err());
    assert!(replay.0.decode_line(r#"{"field":"without-type"}"#).is_err());
}

#[test]
fn top_level_controls_and_ask_user_tool_calls_both_decode_canonically() {
    let mut d = Dec::init("control-session");
    let ctrl = d.line(r#"{"type":"control_request","request_id":"request-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"pwd"},"tool_use_id":"tool-1"}}"#);
    assert_eq!(
        first_payload!(ctrl, ControlRequested).1.request_id.as_str(),
        "request-1"
    );

    let assistant = d.line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"ask-1","name":"AskUserQuestion","input":{"questions":[]}}]}}"#);
    assert!(
        payloads!(assistant, ToolCall)
            .any(|(_, t)| t.name == "AskUserQuestion" && t.tool_call_id.as_str() == "ask-1")
    );
    assert_eq!(payloads!(assistant, ControlRequested).count(), 0);
}

#[test]
fn subagent_records_wait_for_spawn_lineage_and_preserve_explicit_locator() {
    let mut d = Dec::init("root");
    d.silent(&[r#"{"type":"assistant","agent_id":"child","parent_tool_use_id":"spawn","transcript_path":"subagents/agent-child.jsonl","message":{"content":[{"type":"text","text":"child first"}]}}"#]);
    let flushed = d.line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"spawn","name":"Task","input":{"prompt":"exact prompt","subagent_type":"researcher"}}]}}"#);
    let decl_idx = flushed
        .iter()
        .position(|e| matches!(e.payload, P::ThreadDeclared(_)))
        .unwrap();
    let text_idx = flushed
        .iter()
        .position(|e| matches!(&e.payload, P::Text(t) if t.text == "child first"))
        .unwrap();
    assert!(decl_idx < text_idx);
    let decl = first_payload!(flushed, ThreadDeclared).1;
    assert_eq!(decl.parent_thread_id.as_ref().unwrap().as_str(), "root");
    assert_eq!(
        decl.caused_by_tool_call_id.as_ref().unwrap().as_str(),
        "spawn"
    );
    assert_eq!(
        decl.provider_thread_ref.as_ref().unwrap().as_str(),
        "subagents/agent-child.jsonl"
    );
}

#[test]
fn real_init_waits_for_a_canonical_root_locator_and_never_amends_declaration() {
    let resolver = Arc::new(|id: &SessionId| {
        Ok(Some(ProviderThreadRef::new(format!(
            "surface://transcripts/{}",
            id.as_str()
        ))))
    });
    let mut configured = Dec(ClaudeStreamDecoder::with_root_locator_resolver(
        ClaudeDecodeContext::one_shot(
            RunId::from("configured-run"),
            StreamId::from("configured-stream"),
        ),
        Some(resolver),
    ));
    let events = configured.line(r#"{"type":"system","subtype":"init","session_id":"real-init"}"#);
    assert_eq!(
        first_payload!(events, ThreadDeclared)
            .1
            .provider_thread_ref
            .as_ref()
            .unwrap()
            .as_str(),
        "surface://transcripts/real-init"
    );

    let mut later = Dec(ClaudeStreamDecoder::with_root_locator_resolver(
        ClaudeDecodeContext::one_shot(RunId::from("later-run"), StreamId::from("later-stream")),
        Some(Arc::new(|_: &SessionId| Ok(None))),
    ));
    later.silent(&[
        r#"{"type":"system","subtype":"init","session_id":"later-init"}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"buffered"}]}}"#,
    ]);
    let events = later
        .0
        .resolve_root_locator(ProviderThreadRef::from("surface://later/root.jsonl"))
        .unwrap();
    assert_eq!(payloads!(events, ThreadDeclared).count(), 1);
    assert!(payloads!(events, Text).any(|(_, t)| t.text == "buffered"));
    assert!(
        later
            .0
            .resolve_root_locator(ProviderThreadRef::from("surface://different.jsonl"))
            .is_err()
    );
}

#[test]
fn ask_user_controls_and_provider_cancellations_decode_neutrally() {
    let mut d = Dec::init("questions-session");
    let events = d.line(r#"{"type":"control_request","request_id":"question-1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","tool_use_id":"question-tool","input":{"questions":[{"question":"Which environment?","header":"Environment","options":[{"label":"Staging","description":"Use staging"},{"label":"Production","description":"Use production"}],"multiSelect":false}]}}}"#);
    let req = first_payload!(events, ControlRequested).1;
    let ControlRequest::UserQuestion { questions } = &req.request else {
        panic!("expected user question, got {:?}", req.request);
    };
    assert_eq!(questions[0].id, "Which environment?");
    assert_eq!(questions[0].prompt, "Which environment?");
    assert_eq!(questions[0].header.as_deref(), Some("Environment"));
    assert_eq!(questions[0].options[0].id, "Staging");
    assert!(!questions[0].multiple);

    let pres = req.presentation.as_ref().unwrap();
    assert_eq!(pres.tool_name.as_deref(), Some("AskUserQuestion"));
    assert_eq!(
        pres.tool_call_id.as_ref().unwrap().as_str(),
        "question-tool"
    );
    assert_eq!(
        pres.input.as_ref().unwrap()["questions"][0]["header"],
        "Environment"
    );
    assert_eq!(
        pres.message.as_deref(),
        Some("AskUserQuestion needs approval")
    );

    let cancelled = d.line(r#"{"type":"control_cancel_request","request_id":"question-1"}"#);
    let res = first_payload!(cancelled, ControlResolved).1;
    assert_eq!(res.source, ResolutionSource::Provider);
    assert_eq!(res.decision, Some(ControlDecision::Cancel));
}

#[test]
fn nested_unknown_records_warn_and_malformed_known_shapes_fail() {
    let mut d = Dec::init("message-validation");
    let warn = d.line(r#"{"type":"stream_event","event":{"type":"future_nested_event"}}"#);
    assert!(has_warning(&warn, "claude_unknown_stream_event", ""));
    d.assert_errors(
        r#"
        {"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta"}}} => text_delta has no text
        {"type":"assistant"} => has no message
        {"type":"assistant","message":[]} => message is not an object
        {"type":"assistant","message":{}} => has no content
        {"type":"assistant","message":{"content":{}}} => content is not an array
        {"type":"assistant","message":{"content":[42]}} => content block 1 is not an object
        {"type":"assistant","message":{"content":[{}]}} => content block has no type
        {"type":"assistant","message":{"content":[{"type":"text"}]}} => text content block has no text
        {"type":"assistant","message":{"content":[{"type":"thinking","thinking":7}]}} => thinking is not a string
        {"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{}}]}} => tool_use content block has no id
        {"type":"assistant","message":{"content":[{"type":"tool_use","id":"tool-1","input":{}}]}} => tool_use content block has no name
        {"type":"assistant","message":{"content":[{"type":"tool_use","id":"tool-1","name":"Read"}]}} => tool_use content block has no input
        {"type":"assistant","message":{"content":[{"type":"tool_use","id":"","name":"Read","input":{}}]}} => tool_use content block id is empty
        {"type":"user","message":{"content":[{"type":"tool_result","content":"ok"}]}} => tool_result content block has no tool_use_id
        {"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool-1"}]}} => tool_result content block has no content
        {"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool-1","content":"bad","is_error":"yes"}]}} => is_error is not a boolean
        {"type":"assistant","message":{"usage":3,"content":[]}} => usage is not an object
        {"type":"assistant","message":{"content":[{"type":"tool_use","id":"todo-1","name":"TodoWrite","input":{"todos":["bad"]}}]}} => TodoWrite item 1 is not an object
        {"type":"user","message":{"content":[{"type":"image","source":"bad"}]}} => image content block has no source object
        "#,
    );
}

#[test]
fn interleaved_telemetry_and_text_blocks_keep_identity_to_snapshot() {
    let mut d = Dec::init("session");
    d.line(&msg_start(Some("msg")));
    let first = d.line(&stream_delta(0, "text_delta", "text", "hello "));
    d.silent(&[r#"{"type":"system","subtype":"status","status":"requesting"}"#]);
    let cont = d.line(&stream_delta(0, "text_delta", "text", "world"));
    assert!(first[0].correlation.item_id.is_some());
    assert_eq!(first[0].correlation.item_id, cont[0].correlation.item_id);

    let second = d.line(&stream_delta(1, "text_delta", "text", "two"));
    let complete = d.line(r#"{"type":"assistant","uuid":"different-envelope-id","message":{"id":"msg","content":[{"type":"text","text":"hello world"},{"type":"text","text":"two"}]}}"#);
    let texts: Vec<_> = payloads!(complete, Text).map(|(e, _)| e).collect();
    assert_eq!(texts.len(), 2);
    assert_eq!(first[0].correlation.item_id, texts[0].correlation.item_id);
    assert_eq!(second[0].correlation.item_id, texts[1].correlation.item_id);
    assert_ne!(texts[0].correlation.item_id, texts[1].correlation.item_id);

    d.line(&msg_start(Some("next")));
    let err = d.line(
        r#"{"type":"stream_event","event":{"type":"error","error":{"message":"interrupted"}}}"#,
    );
    assert!(err[0].correlation.item_id.is_none());
}

#[test]
fn text_after_a_per_block_thinking_snapshot_keeps_its_streamed_item_id() {
    let mut d = Dec::init("session");
    for line in [
        msg_start(Some("msg")),
        r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}}"#.to_owned(),
        r#"{"type":"assistant","message":{"id":"msg","content":[{"type":"thinking","thinking":"","signature":"sig"}]}}"#.to_owned(),
        r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#.to_owned(),
        r#"{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}}"#.to_owned(),
    ] {
        d.line(&line);
    }
    let first = d.line(&stream_delta(1, "text_delta", "text", "hello "));
    let second = d.line(&stream_delta(1, "text_delta", "text", "world"));
    let complete = d.line(&assistant_snap("msg", "text", "text", "hello world"));
    d.line(r#"{"type":"stream_event","event":{"type":"content_block_stop","index":1}}"#);

    let texts: Vec<_> = payloads!(complete, Text).map(|(e, _)| e).collect();
    assert_eq!(texts.len(), 1);
    assert_eq!(item_id_of(&first[0]), Some("msg:block:1"));
    assert_eq!(item_id_of(&second[0]), Some("msg:block:1"));
    assert_eq!(
        texts[0]
            .correlation
            .message_id
            .as_ref()
            .map(|id| id.as_str()),
        Some("msg")
    );
    assert_eq!(item_id_of(texts[0]), Some("msg:block:1"));

    d.line(MSG_STOP);
    let orphan = d.line(&stream_delta(0, "text_delta", "text", "late"));
    let orphan_id = item_id_of(&orphan[0]);
    assert!(
        orphan_id.is_some_and(|id| id.starts_with("claude-message:") && id.ends_with(":block:0"))
    );
    let again = d.line(&stream_delta(0, "text_delta", "text", " more"));
    assert_eq!(item_id_of(&again[0]), orphan_id);
}

#[test]
fn every_updatable_item_keeps_one_id_across_deltas_snapshots_and_replay() {
    let live = decode_all(&[
        msg_start(Some("msg")),
        stream_delta(0, "thinking_delta", "thinking", "plan "),
        stream_delta(0, "thinking_delta", "thinking", "it"),
        THINKING_SNAP.to_owned(),
        stream_delta(1, "text_delta", "text", "first"),
        FIRST_TEXT_SNAP.to_owned(),
        TODO_SNAP.to_owned(),
        stream_delta(3, "text_delta", "text", "second"),
        SECOND_TEXT_SNAP.to_owned(),
        MSG_STOP.to_owned(),
    ]);
    let expected = [
        ("reasoning", "msg:block:0"),
        ("reasoning", "msg:block:0"),
        ("reasoning", "msg:block:0"),
        ("text", "msg:block:1"),
        ("text", "msg:block:1"),
        ("plan", "plan:todo-1"),
        ("text", "msg:block:3"),
        ("text", "msg:block:3"),
    ]
    .map(|(k, id)| (k.to_owned(), id.to_owned()));
    assert_eq!(item_ids(&live), expected);

    let replay = decode_all(&[THINKING_SNAP, FIRST_TEXT_SNAP, TODO_SNAP, SECOND_TEXT_SNAP]);
    let snapshots: Vec<_> = [2, 4, 5, 7]
        .into_iter()
        .map(|i| expected[i].clone())
        .collect();
    assert_eq!(item_ids(&replay), snapshots);
}

fn record_child_event(
    draft: HarnessEventDraftV1,
    spawn_at: usize,
    declarations: &mut usize,
    seen: &mut Vec<usize>,
) {
    if let P::ThreadDeclared(child) = draft.payload {
        *declarations += 1;
        assert_eq!(*declarations, 1);
        assert_eq!(child.thread_id.as_str(), "child");
        assert_eq!(child.parent_thread_id.unwrap().as_str(), "root");
        assert_eq!(child.caused_by_tool_call_id.unwrap().as_str(), "spawn");
        assert_eq!(
            child.provider_thread_ref.unwrap().as_str(),
            "claude://agent/child"
        );
    } else if let P::Text(text) = draft.payload {
        let index = text.text.parse::<usize>().unwrap();
        let pos = 2 + index + usize::from(index >= spawn_at);
        assert_eq!(*declarations, 1);
        assert_eq!(draft.correlation.thread_id.unwrap().as_str(), "child");
        assert_eq!(draft.provider_sequence, Some(pos as u64));
        assert_eq!(draft.timestamp.timestamp(), pos as i64);
        seen.push(index);
    } else if let P::Warning(warning) = draft.payload {
        panic!("{}", warning.message);
    }
}

#[test]
fn child_lineage_matches_the_ordered_transcript_across_spawn_positions() {
    const COUNT: usize = 160;
    for spawn_at in 0..=COUNT {
        let mut d = Dec(ClaudeStreamDecoder::new(ClaudeDecodeContext::one_shot(
            RunId::new("run"),
            StreamId::new("stream"),
        )));
        d.line(r#"{"type":"system","subtype":"init","session_id":"root"}"#);
        let (mut seen, mut declarations, mut source_pos) = (Vec::new(), 0, 1);
        for position in 0..=COUNT {
            let mut input = Vec::new();
            if position == spawn_at {
                input.push(json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"spawn","name":"Task","input":{"prompt":"work"}}]}}));
            }
            if position < COUNT {
                input.push(json!({"type":"assistant","agent_id":"child","parent_tool_use_id":"spawn","message":{"content":[{"type":"text","text":position.to_string()}]}}));
            }
            for value in input {
                source_pos += 1;
                let ts = chrono::DateTime::from_timestamp(source_pos, 0).unwrap();
                for draft in d.0.decode_line_at(&value.to_string(), ts).unwrap() {
                    record_child_event(draft, spawn_at, &mut declarations, &mut seen);
                }
            }
            let expected = if position < spawn_at {
                0
            } else {
                (position + 1).min(COUNT)
            };
            assert_eq!(seen, (0..expected).collect::<Vec<_>>());
        }
        assert!(d.0.unresolved_diagnostics().is_empty());
    }
}

#[test]
fn unresolved_byte_budget_preserves_admitted_records_and_recovers_capacity() {
    let mut d = Dec(ClaudeStreamDecoder::new(ClaudeDecodeContext::one_shot(
        RunId::new("run"),
        StreamId::new("stream"),
    )));
    d.line(r#"{"type":"system","subtype":"init","session_id":"root"}"#);
    let record = |agent: &str, spawn: &str, text: &str| json!({"type":"assistant","agent_id":agent,"parent_tool_use_id":spawn,"message":{"content":[{"type":"text","text":text}]}});
    let spawn = |id: &str| json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":id,"name":"Agent","input":{"prompt":"work"}}]}});
    let admitted = "a".repeat(3 * 1024 * 1024);
    let rejected = "b".repeat(3 * 1024 * 1024);

    assert!(d.json(record("first", "spawn-1", &admitted)).is_empty());
    for attempt in 0..3 {
        let events = d.json(record("second", "spawn-2", &rejected));
        assert_eq!(events.len(), usize::from(attempt == 0));
        assert!(events.is_empty() || has_warning(&events, "claude_pending_buffer_overflow", ""));
    }
    for (id, expected) in [("spawn-1", Some(&admitted)), ("spawn-2", None)] {
        let events = d.json(spawn(id));
        assert_eq!(
            payloads!(events, Text).next().map(|(_, t)| &t.text),
            expected
        );
    }
    assert!(d.json(record("third", "spawn-3", &rejected)).is_empty());
    let events = d.json(spawn("spawn-3"));
    assert!(payloads!(events, Text).any(|(_, t)| t.text == rejected));
    assert!(d.0.unresolved_diagnostics().is_empty());
}

#[test]
fn deferred_root_falls_back_when_unresolved_children_exhaust_the_shared_budget() {
    let mut d = Dec(ClaudeStreamDecoder::with_root_locator_resolver(
        ClaudeDecodeContext::one_shot(RunId::new("run"), StreamId::new("stream")),
        Some(Arc::new(|_: &SessionId| Ok(None))),
    ));
    let mut seen = Vec::new();
    for input in [
        json!({"type":"system","subtype":"init","session_id":"root"}),
        json!({"type":"assistant","agent_id":"orphan","message":{"content":[{"type":"text","text":"c".repeat(3 * 1024 * 1024)}]}}),
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"r".repeat(2 * 1024 * 1024)}]}}),
        json!({"type":"result","subtype":"success","result":"done"}),
    ] {
        for event in d.json(input) {
            if let P::ThreadDeclared(thread) = event.payload {
                assert_eq!(
                    thread.provider_thread_ref.unwrap().as_str(),
                    "claude://session/root"
                );
                seen.push("root declared");
            } else if let P::Text(text) = event.payload {
                assert!(text.text.bytes().all(|b| b == b'r') && text.text.len() == 2 * 1024 * 1024);
                seen.push("root text");
            } else if let P::Warning(warning) = event.payload {
                assert_eq!(
                    warning.code.as_deref(),
                    Some("claude_pending_buffer_overflow")
                );
                seen.push("overflow");
            }
        }
    }
    assert_eq!(seen, ["overflow", "root declared", "root text"]);
    assert!(d.0.unresolved_diagnostics().is_empty());
}

#[test]
fn id_less_message_keeps_its_generated_identity_through_its_snapshot() {
    let drafts = decode_all(&[
        msg_start(None),
        stream_delta(0, "text_delta", "text", "hel"),
        stream_delta(0, "text_delta", "text", "lo"),
        r#"{"type":"assistant","uuid":"record-1","message":{"content":[{"type":"text","text":"hello"}]}}"#.to_owned(),
        MSG_STOP.to_owned(),
        msg_start(None),
        stream_delta(0, "text_delta", "text", "next"),
        r#"{"type":"assistant","uuid":"record-2","message":{"content":[{"type":"text","text":"next"}]}}"#.to_owned(),
        MSG_STOP.to_owned(),
    ]);
    let ids = id_list(&drafts);
    assert_eq!(ids.len(), 5, "{ids:?}");
    assert!(ids[0].starts_with("claude-message:"), "{ids:?}");
    assert_eq!(ids[0..3], [ids[0].clone(), ids[0].clone(), ids[0].clone()]);
    let messages: Vec<_> = payloads!(drafts, Text)
        .map(|(d, _)| d.correlation.message_id.clone())
        .collect();
    assert_eq!(
        messages[2].as_ref().map(|id| id.as_str()),
        Some(ids[0].trim_end_matches(":block:0"))
    );
    assert_eq!(ids[3], ids[4]);
    assert_ne!(ids[0], ids[3]);
}

#[test]
fn identical_blocks_keep_distinct_live_and_replay_ids() {
    for (block_type, delta_type, field) in [
        ("text", "text_delta", "text"),
        ("thinking", "thinking_delta", "thinking"),
    ] {
        let snap = assistant_snap("msg", block_type, field, "same");
        let live = decode_all(&[
            msg_start(Some("msg")),
            stream_delta(0, delta_type, field, "same"),
            snap.clone(),
            stream_delta(1, delta_type, field, "same"),
            snap.clone(),
            MSG_STOP.to_owned(),
            msg_start(Some("msg2")),
            stream_delta(0, delta_type, field, "same"),
            assistant_snap("msg2", block_type, field, "same"),
            MSG_STOP.to_owned(),
        ]);
        assert_eq!(
            id_list(&live),
            [
                "msg:block:0",
                "msg:block:0",
                "msg:block:1",
                "msg:block:1",
                "msg2:block:0",
                "msg2:block:0"
            ]
        );
        assert_eq!(
            id_list(&decode_all(&[snap.clone(), snap])),
            ["msg:block:0", "msg:block:1"]
        );
        if block_type == "text" {
            let completed: Vec<_> = payloads!(live, Text)
                .filter(|(d, _)| {
                    d.semantics == UpdateSemantics::Snapshot
                        && item_id_of(d).is_some_and(|id| id.starts_with("msg:"))
                })
                .map(|(d, _)| item_id_of(d).unwrap())
                .collect();
            assert_eq!(completed, ["msg:block:0", "msg:block:1"]);
        }
    }

    let whole = r#"{"type":"assistant","message":{"id":"whole","content":[{"type":"text","text":"same"},{"type":"text","text":"same"}]}}"#;
    assert_eq!(
        id_list(&decode_all(&[whole, whole])),
        [
            "whole:block:0",
            "whole:block:1",
            "whole:block:0",
            "whole:block:1"
        ]
    );
}

#[test]
fn interleaved_subagent_assistant_record_does_not_clobber_root_snapshot_state() {
    let drafts = decode_all(&[
        r#"{"type":"assistant","message":{"id":"spawn-msg","content":[{"type":"tool_use","id":"spawn-1","name":"Agent","input":{"prompt":"work"}}]}}"#.to_owned(),
        msg_start(Some("root-msg")),
        stream_delta(0, "text_delta", "text", "same"),
        assistant_snap("root-msg", "text", "text", "same"),
        r#"{"type":"assistant","agent_id":"sub-1","parent_tool_use_id":"spawn-1","message":{"id":"sub-msg","content":[{"type":"text","text":"same"}]}}"#.to_owned(),
        stream_delta(1, "text_delta", "text", "same"),
        assistant_snap("root-msg", "text", "text", "same"),
        MSG_STOP.to_owned(),
    ]);
    assert_eq!(
        id_list(&drafts),
        [
            "root-msg:block:0",
            "root-msg:block:0",
            "sub-msg:block:0",
            "root-msg:block:1",
            "root-msg:block:1"
        ]
    );
}

#[test]
fn result_clears_stream_state_across_turns_without_message_start_or_stop() {
    let turn = [
        r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"Fixture "}}"#,
        r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"answer."}}"#,
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Fixture answer."}]}}"#,
        r#"{"type":"result","subtype":"success","is_error":false,"result":"done"}"#,
    ];
    let ids = id_list(&decode_all(&[turn, turn].concat()));
    assert_eq!(ids.len(), 6, "{ids:?}");
    assert_eq!(ids[0..3], [ids[0].clone(), ids[0].clone(), ids[0].clone()]);
    assert_eq!(ids[3..6], [ids[3].clone(), ids[3].clone(), ids[3].clone()]);
    assert_ne!(ids[0], ids[3]);
}
