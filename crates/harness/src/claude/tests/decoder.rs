use std::sync::Arc;

use crate::claude::{ClaudeDecodeContext, ClaudeStreamDecoder};
use vertebrae_core::session::{
    CompactionState, CompletionStatus, ControlDecision, ControlRequest, FileChangeKind,
    HarnessEventPayloadV1, ProviderThreadRef, RunId, SessionId, SpeedTier, StreamId, ThreadKind,
    ToolStatus, TurnInputProvenance, UpdateSemantics,
};

#[test]
fn init_preserves_advertised_string_and_object_tool_names() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("run-tools"),
        StreamId::from("stream-tools"),
    ));
    let init = decoder
        .decode_line(
            r#"{"type":"system","subtype":"init","session_id":"conversation-tools","tools":["Read",{"name":"Bash","description":"Run commands"},42,{"missing":"name"}]}"#,
        )
        .unwrap();
    let started = init
        .iter()
        .find_map(|draft| match &draft.payload {
            HarnessEventPayloadV1::SessionStarted(started) => Some(started),
            _ => None,
        })
        .unwrap();
    assert_eq!(started.tools, ["Read", "Bash"]);
}

#[test]
fn init_reports_fast_mode_state_and_requested_tier() {
    let mut context = ClaudeDecodeContext::one_shot(
        RunId::from("run-fast-mode"),
        StreamId::from("stream-fast-mode"),
    );
    context.requested_speed_tier = Some(SpeedTier::Fast);
    let mut decoder = configured_decoder(context);
    let events = decoder
        .decode_line(
            r#"{"type":"system","subtype":"init","session_id":"fast-session","model":"claude-opus-5","fast_mode_state":"on"}"#,
        )
        .unwrap();
    let status = events.iter().find_map(|draft| match &draft.payload {
        HarnessEventPayloadV1::SessionStarted(started) => started.speed_tier_status.as_ref(),
        _ => None,
    });
    assert_eq!(
        status,
        Some(&vertebrae_core::session::SpeedTierStatus {
            requested: Some(SpeedTier::Fast),
            active: Some(SpeedTier::Fast),
            eligible: true,
            available: true,
            diagnostic: None,
        })
    );
}

#[test]
fn fast_mode_cooldown_emits_a_fallback_diagnostic() {
    let mut context = ClaudeDecodeContext::one_shot(
        RunId::from("run-fast-cooldown"),
        StreamId::from("stream-fast-cooldown"),
    );
    context.requested_speed_tier = Some(SpeedTier::Fast);
    let mut decoder = configured_decoder(context);
    decoder
        .decode_line(
            r#"{"type":"system","subtype":"init","session_id":"cooldown-session","model":"claude-opus-5","fast_mode_state":"on"}"#,
        )
        .unwrap();
    let events = decoder
        .decode_line(
            r#"{"type":"result","subtype":"success","result":"done","fast_mode_state":"cooldown"}"#,
        )
        .unwrap();
    assert!(events.iter().any(|draft| matches!(
        &draft.payload,
        HarnessEventPayloadV1::Warning(warning)
            if warning.code.as_deref() == Some("claude_fast_mode_fallback")
    )));
}

#[test]
fn file_tools_emit_a_terminal_structured_file_change() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("run-file-change"),
        StreamId::from("stream-file-change"),
    ));

    let started = decoder
        .decode_line(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"edit-1","name":"Edit","input":{"file_path":"src/lib.rs","old_string":"old","new_string":"new"}},{"type":"tool_use","id":"write-1","name":"Write","input":{"file_path":"src/new.rs","content":"fn new() {}\n"}}]}}"#,
        )
        .unwrap();
    assert_eq!(
        started
            .iter()
            .filter(|draft| matches!(draft.payload, HarnessEventPayloadV1::ToolCall(_)))
            .count(),
        2
    );

    let completed = decoder
        .decode_line(
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"edit-1","content":"ok"},{"type":"tool_result","tool_use_id":"write-1","content":"ok"}]}}"#,
        )
        .unwrap();
    let changes = completed
        .iter()
        .filter_map(|draft| match &draft.payload {
            HarnessEventPayloadV1::FileChange(value) => Some(value),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(changes.len(), 2);
    assert!(
        changes
            .iter()
            .all(|change| change.status == ToolStatus::Completed)
    );
    assert_eq!(changes[0].tool_call_id.as_ref().unwrap().as_str(), "edit-1");
    assert_eq!(changes[0].changes[0].kind, FileChangeKind::Modified);
    assert_eq!(changes[0].changes[0].path, "src/lib.rs");
    assert!(
        changes[0].changes[0]
            .patch
            .as_deref()
            .is_some_and(|patch| patch.contains("-old") && patch.contains("+new"))
    );
    assert_eq!(changes[1].changes[0].kind, FileChangeKind::Added);
    assert_eq!(changes[1].changes[0].path, "src/new.rs");
}

#[test]
fn settings_control_responses_are_silent_unless_claude_rejects_the_change() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("settings-run"),
        StreamId::from("settings-stream"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"settings-session"}"#)
        .unwrap();

    assert!(decoder
        .decode_line(
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"vertebrae-settings:turn:flags"}}"#,
        )
        .unwrap()
        .is_empty());
    let rejected = decoder
        .decode_line(
            r#"{"type":"control_response","response":{"subtype":"error","request_id":"vertebrae-settings:turn:permission_mode","error":"invalid_mode"}}"#,
        )
        .unwrap();
    assert!(rejected.iter().any(|draft| matches!(
        &draft.payload,
        HarnessEventPayloadV1::Warning(warning)
            if warning.code.as_deref() == Some("claude_settings_rejected")
                && warning.message.contains("invalid_mode")
    )));
}

#[test]
fn benign_protocol_records_are_silent_but_rate_limit_failures_are_errors() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("protocol-run"),
        StreamId::from("protocol-stream"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"protocol-session"}"#)
        .unwrap();
    assert!(
        decoder
            .decode_line(r#"{"type":"system","subtype":"status","status":"requesting"}"#)
            .unwrap()
            .is_empty()
    );
    assert!(decoder
        .decode_line(
            r#"{"type":"rate_limit_event","session_id":"protocol-session","rate_limit_info":{"status":"allowed"}}"#,
        )
        .unwrap()
        .is_empty());
    let warning = decoder
        .decode_line(
            r#"{"type":"rate_limit_event","session_id":"protocol-session","rate_limit_info":{"status":"allowed_warning","resetsAt":1772500000,"rateLimitType":"five_hour","utilization":0.8}}"#,
        )
        .unwrap();
    assert!(warning.iter().any(|draft| matches!(
        &draft.payload,
        HarnessEventPayloadV1::Warning(warning)
            if warning.code.as_deref() == Some("claude_rate_limit_warning")
                && warning.message.contains("allowed_warning")
    )));
    assert!(
        !warning
            .iter()
            .any(|draft| matches!(draft.payload, HarnessEventPayloadV1::Error(_)))
    );
    assert!(decoder
        .decode_line(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"still running"}]}}"#,
        )
        .unwrap()
        .iter()
        .any(|draft| matches!(
            &draft.payload,
            HarnessEventPayloadV1::Text(text) if text.text == "still running"
        )));
    assert!(decoder
        .decode_line(
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"signature_delta","signature":"opaque"}}}"#,
        )
        .unwrap()
        .is_empty());
    assert!(decoder
        .decode_line(
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"path\": \"src/lib.rs\"}"}}}"#,
        )
        .unwrap()
        .is_empty());

    let failure = decoder
        .decode_line(
            r#"{"type":"rate_limit_event","session_id":"protocol-session","rate_limit_info":{"status":"rejected"}}"#,
        )
        .unwrap();
    assert!(failure.iter().any(|draft| matches!(
        &draft.payload,
        HarnessEventPayloadV1::Error(error)
            if error.code.as_deref() == Some("claude_rate_limited")
                && error.message.contains("rejected")
    )));
}

#[test]
fn task_notification_continuation_gets_a_correlated_root_turn() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::interactive(
        SessionId::from("task-notification-session"),
        StreamId::from("task-notification-stream"),
    ));
    decoder
        .decode_line(
            r#"{"type":"system","subtype":"init","session_id":"task-notification-session"}"#,
        )
        .unwrap();

    let notification = decoder
        .decode_line(
            r#"{"type":"system","subtype":"task_notification","task_id":"task-1","status":"completed","session_id":"task-notification-session"}"#,
        )
        .unwrap();
    // The notification is the task's outcome; it opens no turn by itself.
    assert!(notification.iter().all(|draft| matches!(
        &draft.payload,
        HarnessEventPayloadV1::BackgroundWork(work) if work.work_id.as_str() == "task-1"
    )));

    let started_events = decoder
        .decode_line(
            r#"{"type":"stream_event","session_id":"task-notification-session","parent_tool_use_id":null,"event":{"type":"message_start"}}"#,
        )
        .unwrap();
    let started = started_events
        .iter()
        .find(|draft| matches!(&draft.payload, HarnessEventPayloadV1::TurnStarted(_)))
        .expect("background continuation should start a root turn");
    let continuation = decoder
        .decode_line(
            r#"{"type":"stream_event","session_id":"task-notification-session","parent_tool_use_id":null,"event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"background result"}}}"#,
        )
        .unwrap();
    let text = continuation
        .iter()
        .find(|draft| matches!(&draft.payload, HarnessEventPayloadV1::Text(_)))
        .expect("background continuation should preserve its text");
    let turn_id = started
        .correlation
        .turn_id
        .as_ref()
        .expect("background continuation should have a turn id");
    assert_eq!(text.correlation.turn_id.as_ref(), Some(turn_id));
    assert_eq!(
        text.correlation.thread_id.as_ref().unwrap().as_str(),
        "task-notification-session"
    );

    let terminal = decoder
        .decode_line(
            r#"{"type":"result","subtype":"success","session_id":"task-notification-session","result":"done","is_error":false}"#,
        )
        .unwrap();
    let finished = terminal
        .iter()
        .find(|draft| matches!(&draft.payload, HarnessEventPayloadV1::TurnFinished(_)))
        .expect("background continuation should finish its root turn");
    assert_eq!(finished.correlation.turn_id.as_ref(), Some(turn_id));
}

#[test]
fn tool_input_json_deltas_are_silent_until_complete_tool_use() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("tool-input-run"),
        StreamId::from("tool-input-stream"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"tool-input-session"}"#)
        .unwrap();

    let partial = decoder
        .decode_line(
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"command\": \"pwd\"}"}}"#,
        )
        .unwrap();
    assert!(partial.is_empty());

    let complete = decoder
        .decode_line(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tool-input-1","name":"Bash","input":{"command":"pwd"}}]}}"#,
        )
        .unwrap();
    assert!(complete.iter().any(|draft| matches!(
        &draft.payload,
        HarnessEventPayloadV1::ToolCall(tool)
            if tool.tool_call_id.as_str() == "tool-input-1" && tool.name == "Bash"
    )));
}

#[test]
fn slash_commands_and_compact_summaries_are_silent_user_records() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("skill-command-run"),
        StreamId::from("skill-command-stream"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"skill-command-session"}"#)
        .unwrap();

    let compact_summary = decoder
        .decode_line(
            r#"{"type":"user","isCompactSummary":true,"message":{"role":"user","content":"This session is being continued from a previous conversation that ran out of context.\n\nContinue the conversation from where it left off."}}"#,
        )
        .unwrap();
    assert!(compact_summary.is_empty());

    let command = decoder
        .decode_line(
            r#"{"type":"user","message":{"role":"user","content":"<command-name>/compact</command-name>\n<command-message>compact</command-message>\n<command-args></command-args>"}}"#,
        )
        .unwrap();
    assert!(command.is_empty());

    let command_output = decoder
        .decode_line(
            r#"{"type":"user","message":{"role":"user","content":"<local-command-stdout>Compacted </local-command-stdout>"}}"#,
        )
        .unwrap();
    assert!(command_output.is_empty());

    let clear_command = decoder
        .decode_line(
            r#"{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>\n<command-message>clear</command-message>\n<command-args></command-args>"}}"#,
        )
        .unwrap();
    assert!(clear_command.is_empty());

    let clear_output = decoder
        .decode_line(
            r#"{"type":"user","message":{"role":"user","content":"<local-command-stdout>Cleared </local-command-stdout>"}}"#,
        )
        .unwrap();
    assert!(clear_output.is_empty());

    let tool_result = decoder
        .decode_line(
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tool-1","content":"ok"}]}}"#,
        )
        .unwrap();
    assert!(
        tool_result
            .iter()
            .any(|draft| matches!(draft.payload, HarnessEventPayloadV1::ToolOutput(_)))
    );
}

#[test]
fn compaction_status_and_boundary_records_decode_once_in_provider_order() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("compaction-run"),
        StreamId::from("compaction-stream"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"compaction-session"}"#)
        .unwrap();

    let active = decoder
        .decode_line(r#"{"type":"system","subtype":"status","status":"compacting"}"#)
        .unwrap();
    let active = active
        .iter()
        .find_map(|draft| match &draft.payload {
            HarnessEventPayloadV1::Compaction(value) => Some((draft, value)),
            _ => None,
        })
        .unwrap();
    assert_eq!(active.1.state, CompactionState::Active);
    assert_eq!(active.0.provider_sequence, Some(2));

    let duplicate_active = decoder
        .decode_line(r#"{"type":"system","subtype":"status","status":"compacting"}"#)
        .unwrap();
    assert!(duplicate_active.is_empty());

    let completed = decoder
        .decode_line(
            r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"manual","pre_tokens":9876}}"#,
        )
        .unwrap();
    let completed = completed
        .iter()
        .find_map(|draft| match &draft.payload {
            HarnessEventPayloadV1::Compaction(value) => Some((draft, value)),
            _ => None,
        })
        .unwrap();
    assert_eq!(completed.1.state, CompactionState::Completed);
    assert_eq!(completed.1.trigger.as_deref(), Some("manual"));
    assert_eq!(completed.1.pre_tokens, Some(9876));
    assert_eq!(completed.0.provider_sequence, Some(4));
    assert_eq!(
        completed
            .0
            .correlation
            .session_id
            .as_ref()
            .unwrap()
            .as_str(),
        "compaction-session"
    );

    assert!(
        decoder
            .decode_line(r#"{"type":"system","subtype":"compact_boundary"}"#)
            .unwrap()
            .is_empty()
    );
    assert!(
        decoder
            .decode_line(
                r#"{"type":"user","isCompactSummary":true,"message":{"content":"continued"}}"#
            )
            .unwrap()
            .is_empty()
    );
}

#[test]
fn compaction_status_clear_is_defensive_and_unrelated_status_is_ignored() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("compaction-clear-run"),
        StreamId::from("compaction-clear-stream"),
    ));
    decoder
        .decode_line(
            r#"{"type":"system","subtype":"init","session_id":"compaction-clear-session"}"#,
        )
        .unwrap();
    assert!(
        decoder
            .decode_line(r#"{"type":"system","subtype":"status","status":"working"}"#)
            .unwrap()
            .is_empty()
    );
    decoder
        .decode_line(r#"{"type":"system","subtype":"status","status":"compacting"}"#)
        .unwrap();
    let cleared = decoder
        .decode_line(r#"{"type":"system","subtype":"status","status":null}"#)
        .unwrap();
    assert!(cleared.iter().any(|draft| matches!(
        &draft.payload,
        HarnessEventPayloadV1::Compaction(value) if value.state == CompactionState::Cleared
    )));
}

#[test]
fn root_child_and_grandchild_are_separate_canonical_streams() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("run-1"),
        StreamId::from("root-stream"),
    ));
    let init = decoder.decode_line(r#"{"type":"system","subtype":"init","session_id":"conversation-1","model":"claude-sonnet","transcript_path":"opaque://root/%2Fconversation.jsonl"}"#).unwrap();
    let root = init
        .iter()
        .find_map(|draft| match &draft.payload {
            HarnessEventPayloadV1::ThreadDeclared(value) => Some(value),
            _ => None,
        })
        .unwrap();
    assert_eq!(root.thread_id.as_str(), "conversation-1");
    assert_eq!(root.kind, ThreadKind::Root);
    assert_eq!(
        root.provider_thread_ref.as_ref().unwrap().as_str(),
        "opaque://root/%2Fconversation.jsonl"
    );

    decoder.decode_line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"spawn-child","name":"Task","input":{"prompt":"exact child prompt\nline two","subagent_type":"researcher","description":"Find evidence","model":"haiku"}}]}}"#).unwrap();
    let child = decoder.decode_line(r#"{"type":"assistant","agent_id":"child-agent","parent_tool_use_id":"spawn-child","transcript_path":"subagents/agent-child-agent.jsonl","message":{"content":[{"type":"text","text":"child answer"},{"type":"tool_use","id":"spawn-grandchild","name":"Task","input":{"prompt":"exact grandchild prompt","subagent_type":"reader"}}]}}"#).unwrap();
    let child_declared = child
        .iter()
        .find_map(|draft| match &draft.payload {
            HarnessEventPayloadV1::ThreadDeclared(value) => Some(value),
            _ => None,
        })
        .unwrap();
    assert_eq!(child_declared.thread_id.as_str(), "child-agent");
    assert_eq!(
        child_declared.parent_thread_id.as_ref().unwrap().as_str(),
        "conversation-1"
    );
    assert_eq!(
        child_declared
            .caused_by_tool_call_id
            .as_ref()
            .unwrap()
            .as_str(),
        "spawn-child"
    );
    assert_eq!(
        child_declared
            .provider_thread_ref
            .as_ref()
            .unwrap()
            .as_str(),
        "subagents/agent-child-agent.jsonl"
    );
    assert_eq!(
        child_declared
            .agent_metadata
            .as_ref()
            .unwrap()
            .role
            .as_deref(),
        Some("Find evidence")
    );
    assert!(
        child
            .iter()
            .all(|draft| draft.stream_id.as_str() == "root-stream/agent/child-agent")
    );
    let child_input = child
        .iter()
        .find_map(|draft| match &draft.payload {
            HarnessEventPayloadV1::TurnInput(value) => Some(value),
            _ => None,
        })
        .unwrap();
    assert_eq!(child_input.content, "exact child prompt\nline two");
    assert_eq!(child_input.provenance, TurnInputProvenance::Agent);

    let grandchild = decoder.decode_line(r#"{"type":"assistant","agent_id":"grandchild-agent","parent_tool_use_id":"spawn-grandchild","transcript_path":"subagents/agent-grandchild-agent.jsonl","message":{"content":[{"type":"text","text":"grandchild answer"}]}}"#).unwrap();
    let declaration = grandchild
        .iter()
        .find_map(|draft| match &draft.payload {
            HarnessEventPayloadV1::ThreadDeclared(value) => Some(value),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        declaration.parent_thread_id.as_ref().unwrap().as_str(),
        "child-agent"
    );
    assert_eq!(
        declaration
            .caused_by_tool_call_id
            .as_ref()
            .unwrap()
            .as_str(),
        "spawn-grandchild"
    );
    assert!(
        grandchild
            .iter()
            .all(|draft| draft.stream_id.as_str() == "root-stream/agent/grandchild-agent")
    );
    assert_ne!(child[0].stream_id, grandchild[0].stream_id);
}

#[test]
fn live_content_reasoning_plan_tools_usage_and_terminal_outcome_map_neutrally() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("run-2"),
        StreamId::from("stream-2"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"conversation-2"}"#)
        .unwrap();
    decoder
        .decode_line(
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"assistant-item-1"}}}"#,
        )
        .unwrap();
    let delta = decoder.decode_line(r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"part"}}}"#).unwrap();
    assert!(matches!(delta[0].payload, HarnessEventPayloadV1::Text(_)));
    assert_eq!(delta[0].semantics, UpdateSemantics::Delta);
    assert_eq!(
        delta[0]
            .correlation
            .item_id
            .as_ref()
            .map(|item_id| item_id.as_str()),
        Some("assistant-item-1:block:0")
    );
    let thinking = decoder.decode_line(r#"{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"reason"}}"#).unwrap();
    assert!(matches!(
        thinking[0].payload,
        HarnessEventPayloadV1::Reasoning(_)
    ));

    let assistant = decoder.decode_line(r#"{"type":"assistant","message":{"usage":{"input_tokens":10,"cache_read_input_tokens":4,"cache_creation_input_tokens":2,"output_tokens":3},"content":[{"type":"text","text":"snapshot"},{"type":"tool_use","id":"todo","name":"TodoWrite","input":{"todos":[{"id":"a","content":"First","status":"in_progress"}]}},{"type":"tool_use","id":"bash","name":"Bash","input":{"command":"pwd"}}]}}"#).unwrap();
    assert!(
        assistant
            .iter()
            .any(|draft| matches!(draft.payload, HarnessEventPayloadV1::Usage(_)))
    );
    assert!(
        assistant
            .iter()
            .any(|draft| matches!(draft.payload, HarnessEventPayloadV1::Plan(_)))
    );
    assert_eq!(
        assistant
            .iter()
            .filter(|draft| matches!(draft.payload, HarnessEventPayloadV1::ToolCall(_)))
            .count(),
        2
    );

    let result = decoder.decode_line(r#"{"type":"result","subtype":"success","result":"done","structured_output":{"ok":true},"duration_ms":4321,"num_turns":7,"total_cost_usd":0.42,"modelUsage":{"sonnet":{"contextWindow":180000},"opus":{"contextWindow":200000}},"usage":{"input_tokens":20,"output_tokens":5}}"#).unwrap();
    let outcome = result
        .iter()
        .find_map(|draft| match &draft.payload {
            HarnessEventPayloadV1::RunFinished(value) => Some(value),
            _ => None,
        })
        .unwrap();
    assert_eq!(outcome.status, CompletionStatus::Completed);
    assert_eq!(outcome.result_text.as_deref(), Some("done"));
    assert_eq!(outcome.structured_output.as_ref().unwrap()["ok"], true);
    assert_eq!(outcome.usage.as_ref().unwrap().tokens.output_tokens, 5);
    assert_eq!(outcome.metrics.duration_ms, Some(4321));
    assert_eq!(outcome.metrics.turn_count, Some(7));
    assert_eq!(outcome.metrics.total_cost_usd, Some(0.42));
    assert_eq!(outcome.metrics.context_tokens, Some(0));
    assert_eq!(outcome.metrics.context_window, Some(200_000));
}

#[test]
fn tool_progress_is_a_running_delta_and_terminal_result_remains_a_snapshot() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("tool-progress-run"),
        StreamId::from("tool-progress-stream"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"tool-progress-session"}"#)
        .unwrap();
    decoder
        .decode_line(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tool-1","name":"Bash","input":{"command":"sleep 2"}}]}}"#,
        )
        .unwrap();

    let first = decoder
        .decode_line(
            r#"{"type":"tool_progress","tool_use_id":"tool-1","tool_name":"Bash","parent_tool_use_id":null,"elapsed_time_seconds":1.25,"task_id":"task-1","uuid":"event-1","session_id":"tool-progress-session"}"#,
        )
        .unwrap();
    let second = decoder
        .decode_line(
            r#"{"type":"tool_progress","tool_use_id":"tool-1","tool_name":"Bash","parent_tool_use_id":null,"elapsed_time_seconds":2.5,"task_id":"task-1","uuid":"event-2","session_id":"tool-progress-session"}"#,
        )
        .unwrap();
    let progress_events = first.into_iter().chain(second).collect::<Vec<_>>();
    let progress = progress_events
        .iter()
        .filter_map(|draft| match draft.payload {
            HarnessEventPayloadV1::ToolOutput(ref output) => Some((draft, output)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(progress.len(), 2);
    assert!(progress[0].0.provider_sequence < progress[1].0.provider_sequence);
    for (draft, output) in &progress {
        assert_eq!(output.tool_call_id.as_str(), "tool-1");
        assert_eq!(output.status, ToolStatus::Running);
        assert_eq!(draft.semantics, UpdateSemantics::Delta);
        assert_eq!(output.content_semantics, UpdateSemantics::Delta);
        assert_eq!(output.output["kind"], "progress");
        assert_eq!(output.output["tool_name"], "Bash");
        assert_eq!(output.output["task_id"], "task-1");
        assert!(output.output.get("elapsed_time_seconds").is_none());
    }
    assert_eq!(progress[0].1.output["elapsed_seconds"], 1.25);
    assert_eq!(progress[1].1.output["elapsed_seconds"], 2.5);

    let terminal = decoder
        .decode_line(
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool-1","content":"done"}]}}"#,
        )
        .unwrap();
    let terminal = terminal
        .iter()
        .find_map(|draft| match draft.payload {
            HarnessEventPayloadV1::ToolOutput(ref output) => Some((draft, output)),
            _ => None,
        })
        .unwrap();
    assert!(progress[1].0.provider_sequence < terminal.0.provider_sequence);
    assert_eq!(terminal.1.status, ToolStatus::Completed);
    assert_eq!(terminal.1.content_semantics, UpdateSemantics::Snapshot);
    assert_eq!(terminal.1.output, "done");
}

#[test]
fn tool_progress_rejects_malformed_identity_and_metadata_deterministically() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("malformed-tool-progress-run"),
        StreamId::from("malformed-tool-progress-stream"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"malformed-tool-progress"}"#)
        .unwrap();

    for (line, expected) in [
        (
            r#"{"type":"tool_progress","tool_name":"Bash","elapsed_time_seconds":1}"#,
            "tool_progress has no tool_use_id",
        ),
        (
            r#"{"type":"tool_progress","tool_use_id":"","tool_name":"Bash","elapsed_time_seconds":1}"#,
            "tool_progress tool_use_id is empty",
        ),
        (
            r#"{"type":"tool_progress","tool_use_id":"tool-1","tool_name":"Bash","elapsed_time_seconds":"1"}"#,
            "tool_progress elapsed_time_seconds is not a non-negative number",
        ),
        (
            r#"{"type":"tool_progress","tool_use_id":"tool-1","tool_name":"Bash","elapsed_time_seconds":-1}"#,
            "tool_progress elapsed_time_seconds is not a non-negative number",
        ),
        (
            r#"{"type":"tool_progress","tool_use_id":"tool-1","tool_name":"Bash","elapsed_time_seconds":1,"task_id":42}"#,
            "tool_progress task_id is not a string",
        ),
    ] {
        let error = decoder.decode_line(line).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    }

    // Tool results and progress may be observed on a stream whose call was
    // persisted before the current decoder started. Preserve the opaque ID so
    // the projection can correlate it without maintaining provider state.
    let orphan = decoder
        .decode_line(
            r#"{"type":"tool_progress","tool_use_id":"unknown-tool","tool_name":"FutureTool","elapsed_time_seconds":0}"#,
        )
        .unwrap();
    assert!(orphan.iter().any(|draft| matches!(
        &draft.payload,
        HarnessEventPayloadV1::ToolOutput(output)
            if output.tool_call_id.as_str() == "unknown-tool"
                && output.output["tool_name"] == "FutureTool"
    )));
}

#[test]
fn result_cost_is_preserved_without_a_usage_object() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("run-cost-only"),
        StreamId::from("stream-cost-only"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"cost-only"}"#)
        .unwrap();
    let result = decoder
        .decode_line(
            r#"{"type":"result","subtype":"success","result":"done","duration_ms":9,"num_turns":2,"total_cost_usd":0.375}"#,
        )
        .unwrap();
    let outcome = result
        .iter()
        .find_map(|draft| match &draft.payload {
            HarnessEventPayloadV1::RunFinished(outcome) => Some(outcome),
            _ => None,
        })
        .unwrap();
    assert!(outcome.usage.is_none());
    assert_eq!(outcome.metrics.total_cost_usd, Some(0.375));
    assert_eq!(outcome.metrics.duration_ms, Some(9));
    assert_eq!(outcome.metrics.turn_count, Some(2));
}

#[test]
fn command_lifecycle_records_are_silent_during_replay() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("run"),
        StreamId::from("stream"),
    ));
    for status in ["queued", "started", "completed"] {
        let frame = serde_json::json!({
            "type": "command_lifecycle",
            "subtype": status,
            "uuid": "steering-command",
            "session_id": "provider-session",
        });
        assert!(decoder.decode_line(&frame.to_string()).unwrap().is_empty());
    }
}

#[test]
fn unknown_records_are_contained_but_malformed_records_fail_without_ids() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("run"),
        StreamId::from("stream"),
    ));
    let unknown = decoder
        .decode_line(r#"{"type":"future_record","new":true}"#)
        .unwrap();
    assert_eq!(unknown.len(), 1);
    assert!(matches!(
        unknown[0].payload,
        HarnessEventPayloadV1::Warning(_)
    ));
    assert!(unknown[0].correlation.thread_id.is_none());
    assert!(unknown[0].correlation.session_id.is_none());
    assert_eq!(
        unknown[0].correlation.run_id.as_ref().unwrap().as_str(),
        "run"
    );
    assert!(decoder.decode_line("{broken").is_err());
    assert!(decoder.decode_line(r#"{"field":"without-type"}"#).is_err());
}

#[test]
fn top_level_controls_and_ask_user_tool_calls_both_decode_canonically() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("run-control"),
        StreamId::from("stream-control"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"control-session"}"#)
        .unwrap();
    let control = decoder.decode_line(r#"{"type":"control_request","request_id":"request-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"pwd"},"tool_use_id":"tool-1"}}"#).unwrap();
    assert!(matches!(
        &control[0].payload,
        HarnessEventPayloadV1::ControlRequested(request)
            if request.request_id.as_str() == "request-1"
    ));

    let assistant = decoder.decode_line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"ask-1","name":"AskUserQuestion","input":{"questions":[]}}]}}"#).unwrap();
    assert!(assistant.iter().any(|draft| matches!(
        &draft.payload,
        HarnessEventPayloadV1::ToolCall(tool)
            if tool.name == "AskUserQuestion" && tool.tool_call_id.as_str() == "ask-1"
    )));
    assert!(
        !assistant
            .iter()
            .any(|draft| matches!(draft.payload, HarnessEventPayloadV1::ControlRequested(_)))
    );
}

#[test]
fn subagent_records_wait_for_spawn_lineage_and_preserve_explicit_locator() {
    let mut child_before_spawn = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("run-buffer"),
        StreamId::from("stream-buffer"),
    ));
    child_before_spawn
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"root"}"#)
        .unwrap();
    let buffered = child_before_spawn.decode_line(r#"{"type":"assistant","agent_id":"child","parent_tool_use_id":"spawn","transcript_path":"subagents/agent-child.jsonl","message":{"content":[{"type":"text","text":"child first"}]}}"#).unwrap();
    assert!(buffered.is_empty());
    let flushed = child_before_spawn.decode_line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"spawn","name":"Task","input":{"prompt":"exact prompt","subagent_type":"researcher"}}]}}"#).unwrap();
    let declaration_index = flushed
        .iter()
        .position(|draft| matches!(draft.payload, HarnessEventPayloadV1::ThreadDeclared(_)))
        .unwrap();
    let text_index = flushed.iter().position(|draft| matches!(&draft.payload, HarnessEventPayloadV1::Text(text) if text.text == "child first")).unwrap();
    assert!(declaration_index < text_index);
    let declaration = match &flushed[declaration_index].payload {
        HarnessEventPayloadV1::ThreadDeclared(value) => value,
        _ => unreachable!(),
    };
    assert_eq!(
        declaration.parent_thread_id.as_ref().unwrap().as_str(),
        "root"
    );
    assert_eq!(
        declaration
            .caused_by_tool_call_id
            .as_ref()
            .unwrap()
            .as_str(),
        "spawn"
    );
    assert_eq!(
        declaration.provider_thread_ref.as_ref().unwrap().as_str(),
        "subagents/agent-child.jsonl"
    );
}

#[test]
fn real_init_waits_for_a_canonical_root_locator_and_never_amends_declaration() {
    let resolver = Arc::new(|session_id: &SessionId| {
        Ok(Some(ProviderThreadRef::new(format!(
            "surface://transcripts/{}",
            session_id.as_str()
        ))))
    });
    let mut configured = ClaudeStreamDecoder::with_root_locator_resolver(
        ClaudeDecodeContext::one_shot(
            RunId::from("configured-run"),
            StreamId::from("configured-stream"),
        ),
        Some(resolver),
    );
    let events = configured
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"real-init"}"#)
        .unwrap();
    let declaration = events
        .iter()
        .find_map(|draft| match &draft.payload {
            HarnessEventPayloadV1::ThreadDeclared(declaration) => Some(declaration),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        declaration.provider_thread_ref.as_ref().unwrap().as_str(),
        "surface://transcripts/real-init"
    );

    let mut later = ClaudeStreamDecoder::with_root_locator_resolver(
        ClaudeDecodeContext::one_shot(RunId::from("later-run"), StreamId::from("later-stream")),
        Some(Arc::new(|_: &SessionId| Ok(None))),
    );
    assert!(
        later
            .decode_line(r#"{"type":"system","subtype":"init","session_id":"later-init"}"#)
            .unwrap()
            .is_empty()
    );
    assert!(
        later
            .decode_line(
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"buffered"}]}}"#
            )
            .unwrap()
            .is_empty()
    );
    let events = later
        .resolve_root_locator(ProviderThreadRef::from("surface://later/root.jsonl"))
        .unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|draft| matches!(draft.payload, HarnessEventPayloadV1::ThreadDeclared(_)))
            .count(),
        1
    );
    assert!(events.iter().any(
        |draft| matches!(&draft.payload, HarnessEventPayloadV1::Text(text) if text.text == "buffered")
    ));
    assert!(
        later
            .resolve_root_locator(ProviderThreadRef::from("surface://different.jsonl"))
            .is_err()
    );
}

#[test]
fn ask_user_controls_and_provider_cancellations_decode_neutrally() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("questions-run"),
        StreamId::from("questions-stream"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"questions-session"}"#)
        .unwrap();
    let events = decoder.decode_line(r#"{"type":"control_request","request_id":"question-1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","tool_use_id":"question-tool","input":{"questions":[{"question":"Which environment?","header":"Environment","options":[{"label":"Staging","description":"Use staging"},{"label":"Production","description":"Use production"}],"multiSelect":false}]}}}"#).unwrap();
    let request = events
        .iter()
        .find_map(|draft| match &draft.payload {
            HarnessEventPayloadV1::ControlRequested(request) => Some(request),
            _ => None,
        })
        .unwrap();
    match &request.request {
        ControlRequest::UserQuestion { questions } => {
            assert_eq!(questions[0].id, "Which environment?");
            assert_eq!(questions[0].prompt, "Which environment?");
            assert_eq!(questions[0].header.as_deref(), Some("Environment"));
            assert_eq!(questions[0].options[0].id, "Staging");
            assert!(!questions[0].multiple);
        }
        other => panic!("expected user question, got {other:?}"),
    }
    let presentation = request.presentation.as_ref().unwrap();
    assert_eq!(presentation.tool_name.as_deref(), Some("AskUserQuestion"));
    assert_eq!(
        presentation.tool_call_id.as_ref().unwrap().as_str(),
        "question-tool"
    );
    assert_eq!(
        presentation.input.as_ref().unwrap()["questions"][0]["header"],
        "Environment"
    );
    assert_eq!(
        presentation.message.as_deref(),
        Some("AskUserQuestion needs approval")
    );

    let events = decoder
        .decode_line(r#"{"type":"control_cancel_request","request_id":"question-1"}"#)
        .unwrap();
    assert!(events.iter().any(|draft| matches!(
        &draft.payload,
        HarnessEventPayloadV1::ControlResolved(resolution)
            if resolution.source == vertebrae_core::session::ResolutionSource::Provider
                && resolution.decision == Some(ControlDecision::Cancel)
    )));
}

#[test]
fn nested_unknown_records_warn_and_malformed_known_shapes_fail() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("nested-hardening-run"),
        StreamId::from("nested-hardening-stream"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"nested-hardening"}"#)
        .unwrap();
    let warning = decoder
        .decode_line(r#"{"type":"stream_event","event":{"type":"future_nested_event"}}"#)
        .unwrap();
    assert!(warning.iter().any(|draft| matches!(
        &draft.payload,
        HarnessEventPayloadV1::Warning(warning)
            if warning.code.as_deref() == Some("claude_unknown_stream_event")
    )));
    let error = decoder
        .decode_line(
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta"}}}"#,
        )
        .unwrap_err();
    assert!(error.to_string().contains("text_delta has no text"));
}

#[test]
fn message_content_validation_rejects_every_malformed_known_boundary() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("message-validation-run"),
        StreamId::from("message-validation-stream"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"message-validation"}"#)
        .unwrap();

    for (name, line, expected) in [
        (
            "missing message",
            r#"{"type":"assistant"}"#,
            "has no message",
        ),
        (
            "non-object message",
            r#"{"type":"assistant","message":[]}"#,
            "message is not an object",
        ),
        (
            "missing content",
            r#"{"type":"assistant","message":{}}"#,
            "has no content",
        ),
        (
            "non-array content",
            r#"{"type":"assistant","message":{"content":{}}}"#,
            "content is not an array",
        ),
        (
            "non-object block",
            r#"{"type":"assistant","message":{"content":[42]}}"#,
            "content block 1 is not an object",
        ),
        (
            "block missing type",
            r#"{"type":"assistant","message":{"content":[{}]}}"#,
            "content block has no type",
        ),
        (
            "text missing text",
            r#"{"type":"assistant","message":{"content":[{"type":"text"}]}}"#,
            "text content block has no text",
        ),
        (
            "thinking wrong shape",
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":7}]}}"#,
            "thinking is not a string",
        ),
        (
            "tool use missing id",
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{}}]}}"#,
            "tool_use content block has no id",
        ),
        (
            "tool use missing name",
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tool-1","input":{}}]}}"#,
            "tool_use content block has no name",
        ),
        (
            "tool use missing input",
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tool-1","name":"Read"}]}}"#,
            "tool_use content block has no input",
        ),
        (
            "tool use empty id",
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"","name":"Read","input":{}}]}}"#,
            "tool_use content block id is empty",
        ),
        (
            "tool result missing id",
            r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"ok"}]}}"#,
            "tool_result content block has no tool_use_id",
        ),
        (
            "tool result missing content",
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool-1"}]}}"#,
            "tool_result content block has no content",
        ),
        (
            "tool result invalid error flag",
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool-1","content":"bad","is_error":"yes"}]}}"#,
            "is_error is not a boolean",
        ),
        (
            "invalid usage",
            r#"{"type":"assistant","message":{"usage":3,"content":[]}}"#,
            "usage is not an object",
        ),
        (
            "invalid todo nesting",
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"todo-1","name":"TodoWrite","input":{"todos":["bad"]}}]}}"#,
            "TodoWrite item 1 is not an object",
        ),
        (
            "invalid ignored image",
            r#"{"type":"user","message":{"content":[{"type":"image","source":"bad"}]}}"#,
            "image content block has no source object",
        ),
    ] {
        let error = match decoder.decode_line(line) {
            Ok(_) => panic!("{name} should fail"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains(expected),
            "{name}: expected {expected:?}, got {error}"
        );
    }
}

#[test]
fn unknown_message_blocks_warn_and_known_ignored_blocks_are_explicit_noops() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("content-kind-run"),
        StreamId::from("content-kind-stream"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"content-kind"}"#)
        .unwrap();
    let events = decoder.decode_line(r#"{"type":"assistant","message":{"content":[{"type":"future_content","payload":{"ok":true}},{"type":"text","text":"continued"}]}}"#).unwrap();
    assert!(events.iter().any(|draft| matches!(
        &draft.payload,
        HarnessEventPayloadV1::Warning(warning)
            if warning.code.as_deref() == Some("claude_unknown_content_block")
    )));
    assert!(events.iter().any(
        |draft| matches!(&draft.payload, HarnessEventPayloadV1::Text(text) if text.text == "continued")
    ));

    let ignored = decoder.decode_line(r#"{"type":"assistant","message":{"content":[{"type":"redacted_thinking","data":"opaque"},{"type":"image","source":{"type":"base64","data":"opaque"}},{"type":"document","source":{"type":"text","data":"opaque"}},{"type":"tool_result","tool_use_id":"tool-ignored","content":"ok"}]}}"#).unwrap();
    assert!(ignored.is_empty());
    let ignored = decoder.decode_line(r#"{"type":"user","message":{"content":[{"type":"text","text":"echo"},{"type":"tool_use","id":"ignored-use","name":"Read","input":{}}]}}"#).unwrap();
    assert!(ignored.is_empty());
}

fn configured_decoder(context: ClaudeDecodeContext) -> ClaudeStreamDecoder {
    ClaudeStreamDecoder::with_root_locator_resolver(
        context,
        Some(Arc::new(|session_id: &SessionId| {
            Ok(Some(ProviderThreadRef::new(format!(
                "fixture://root/{}",
                session_id.as_str()
            ))))
        })),
    )
}

#[test]
fn interleaved_telemetry_does_not_orphan_an_in_progress_text_blocks_item_id() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("run-interleaved"),
        StreamId::from("stream-interleaved"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"session"}"#)
        .unwrap();
    decoder
        .decode_line(
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg"}}}"#,
        )
        .unwrap();
    let before = decoder.decode_line(r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hello "}}}"#).unwrap();
    // Telemetry records (status pings, tool progress, rate limit info) can
    // legitimately arrive mid-block, between deltas of the same still-open
    // content block. They must not sever the block's correlation identity.
    assert!(
        decoder
            .decode_line(r#"{"type":"system","subtype":"status","status":"requesting"}"#)
            .unwrap()
            .is_empty()
    );
    let after = decoder.decode_line(r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"world"}}}"#).unwrap();
    assert!(before[0].correlation.item_id.is_some());
    assert_eq!(before[0].correlation.item_id, after[0].correlation.item_id);
}

#[test]
fn text_blocks_keep_identity_from_deltas_to_snapshot() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("run"),
        StreamId::from("stream"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"session"}"#)
        .unwrap();
    decoder
        .decode_line(
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg"}}}"#,
        )
        .unwrap();
    let first = decoder.decode_line(r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"one"}}}"#).unwrap();
    let second = decoder.decode_line(r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"two"}}}"#).unwrap();
    let complete = decoder.decode_line(r#"{"type":"assistant","uuid":"different-envelope-id","message":{"id":"msg","content":[{"type":"text","text":"one"},{"type":"text","text":"two"}]}}"#).unwrap();
    let texts: Vec<_> = complete
        .iter()
        .filter(|d| matches!(d.payload, HarnessEventPayloadV1::Text(_)))
        .collect();
    assert_eq!(texts.len(), 2);
    assert_eq!(first[0].correlation.item_id, texts[0].correlation.item_id);
    assert_eq!(second[0].correlation.item_id, texts[1].correlation.item_id);
    assert_ne!(texts[0].correlation.item_id, texts[1].correlation.item_id);
    decoder
        .decode_line(
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"next"}}}"#,
        )
        .unwrap();
    let error = decoder
        .decode_line(
            r#"{"type":"stream_event","event":{"type":"error","error":{"message":"interrupted"}}}"#,
        )
        .unwrap();
    assert!(error[0].correlation.item_id.is_none());
}

#[test]
fn text_after_a_per_block_thinking_snapshot_keeps_its_streamed_item_id() {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("run"),
        StreamId::from("stream"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"session"}"#)
        .unwrap();
    decoder
        .decode_line(
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg"}}}"#,
        )
        .unwrap();
    decoder.decode_line(r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}}"#).unwrap();
    // Claude emits a single-block assistant snapshot for each content block
    // before `message_stop`; it must not sever the message's identity for
    // the blocks that stream after it.
    decoder.decode_line(r#"{"type":"assistant","message":{"id":"msg","content":[{"type":"thinking","thinking":"","signature":"sig"}]}}"#).unwrap();
    decoder
        .decode_line(r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#)
        .unwrap();
    decoder.decode_line(r#"{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}}"#).unwrap();
    let first = decoder.decode_line(r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"hello "}}}"#).unwrap();
    let second = decoder.decode_line(r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"world"}}}"#).unwrap();
    let complete = decoder.decode_line(r#"{"type":"assistant","message":{"id":"msg","content":[{"type":"text","text":"hello world"}]}}"#).unwrap();
    decoder
        .decode_line(r#"{"type":"stream_event","event":{"type":"content_block_stop","index":1}}"#)
        .unwrap();
    let expected = Some("msg:block:1");
    assert_eq!(
        first[0].correlation.item_id.as_ref().map(|id| id.as_str()),
        expected
    );
    assert_eq!(
        second[0].correlation.item_id.as_ref().map(|id| id.as_str()),
        expected
    );
    let texts: Vec<_> = complete
        .iter()
        .filter(|d| matches!(d.payload, HarnessEventPayloadV1::Text(_)))
        .collect();
    assert_eq!(texts.len(), 1);
    assert_eq!(
        texts[0]
            .correlation
            .message_id
            .as_ref()
            .map(|id| id.as_str()),
        Some("msg")
    );
    assert_eq!(
        texts[0].correlation.item_id.as_ref().map(|id| id.as_str()),
        expected
    );
    decoder
        .decode_line(r#"{"type":"stream_event","event":{"type":"message_stop"}}"#)
        .unwrap();
    let orphan = decoder.decode_line(r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"late"}}}"#).unwrap();
    let orphan_id = orphan[0].correlation.item_id.as_ref().map(|id| id.as_str());
    // A delta outside any provider message still gets a generated identity,
    // never the stopped message's.
    assert!(
        orphan_id.is_some_and(|id| id.starts_with("claude-message:") && id.ends_with(":block:0"))
    );
    let again = decoder.decode_line(r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":" more"}}}"#).unwrap();
    assert_eq!(
        again[0].correlation.item_id.as_ref().map(|id| id.as_str()),
        orphan_id
    );
}

fn item_ids(drafts: &[vertebrae_core::session::HarnessEventDraftV1]) -> Vec<(String, String)> {
    drafts
        .iter()
        .filter_map(|draft| {
            let kind = match &draft.payload {
                HarnessEventPayloadV1::Text(_) => "text",
                HarnessEventPayloadV1::Reasoning(_) => "reasoning",
                HarnessEventPayloadV1::Plan(_) => "plan",
                _ => return None,
            };
            Some((
                kind.to_owned(),
                draft.correlation.item_id.as_ref()?.as_str().to_owned(),
            ))
        })
        .collect()
}

fn decode_all(lines: &[&str]) -> Vec<vertebrae_core::session::HarnessEventDraftV1> {
    let mut decoder = configured_decoder(ClaudeDecodeContext::one_shot(
        RunId::from("run"),
        StreamId::from("stream"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"session"}"#)
        .unwrap();
    lines
        .iter()
        .flat_map(|line| decoder.decode_line(line).unwrap())
        .collect()
}

const THINKING_SNAPSHOT: &str = r#"{"type":"assistant","message":{"id":"msg","content":[{"type":"thinking","thinking":"plan it","signature":"sig"}]}}"#;
const FIRST_TEXT_SNAPSHOT: &str =
    r#"{"type":"assistant","message":{"id":"msg","content":[{"type":"text","text":"first"}]}}"#;
const TODO_SNAPSHOT: &str = r#"{"type":"assistant","message":{"id":"msg","content":[{"type":"tool_use","id":"todo-1","name":"TodoWrite","input":{"todos":[{"content":"step","status":"pending"}]}}]}}"#;
const SECOND_TEXT_SNAPSHOT: &str =
    r#"{"type":"assistant","message":{"id":"msg","content":[{"type":"text","text":"second"}]}}"#;

#[test]
fn every_updatable_item_keeps_one_id_across_deltas_snapshots_and_replay() {
    let live = decode_all(&[
        r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg"}}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"plan "}}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"it"}}}"#,
        THINKING_SNAPSHOT,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"first"}}}"#,
        FIRST_TEXT_SNAPSHOT,
        TODO_SNAPSHOT,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":3,"delta":{"type":"text_delta","text":"second"}}}"#,
        SECOND_TEXT_SNAPSHOT,
        r#"{"type":"stream_event","event":{"type":"message_stop"}}"#,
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
    .map(|(kind, id)| (kind.to_owned(), id.to_owned()));
    assert_eq!(item_ids(&live), expected);

    // A transcript stores one record per block and no stream events; each
    // snapshot keeps the identity its live deltas had.
    let replay = decode_all(&[
        THINKING_SNAPSHOT,
        FIRST_TEXT_SNAPSHOT,
        TODO_SNAPSHOT,
        SECOND_TEXT_SNAPSHOT,
    ]);
    let snapshots: Vec<_> = expected
        .iter()
        .enumerate()
        .filter(|(index, _)| [2, 4, 5, 7].contains(index))
        .map(|(_, id)| id.clone())
        .collect();
    assert_eq!(item_ids(&replay), snapshots);
}

#[test]
fn historical_init_recovers_only_reported_tiers_without_inferring_from_model() {
    for (state, expected) in [
        (Some("on"), Some(SpeedTier::Fast)),
        (Some("off"), Some(SpeedTier::Default)),
        (Some("cooldown"), Some(SpeedTier::Default)),
        (Some("future"), None),
        (None, None),
    ] {
        let context =
            ClaudeDecodeContext::one_shot(RunId::from("history"), StreamId::from("history"));
        let mut decoder = configured_decoder(context);
        let mut init = serde_json::json!({"type":"system","subtype":"init","session_id":"history","model":"claude-opus-5"});
        if let Some(state) = state {
            init["fast_mode_state"] = serde_json::json!(state);
        }
        let events = decoder.decode_line(&init.to_string()).unwrap();
        let status = events.iter().find_map(|event| match &event.payload {
            HarnessEventPayloadV1::SessionStarted(start) => start.speed_tier_status.as_ref(),
            _ => None,
        });
        assert_eq!(status.and_then(|status| status.active), expected);
        assert!(status.is_none_or(|status| status.requested.is_none()));
    }
    let mut context =
        ClaudeDecodeContext::one_shot(RunId::from("request"), StreamId::from("request"));
    context.requested_speed_tier = Some(SpeedTier::Default);
    let mut decoder = configured_decoder(context);
    let events = decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"request"}"#)
        .unwrap();
    let status = events
        .iter()
        .find_map(|event| match &event.payload {
            HarnessEventPayloadV1::SessionStarted(start) => start.speed_tier_status.as_ref(),
            _ => None,
        })
        .unwrap();
    assert_eq!(status.requested, Some(SpeedTier::Default));
    assert_eq!(status.active, None);
}

#[test]
fn child_lineage_matches_the_ordered_transcript_across_spawn_positions() {
    use serde_json::json;

    const COUNT: usize = 160;
    for spawn_at in 0..=COUNT {
        let mut decoder = ClaudeStreamDecoder::new(ClaudeDecodeContext::one_shot(
            RunId::new("run"),
            StreamId::new("stream"),
        ));
        decoder
            .decode_line(r#"{"type":"system","subtype":"init","session_id":"root"}"#)
            .unwrap();
        let mut seen = Vec::new();
        let mut declarations = 0;
        let mut source_position = 1;
        for position in 0..=COUNT {
            let mut input = Vec::new();
            if position == spawn_at {
                input.push(json!({"type":"assistant","message":{"content":[
                    {"type":"tool_use","id":"spawn","name":"Task","input":{"prompt":"work"}}
                ]}}));
            }
            if position < COUNT {
                input.push(
                    json!({"type":"assistant","agent_id":"child","parent_tool_use_id":"spawn",
                    "message":{"content":[{"type":"text","text":position.to_string()}]}}),
                );
            }
            for value in input {
                source_position += 1;
                let timestamp = chrono::DateTime::from_timestamp(source_position, 0).unwrap();
                for draft in decoder
                    .decode_line_at(&value.to_string(), timestamp)
                    .unwrap()
                {
                    match draft.payload {
                        HarnessEventPayloadV1::ThreadDeclared(child) => {
                            declarations += 1;
                            assert_eq!(declarations, 1);
                            assert_eq!(child.thread_id.as_str(), "child");
                            assert_eq!(child.parent_thread_id.unwrap().as_str(), "root");
                            assert_eq!(child.caused_by_tool_call_id.unwrap().as_str(), "spawn");
                            assert_eq!(
                                child.provider_thread_ref.unwrap().as_str(),
                                "claude://agent/child"
                            );
                        }
                        HarnessEventPayloadV1::Text(text) => {
                            assert_eq!(declarations, 1);
                            assert_eq!(draft.correlation.thread_id.unwrap().as_str(), "child");
                            let index = text.text.parse::<usize>().unwrap();
                            let source_position = 2 + index + usize::from(index >= spawn_at);
                            assert_eq!(draft.provider_sequence, Some(source_position as u64));
                            assert_eq!(draft.timestamp.timestamp(), source_position as i64);
                            seen.push(index);
                        }
                        HarnessEventPayloadV1::Warning(warning) => panic!("{}", warning.message),
                        _ => {}
                    }
                }
            }
            let expected = if position < spawn_at {
                0
            } else {
                (position + 1).min(COUNT)
            };
            assert_eq!(seen, (0..expected).collect::<Vec<_>>());
        }
        assert!(decoder.unresolved_diagnostics().is_empty());
    }
}

#[test]
fn unresolved_byte_budget_preserves_admitted_records_and_recovers_capacity() {
    use serde_json::json;

    let mut decoder = ClaudeStreamDecoder::new(ClaudeDecodeContext::one_shot(
        RunId::new("run"),
        StreamId::new("stream"),
    ));
    decoder
        .decode_line(r#"{"type":"system","subtype":"init","session_id":"root"}"#)
        .unwrap();
    let record = |agent: &str, spawn: &str, text: &str| {
        json!({
        "type":"assistant","agent_id":agent,"parent_tool_use_id":spawn,
        "message":{"content":[{"type":"text","text":text}]}})
    };
    let spawn = |id: &str| {
        json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":id,"name":"Agent","input":{"prompt":"work"}}
        ]}})
    };
    let admitted = "a".repeat(3 * 1024 * 1024);
    let rejected = "b".repeat(3 * 1024 * 1024);
    assert!(
        decoder
            .decode_line(&record("first", "spawn-1", &admitted).to_string())
            .unwrap()
            .is_empty()
    );
    for attempt in 0..3 {
        let events = decoder
            .decode_line(&record("second", "spawn-2", &rejected).to_string())
            .unwrap();
        assert_eq!(events.len(), usize::from(attempt == 0));
        for event in events {
            assert!(
                matches!(event.payload, HarnessEventPayloadV1::Warning(warning)
                if warning.code.as_deref() == Some("claude_pending_buffer_overflow"))
            );
        }
    }
    for (id, expected) in [("spawn-1", Some(&admitted)), ("spawn-2", None)] {
        let events = decoder.decode_line(&spawn(id).to_string()).unwrap();
        assert_eq!(
            events.iter().find_map(|draft| match &draft.payload {
                HarnessEventPayloadV1::Text(text) => Some(&text.text),
                _ => None,
            }),
            expected
        );
    }
    // A different unresolved agent can now use the same space.
    assert!(
        decoder
            .decode_line(&record("third", "spawn-3", &rejected).to_string())
            .unwrap()
            .is_empty()
    );
    let events = decoder.decode_line(&spawn("spawn-3").to_string()).unwrap();
    assert!(events.iter().any(
        |draft| matches!(&draft.payload, HarnessEventPayloadV1::Text(text) if text.text == rejected)
    ));
    assert!(decoder.unresolved_diagnostics().is_empty());
}

#[test]
fn deferred_root_falls_back_when_unresolved_children_exhaust_the_shared_budget() {
    use serde_json::json;

    let mut decoder = ClaudeStreamDecoder::with_root_locator_resolver(
        ClaudeDecodeContext::one_shot(RunId::new("run"), StreamId::new("stream")),
        Some(Arc::new(|_: &SessionId| Ok(None))),
    );
    let inputs = [
        json!({"type":"system","subtype":"init","session_id":"root"}),
        json!({"type":"assistant","agent_id":"orphan","message":{"content":[
            {"type":"text","text":"c".repeat(3 * 1024 * 1024)}
        ]}}),
        json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"r".repeat(2 * 1024 * 1024)}
        ]}}),
        json!({"type":"result","subtype":"success","result":"done"}),
    ];
    let mut seen = Vec::new();
    for input in inputs {
        for event in decoder.decode_line(&input.to_string()).unwrap() {
            match event.payload {
                HarnessEventPayloadV1::ThreadDeclared(thread) => {
                    assert_eq!(
                        thread.provider_thread_ref.unwrap().as_str(),
                        "claude://session/root"
                    );
                    seen.push("root declared");
                }
                HarnessEventPayloadV1::Text(text) => {
                    assert!(text.text.bytes().all(|byte| byte == b'r'));
                    assert_eq!(text.text.len(), 2 * 1024 * 1024);
                    seen.push("root text");
                }
                HarnessEventPayloadV1::Warning(warning) => {
                    assert_eq!(
                        warning.code.as_deref(),
                        Some("claude_pending_buffer_overflow")
                    );
                    seen.push("overflow");
                }
                _ => {}
            }
        }
    }
    assert_eq!(seen, ["overflow", "root declared", "root text"]);
    assert!(decoder.unresolved_diagnostics().is_empty());
}

#[test]
fn id_less_message_keeps_its_generated_identity_through_its_snapshot() {
    let drafts = decode_all(&[
        r#"{"type":"stream_event","event":{"type":"message_start","message":{}}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hel"}}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"lo"}}}"#,
        r#"{"type":"assistant","uuid":"record-1","message":{"content":[{"type":"text","text":"hello"}]}}"#,
        r#"{"type":"stream_event","event":{"type":"message_stop"}}"#,
        r#"{"type":"stream_event","event":{"type":"message_start","message":{}}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"next"}}}"#,
        r#"{"type":"assistant","uuid":"record-2","message":{"content":[{"type":"text","text":"next"}]}}"#,
        r#"{"type":"stream_event","event":{"type":"message_stop"}}"#,
    ]);
    let ids: Vec<_> = item_ids(&drafts).into_iter().map(|(_, id)| id).collect();
    assert_eq!(ids.len(), 5, "{ids:?}");
    assert!(ids[0].starts_with("claude-message:"), "{ids:?}");
    // Both deltas and the completed snapshot share one identity.
    assert_eq!(ids[0..3], [ids[0].clone(), ids[0].clone(), ids[0].clone()]);
    let messages: Vec<_> = drafts
        .iter()
        .filter(|draft| matches!(draft.payload, HarnessEventPayloadV1::Text(_)))
        .map(|draft| draft.correlation.message_id.clone())
        .collect();
    let message = ids[0].trim_end_matches(":block:0");
    assert_eq!(messages[2].as_ref().map(|id| id.as_str()), Some(message));
    // The next ID-less message gets its own identity.
    assert_eq!(ids[3], ids[4]);
    assert_ne!(ids[0], ids[3]);
}

#[test]
fn identical_text_blocks_with_separate_snapshots_keep_distinct_live_and_replay_ids() {
    let first_snapshot =
        r#"{"type":"assistant","message":{"id":"msg","content":[{"type":"text","text":"same"}]}}"#;
    let second_snapshot =
        r#"{"type":"assistant","message":{"id":"msg","content":[{"type":"text","text":"same"}]}}"#;
    let live = decode_all(&[
        r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg"}}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"same"}}}"#,
        first_snapshot,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"same"}}}"#,
        second_snapshot,
        r#"{"type":"stream_event","event":{"type":"message_stop"}}"#,
        r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg2"}}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"same"}}}"#,
        r#"{"type":"assistant","message":{"id":"msg2","content":[{"type":"text","text":"same"}]}}"#,
        r#"{"type":"stream_event","event":{"type":"message_stop"}}"#,
    ]);
    let live_ids: Vec<_> = item_ids(&live).into_iter().map(|(_, id)| id).collect();
    assert_eq!(
        live_ids,
        [
            "msg:block:0",
            "msg:block:0",
            "msg:block:1",
            "msg:block:1",
            "msg2:block:0",
            "msg2:block:0",
        ]
    );

    let live_completed_msg_ids: Vec<_> = live
        .iter()
        .filter(|draft| {
            draft.semantics == UpdateSemantics::Snapshot
                && matches!(&draft.payload, HarnessEventPayloadV1::Text(_))
                && draft
                    .correlation
                    .item_id
                    .as_ref()
                    .is_some_and(|id| id.as_str().starts_with("msg:"))
        })
        .map(|draft| draft.correlation.item_id.as_ref().unwrap().as_str())
        .collect();
    assert_eq!(live_completed_msg_ids, ["msg:block:0", "msg:block:1"]);

    let replay = decode_all(&[first_snapshot, second_snapshot]);
    let replay_ids: Vec<_> = item_ids(&replay).into_iter().map(|(_, id)| id).collect();
    assert_eq!(replay_ids, ["msg:block:0", "msg:block:1"]);
    assert_eq!(live_completed_msg_ids, replay_ids);
}

#[test]
fn identical_thinking_blocks_and_repeated_whole_message_snapshots_keep_stable_ids() {
    let first_thinking = r#"{"type":"assistant","message":{"id":"msg","content":[{"type":"thinking","thinking":"same"}]}}"#;
    let second_thinking = r#"{"type":"assistant","message":{"id":"msg","content":[{"type":"thinking","thinking":"same"}]}}"#;
    let live = decode_all(&[
        r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg"}}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"same"}}}"#,
        first_thinking,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"thinking_delta","thinking":"same"}}}"#,
        second_thinking,
        r#"{"type":"stream_event","event":{"type":"message_stop"}}"#,
        r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg2"}}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"same"}}}"#,
        r#"{"type":"assistant","message":{"id":"msg2","content":[{"type":"thinking","thinking":"same"}]}}"#,
        r#"{"type":"stream_event","event":{"type":"message_stop"}}"#,
    ]);
    let live_ids: Vec<_> = item_ids(&live).into_iter().map(|(_, id)| id).collect();
    assert_eq!(
        live_ids,
        [
            "msg:block:0",
            "msg:block:0",
            "msg:block:1",
            "msg:block:1",
            "msg2:block:0",
            "msg2:block:0",
        ]
    );
    let replay = decode_all(&[first_thinking, second_thinking]);
    let replay_ids: Vec<_> = item_ids(&replay).into_iter().map(|(_, id)| id).collect();
    assert_eq!(replay_ids, ["msg:block:0", "msg:block:1"]);

    // A repeated whole-message snapshot maps back to the original block IDs.
    let whole = r#"{"type":"assistant","message":{"id":"whole","content":[{"type":"text","text":"same"},{"type":"text","text":"same"}]}}"#;
    let repeated = decode_all(&[whole, whole]);
    let repeated_ids: Vec<_> = item_ids(&repeated).into_iter().map(|(_, id)| id).collect();
    assert_eq!(
        repeated_ids,
        [
            "whole:block:0",
            "whole:block:1",
            "whole:block:0",
            "whole:block:1",
        ]
    );
}

#[test]
fn interleaved_subagent_assistant_record_does_not_clobber_root_snapshot_state() {
    let drafts = decode_all(&[
        r#"{"type":"assistant","message":{"id":"spawn-msg","content":[{"type":"tool_use","id":"spawn-1","name":"Agent","input":{"prompt":"work"}}]}}"#,
        r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"root-msg"}}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"same"}}}"#,
        r#"{"type":"assistant","message":{"id":"root-msg","content":[{"type":"text","text":"same"}]}}"#,
        r#"{"type":"assistant","agent_id":"sub-1","parent_tool_use_id":"spawn-1","message":{"id":"sub-msg","content":[{"type":"text","text":"same"}]}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"same"}}}"#,
        r#"{"type":"assistant","message":{"id":"root-msg","content":[{"type":"text","text":"same"}]}}"#,
        r#"{"type":"stream_event","event":{"type":"message_stop"}}"#,
    ]);
    let ids: Vec<_> = item_ids(&drafts).into_iter().map(|(_, id)| id).collect();
    assert_eq!(
        ids,
        [
            "root-msg:block:0",
            "root-msg:block:0",
            "sub-msg:block:0",
            "root-msg:block:1",
            "root-msg:block:1",
        ]
    );
}

#[test]
fn result_clears_stream_state_across_turns_without_message_start_or_stop() {
    let drafts = decode_all(&[
        r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"Fixture "}}"#,
        r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"answer."}}"#,
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Fixture answer."}]}}"#,
        r#"{"type":"result","subtype":"success","is_error":false,"result":"done"}"#,
        r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"Fixture "}}"#,
        r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"answer."}}"#,
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Fixture answer."}]}}"#,
        r#"{"type":"result","subtype":"success","is_error":false,"result":"done"}"#,
    ]);
    let ids: Vec<_> = item_ids(&drafts).into_iter().map(|(_, id)| id).collect();
    assert_eq!(ids.len(), 6, "{ids:?}");
    // Turn 1 deltas and snapshot share one generated identity.
    assert_eq!(ids[0..3], [ids[0].clone(), ids[0].clone(), ids[0].clone()]);
    // Turn 2 gets a fresh identity shared by its deltas and snapshot.
    assert_eq!(ids[3..6], [ids[3].clone(), ids[3].clone(), ids[3].clone()]);
    assert_ne!(ids[0], ids[3]);
}
