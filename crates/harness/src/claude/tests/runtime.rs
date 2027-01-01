#![cfg(unix)]

use std::{
    fs,
    future::pending,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use crate::claude::{ClaudeProviderConfig, ClaudeRuntime};
use async_trait::async_trait;
use tempfile::TempDir;
use vertebrae_core::session::{
    CompactionState, CompletionStatus, ControlDecision, ControlRequest, ControlRequestEnvelope,
    ControlResolution, ControlSink, EventSink, GrantScope, HarnessError, HarnessEventPayloadV1,
    HarnessEventV1, HarnessProjection, HarnessRuntime, ProviderThreadRef, QuestionAnswer,
    RequestConfig, ResolutionSource, RunId, RunRequest, SendTurnRequest, SessionId, SessionMode,
    StartSessionRequest, StreamId, ThreadKind, ToolStatus, TurnId, TurnInputProvenance,
    UpdateSemantics,
};

use crate::lifecycle::{LifecycleProbeSink, assert_balanced_turn};
use crate::test_support::{Lifeline, WATCHDOG, settle};

#[derive(Default)]
struct CollectSink(Mutex<Vec<HarnessEventV1>>);

#[async_trait]
impl EventSink for CollectSink {
    async fn emit(&self, event: HarnessEventV1) -> Result<(), HarnessError> {
        self.0.lock().unwrap().push(event);
        Ok(())
    }
}

#[derive(Default)]
struct ResolvingControls(Mutex<Vec<ControlRequestEnvelope>>);

#[async_trait]
impl ControlSink for ResolvingControls {
    async fn request(
        &self,
        request: ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError> {
        self.0.lock().unwrap().push(request.clone());
        Ok(ControlResolution {
            request_id: request.request_id,
            source: ResolutionSource::Consumer,
            decision: Some(
                vertebrae_core::session::ControlDecision::PermissionsGranted {
                    permissions: vec!["fixture".into()],
                    scope: GrantScope::Turn,
                },
            ),
            message: None,
        })
    }
}

struct FailingControls;

#[async_trait]
impl ControlSink for FailingControls {
    async fn request(
        &self,
        _request: ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError> {
        Err(HarnessError::Control("fixture control failure".into()))
    }
}

struct FailingSink;

#[async_trait]
impl EventSink for FailingSink {
    async fn emit(&self, _event: HarnessEventV1) -> Result<(), HarnessError> {
        Err(HarnessError::EventSink("fixture sink failure".into()))
    }
}

#[derive(Default)]
struct FailTerminalSink {
    terminal_attempts: AtomicUsize,
}

#[async_trait]
impl EventSink for FailTerminalSink {
    async fn emit(&self, event: HarnessEventV1) -> Result<(), HarnessError> {
        if matches!(event.payload, HarnessEventPayloadV1::TurnFinished(_)) {
            self.terminal_attempts.fetch_add(1, Ordering::SeqCst);
            Err(HarnessError::EventSink("terminal sink failure".into()))
        } else {
            Ok(())
        }
    }
}

struct NeverControls;

#[async_trait]
impl ControlSink for NeverControls {
    async fn request(
        &self,
        _request: ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError> {
        pending().await
    }
}

struct AnsweringQuestions;

#[async_trait]
impl ControlSink for AnsweringQuestions {
    async fn request(
        &self,
        request: ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError> {
        let question_id = match &request.request {
            ControlRequest::UserQuestion { questions } => questions[0].id.clone(),
            other => panic!("expected user question, got {other:?}"),
        };
        Ok(ControlResolution {
            request_id: request.request_id,
            source: ResolutionSource::Consumer,
            decision: Some(ControlDecision::QuestionsAnswered(vec![QuestionAnswer {
                question_id,
                selected_option_ids: vec!["Production".into()],
                free_form: None,
            }])),
            message: None,
        })
    }
}

struct CancelThenResolve;

#[async_trait]
impl ControlSink for CancelThenResolve {
    async fn request(
        &self,
        request: ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError> {
        if request.request_id.as_str() == "cancelled-control" {
            return pending().await;
        }
        Ok(ControlResolution {
            request_id: request.request_id,
            source: ResolutionSource::Consumer,
            decision: Some(ControlDecision::AllowOnce),
            message: None,
        })
    }
}

struct FailWarningsSink;

#[async_trait]
impl EventSink for FailWarningsSink {
    async fn emit(&self, event: HarnessEventV1) -> Result<(), HarnessError> {
        if matches!(event.payload, HarnessEventPayloadV1::Warning(_)) {
            Err(HarnessError::EventSink("warning sink failure".into()))
        } else {
            Ok(())
        }
    }
}

fn assert_timeout_resolution(sink: &CollectSink, request_id: &str) {
    assert!(sink.0.lock().unwrap().iter().any(|event| matches!(
        &event.payload,
        HarnessEventPayloadV1::ControlResolved(resolution)
            if resolution.request_id.as_str() == request_id
                && resolution.source == ResolutionSource::Timeout
                && resolution.decision == Some(ControlDecision::Deny)
    )));
}

#[tokio::test]
async fn one_shot_emits_ordered_events_and_returns_structured_outcome() {
    let temp = TempDir::new().unwrap();
    let executable = script(
        &temp,
        "one-shot",
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"conversation-run","model":"sonnet","transcript_path":"opaque://run.jsonl"}'
printf '%s\n' 'provider warning' >&2
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"hel"}}}'
printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"hello"}]}}'
printf '%s\n' '{"type":"result","subtype":"success","result":"hello","structured_output":{"answer":42},"usage":{"input_tokens":7,"output_tokens":3}}'
"#,
    );
    let runtime = runtime(executable);
    let sink = Arc::new(CollectSink::default());
    let controls = Arc::new(ResolvingControls::default());
    let handle = runtime
        .run_once(
            RunRequest {
                run_id: RunId::from("run-1"),
                stream_id: StreamId::from("stream-1"),
                prompt: "exact human prompt\nsecond line".into(),
                config: RequestConfig::default(),
            },
            sink.clone(),
            controls,
        )
        .await
        .unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(3), handle.await_outcome())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(outcome.status, CompletionStatus::Completed);
    assert_eq!(outcome.result_text.as_deref(), Some("hello"));
    assert_eq!(outcome.structured_output.unwrap()["answer"], 42);

    let events = sink.0.lock().unwrap();
    assert!(!events.is_empty());
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event.stream_id.as_str(), "stream-1");
        assert_eq!(event.sequence, index as u64 + 1);
        assert_eq!(event.correlation.run_id.as_ref().unwrap().as_str(), "run-1");
    }
    let input = events
        .iter()
        .find_map(|event| match &event.payload {
            HarnessEventPayloadV1::TurnInput(input) => Some(input),
            _ => None,
        })
        .unwrap();
    assert_eq!(input.thread_id.as_str(), "conversation-run");
    assert_eq!(input.content, "exact human prompt\nsecond line");
    assert_eq!(input.provenance, TurnInputProvenance::Human);
    assert!(events.iter().any(|event| matches!(&event.payload, HarnessEventPayloadV1::Warning(warning) if warning.code.as_deref() == Some("claude_stderr"))));
}

#[tokio::test]
async fn one_shot_tool_progress_is_sequenced_projected_and_keeps_terminal_output() {
    let temp = TempDir::new().unwrap();
    let executable = script(
        &temp,
        "tool-progress",
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"progress-session","transcript_path":"opaque://progress.jsonl"}'
printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tool-1","name":"Bash","input":{"command":"sleep 2"}}]}}'
printf '%s\n' '{"type":"tool_progress","tool_use_id":"tool-1","tool_name":"Bash","elapsed_time_seconds":1.25,"task_id":"task-1"}'
printf '%s\n' '{"type":"tool_progress","tool_use_id":"tool-1","tool_name":"Bash","elapsed_time_seconds":2.5,"task_id":"task-1"}'
printf '%s\n' '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool-1","content":"done"}]}}'
printf '%s\n' '{"type":"result","subtype":"success","result":"finished"}'
"#,
    );
    let sink = Arc::new(CollectSink::default());
    let handle = runtime(executable)
        .run_once(
            RunRequest {
                run_id: RunId::from("progress-run"),
                stream_id: StreamId::from("progress-stream"),
                prompt: "run the tool".into(),
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    assert_eq!(
        handle.await_outcome().await.unwrap().status,
        CompletionStatus::Completed
    );

    let events = sink.0.lock().unwrap().clone();
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event.sequence, index as u64 + 1);
    }
    let progress = events
        .iter()
        .filter_map(|event| match &event.payload {
            HarnessEventPayloadV1::ToolOutput(output) if output.status == ToolStatus::Running => {
                Some((event, output))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(progress.len(), 2);
    assert!(progress[0].0.sequence < progress[1].0.sequence);
    assert_eq!(progress[0].1.output["elapsed_seconds"], 1.25);
    assert_eq!(progress[1].1.output["elapsed_seconds"], 2.5);
    assert!(events.iter().all(|event| {
        !matches!(
            &event.payload,
            HarnessEventPayloadV1::Warning(warning)
                if warning.code.as_deref() == Some("claude_unknown_record")
        )
    }));

    let terminal = events
        .iter()
        .find_map(|event| match &event.payload {
            HarnessEventPayloadV1::ToolOutput(output) if output.status == ToolStatus::Completed => {
                Some((event, output))
            }
            _ => None,
        })
        .unwrap();
    assert!(progress[1].0.sequence < terminal.0.sequence);
    assert_eq!(terminal.1.output, "done");
    assert_eq!(terminal.1.content_semantics, UpdateSemantics::Snapshot);

    let mut projection = HarnessProjection::new(32);
    for event in events.clone() {
        projection.ingest(event).unwrap();
    }
    let tool = &projection
        .stream(&StreamId::from("progress-stream"))
        .unwrap()
        .tools[&vertebrae_core::session::ToolCallId::from("tool-1")];
    assert_eq!(tool.output_deltas.len(), 2);
    assert_eq!(tool.output_deltas[0]["task_id"], "task-1");
    assert_eq!(tool.output_snapshot.as_ref().unwrap().output, "done");
    assert_eq!(
        tool.output_snapshot.as_ref().unwrap().status,
        ToolStatus::Completed
    );
}

#[tokio::test]
async fn one_shot_clean_exit_without_result_is_completed_without_output_or_metrics() {
    let temp = TempDir::new().unwrap();
    let executable = script(
        &temp,
        "clean-exit",
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"clean-exit-session"}'
printf '%s\n' 'informational diagnostic' >&2
"#,
    );
    let sink = Arc::new(CollectSink::default());
    let handle = runtime(executable)
        .run_once(
            RunRequest {
                run_id: RunId::from("clean-exit-run"),
                stream_id: StreamId::from("clean-exit-stream"),
                prompt: "finish quietly".into(),
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();

    let outcome = handle.await_outcome().await.unwrap();
    assert_eq!(outcome.status, CompletionStatus::Completed);
    assert_eq!(outcome.result_text, None);
    assert_eq!(outcome.structured_output, None);
    assert_eq!(outcome.usage, None);
    assert_eq!(outcome.metrics, Default::default());
    assert_eq!(outcome.error, None);
    assert!(sink.0.lock().unwrap().iter().any(|event| matches!(
        &event.payload,
        HarnessEventPayloadV1::Warning(warning)
            if warning.code.as_deref() == Some("claude_stderr")
                && warning.message == "informational diagnostic"
    )));
}

#[tokio::test]
async fn nested_agents_keep_independent_sequences_and_canonical_correlations() {
    let temp = TempDir::new().unwrap();
    let executable = script(
        &temp,
        "nested-agents",
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"nested-session","transcript_path":"opaque://root.jsonl"}'
printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"spawn-child","name":"Task","input":{"prompt":"exact child prompt","subagent_type":"researcher"}}]}}'
printf '%s\n' '{"type":"assistant","agent_id":"child-agent","parent_tool_use_id":"spawn-child","transcript_path":"subagents/agent-child.jsonl","message":{"content":[{"type":"text","text":"child answer"},{"type":"tool_use","id":"spawn-grandchild","name":"Task","input":{"prompt":"exact grandchild prompt","subagent_type":"reader"}}]}}'
printf '%s\n' '{"type":"assistant","agent_id":"grandchild-agent","parent_tool_use_id":"spawn-grandchild","transcript_path":"subagents/agent-grandchild.jsonl","message":{"content":[{"type":"text","text":"grandchild answer"}]}}'
printf '%s\n' '{"type":"result","subtype":"success","result":"done"}'
"#,
    );
    let sink = Arc::new(CollectSink::default());
    let handle = runtime(executable)
        .run_once(
            RunRequest {
                run_id: RunId::from("nested-run"),
                stream_id: StreamId::from("nested-stream"),
                prompt: "root prompt".into(),
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    assert_eq!(
        handle.await_outcome().await.unwrap().status,
        CompletionStatus::Completed
    );

    let events = sink.0.lock().unwrap();
    let streams = [
        ("nested-stream", "nested-session"),
        ("nested-stream/agent/child-agent", "child-agent"),
        ("nested-stream/agent/grandchild-agent", "grandchild-agent"),
    ];
    for (stream_id, thread_id) in streams {
        let stream_events = events
            .iter()
            .filter(|event| event.stream_id.as_str() == stream_id)
            .collect::<Vec<_>>();
        assert!(!stream_events.is_empty(), "missing stream {stream_id}");
        for (index, event) in stream_events.iter().enumerate() {
            assert_eq!(event.sequence, index as u64 + 1);
            assert_eq!(
                event.correlation.session_id.as_ref().unwrap().as_str(),
                "nested-session"
            );
            assert_eq!(
                event.correlation.thread_id.as_ref().unwrap().as_str(),
                thread_id
            );
            assert_eq!(
                event.correlation.run_id.as_ref().unwrap().as_str(),
                "nested-run"
            );
        }
    }

    let child = events
        .iter()
        .find_map(|event| match &event.payload {
            HarnessEventPayloadV1::ThreadDeclared(declaration)
                if declaration.thread_id.as_str() == "child-agent" =>
            {
                Some(declaration)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(child.kind, ThreadKind::Subagent);
    assert_eq!(
        child.parent_thread_id.as_ref().unwrap().as_str(),
        "nested-session"
    );
    assert_eq!(
        child.caused_by_tool_call_id.as_ref().unwrap().as_str(),
        "spawn-child"
    );
    assert_eq!(
        child.provider_thread_ref.as_ref().unwrap().as_str(),
        "subagents/agent-child.jsonl"
    );

    let grandchild = events
        .iter()
        .find_map(|event| match &event.payload {
            HarnessEventPayloadV1::ThreadDeclared(declaration)
                if declaration.thread_id.as_str() == "grandchild-agent" =>
            {
                Some(declaration)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(
        grandchild.parent_thread_id.as_ref().unwrap().as_str(),
        "child-agent"
    );
    assert_eq!(
        grandchild.caused_by_tool_call_id.as_ref().unwrap().as_str(),
        "spawn-grandchild"
    );
    assert!(events.iter().all(|event| {
        event.stream_id.as_str() != "nested-stream"
            || !matches!(&event.payload, HarnessEventPayloadV1::Text(text) if text.text == "child answer" || text.text == "grandchild answer")
    }));
}

#[tokio::test]
async fn persistent_session_initializes_on_first_turn_and_supports_multiple_turns() {
    let temp = TempDir::new().unwrap();
    let capture = temp.path().join("stdin.jsonl");
    let executable = script(
        &temp,
        "persistent",
        r#"#!/bin/sh
initialized=0
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$CAPTURE"
  if [ "$initialized" -eq 0 ]; then
    printf '%s\n' '{"type":"system","subtype":"init","session_id":"conversation-session","model":"sonnet","transcript_path":"opaque://session.jsonl"}'
    initialized=1
  fi
  printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"answer"}]}}'
  printf '%s\n' '{"type":"result","subtype":"success","result":"answer","usage":{"input_tokens":2,"output_tokens":1}}'
done
"#,
    );
    let mut provider = ClaudeProviderConfig {
        executable: Some(executable),
        ..ClaudeProviderConfig::default()
    };
    provider
        .environment
        .insert("CAPTURE".into(), capture.to_string_lossy().into_owned());
    let runtime = ClaudeRuntime::new(provider);
    let sink = Arc::new(CollectSink::default());
    let session = runtime
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("requested-session"),
                stream_id: StreamId::from("session-stream"),
                mode: SessionMode::New,
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    assert_eq!(session.session_id().as_str(), "requested-session");
    assert!(session.provider_resume_id().is_some());

    for (id, content) in [("turn-1", "first\nexact"), ("turn-2", "second exact")] {
        let turn = session
            .send(SendTurnRequest {
                turn_id: TurnId::from(id),
                content: content.into(),
                output_schema: None,
                settings: Default::default(),
            })
            .await
            .unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(3), turn.await_outcome())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(outcome.status, CompletionStatus::Completed);
        assert_balanced_turn(&sink.0.lock().unwrap(), id, &outcome);
    }
    let close = session.close().await.unwrap();
    assert_eq!(
        close.status,
        vertebrae_core::session::SessionCloseStatus::Closed
    );

    let lines = fs::read_to_string(capture).unwrap();
    let inputs = lines
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(inputs.len(), 2);
    assert!(inputs[0]["session_id"].is_null());
    assert_eq!(inputs[0]["message"]["content"], "first\nexact");
    assert_eq!(inputs[1]["message"]["content"], "second exact");

    let events = sink.0.lock().unwrap();
    let init = events
        .iter()
        .position(|event| matches!(&event.payload, HarnessEventPayloadV1::SessionStarted(_)))
        .unwrap();
    let turn_started = events
        .iter()
        .position(|event| matches!(&event.payload, HarnessEventPayloadV1::TurnStarted(_)))
        .unwrap();
    let turn_input = events
        .iter()
        .position(|event| matches!(&event.payload, HarnessEventPayloadV1::TurnInput(_)))
        .unwrap();
    assert!(init < turn_started && turn_started < turn_input);

    let turn_inputs = events
        .iter()
        .filter_map(|event| match &event.payload {
            HarnessEventPayloadV1::TurnInput(input) => Some((event, input)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(turn_inputs.len(), 2);
    assert!(turn_inputs.iter().all(|(event, input)| {
        event.correlation.session_id.as_ref().unwrap().as_str() == "conversation-session"
            && input.thread_id.as_str() == "conversation-session"
    }));
}

#[tokio::test]
async fn persistent_session_correlates_task_notification_continuations_before_next_turn() {
    let temp = TempDir::new().unwrap();
    let executable = script(
        &temp,
        "persistent-task-notification",
        r#"#!/bin/sh
initialized=0
turn=0
while IFS= read -r line; do
  if [ "$initialized" -eq 0 ]; then
    printf '%s\n' '{"type":"system","subtype":"init","session_id":"notification-session","transcript_path":"opaque://notification.jsonl"}'
    initialized=1
  fi
  if [ "$turn" -eq 0 ]; then
    printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"first answer"}]}}'
    printf '%s\n' '{"type":"result","subtype":"success","result":"first answer"}'
    printf '%s\n' '{"type":"system","subtype":"task_notification","task_id":"task-1","status":"completed"}'
    printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"background answer"}]}}'
    printf '%s\n' '{"type":"result","subtype":"success","result":"background answer"}'
    turn=1
  else
    printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"follow-up answer"}]}}'
    printf '%s\n' '{"type":"result","subtype":"success","result":"follow-up answer"}'
  fi
done
"#,
    );
    let sink = Arc::new(CollectSink::default());
    let session = runtime(executable)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("requested-notification-session"),
                stream_id: StreamId::from("notification-stream"),
                mode: SessionMode::New,
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();

    for (turn_id, content) in [("turn-1", "first"), ("turn-2", "follow-up")] {
        let turn = session
            .send(SendTurnRequest {
                turn_id: TurnId::from(turn_id),
                content: content.into(),
                output_schema: None,
                settings: Default::default(),
            })
            .await
            .unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(3), turn.await_outcome())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(outcome.status, CompletionStatus::Completed);
        assert_balanced_turn(&sink.0.lock().unwrap(), turn_id, &outcome);
        if turn_id == "turn-1" {
            // The continuation follows turn-1's result on stdout; the next
            // turn may only start once the decoder has closed it.
            tokio::time::timeout(Duration::from_secs(3), async {
                while !sink.0.lock().unwrap().iter().any(|event| {
                    event.correlation.turn_id.as_ref().map(TurnId::as_str)
                        == Some("claude-task-notification-4")
                        && matches!(event.payload, HarnessEventPayloadV1::TurnFinished(_))
                }) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("background continuation finishes before the next turn");
        }
    }

    assert_eq!(
        session.close().await.unwrap().status,
        vertebrae_core::session::SessionCloseStatus::Closed
    );

    let events = sink.0.lock().unwrap();
    let background = events
        .iter()
        .filter(|event| {
            event.correlation.turn_id.as_ref().map(TurnId::as_str)
                == Some("claude-task-notification-4")
        })
        .collect::<Vec<_>>();
    assert!(
        background
            .iter()
            .any(|event| matches!(event.payload, HarnessEventPayloadV1::TurnStarted(_)))
    );
    assert!(
        background
            .iter()
            .any(|event| matches!(event.payload, HarnessEventPayloadV1::TurnFinished(_)))
    );
    assert!(background.iter().any(|event| {
        matches!(&event.payload, HarnessEventPayloadV1::Text(text) if text.text == "background answer")
    }));
}

#[tokio::test]
async fn persistent_session_survives_compact_skill_records() {
    let temp = TempDir::new().unwrap();
    let executable = script(
        &temp,
        "persistent-compact",
        r#"#!/bin/sh
initialized=0
compacted=0
while IFS= read -r line; do
  if [ "$initialized" -eq 0 ]; then
    printf '%s\n' '{"type":"system","subtype":"init","session_id":"compact-session"}'
    initialized=1
  fi
  case "$line" in
    *compact*)
      if [ "$compacted" -eq 0 ]; then
        printf '%s\n' '{"type":"system","subtype":"status","status":"compacting"}'
        printf '%s\n' '{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"manual","pre_tokens":2048},"content":"Conversation compacted"}'
        compacted=1
      fi
      printf '%s\n' '{"type":"user","isCompactSummary":true,"message":{"role":"user","content":"This session is being continued from a previous conversation that ran out of context."}}'
      printf '%s\n' '{"type":"user","message":{"role":"user","content":"<local-command-stdout>Compacted </local-command-stdout>"}}'
      ;;
    *clear*)
      printf '%s\n' '{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>\n<command-message>clear</command-message>\n<command-args></command-args>"}}'
      printf '%s\n' '{"type":"user","message":{"role":"user","content":"<local-command-stdout>Cleared </local-command-stdout>"}}'
      ;;
  esac
  printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"skill handled"}]}}'
  printf '%s\n' '{"type":"result","subtype":"success","result":"skill handled"}'
done
"#,
    );
    let sink = Arc::new(CollectSink::default());
    let session = runtime(executable)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("requested-compact-session"),
                stream_id: StreamId::from("compact-stream"),
                mode: SessionMode::New,
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();

    for (turn_id, content) in [
        ("compact-turn", "/compact"),
        ("clear-turn", "/clear"),
        ("follow-up", "run skill"),
    ] {
        let turn = session
            .send(SendTurnRequest {
                turn_id: TurnId::from(turn_id),
                content: content.into(),
                output_schema: None,
                settings: Default::default(),
            })
            .await
            .unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(3), turn.await_outcome())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(outcome.status, CompletionStatus::Completed);
        assert_eq!(outcome.result_text.as_deref(), Some("skill handled"));
    }
    assert_eq!(
        session.close().await.unwrap().status,
        vertebrae_core::session::SessionCloseStatus::Closed
    );
    let events = sink.0.lock().unwrap();
    let compactions = events
        .iter()
        .filter_map(|event| match &event.payload {
            HarnessEventPayloadV1::Compaction(value) => Some((event, value)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(compactions.len(), 2);
    assert_eq!(compactions[0].1.state, CompactionState::Active);
    assert_eq!(compactions[1].1.state, CompactionState::Completed);
    assert_eq!(compactions[1].1.trigger.as_deref(), Some("manual"));
    assert_eq!(compactions[1].1.pre_tokens, Some(2048));
    assert!(compactions[0].0.provider_sequence < compactions[1].0.provider_sequence);
}

#[tokio::test]
async fn cancellation_and_nonzero_exit_settle_once() {
    let temp = TempDir::new().unwrap();
    let slow = script(
        &temp,
        "slow",
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"slow-session"}'
sleep 30
"#,
    );
    let sink = Arc::new(CollectSink::default());
    let handle = runtime(slow)
        .run_once(
            RunRequest {
                run_id: RunId::from("cancel-run"),
                stream_id: StreamId::from("cancel-stream"),
                prompt: "wait".into(),
                config: RequestConfig::default(),
            },
            sink,
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    handle.cancel().await.unwrap();
    let first = tokio::time::timeout(Duration::from_secs(3), handle.await_outcome())
        .await
        .unwrap()
        .unwrap();
    let second = handle.await_outcome().await.unwrap();
    assert_eq!(first.status, CompletionStatus::Cancelled);
    assert_eq!(second.status, CompletionStatus::Cancelled);

    let failing = script(
        &temp,
        "failing",
        "#!/bin/sh\nprintf '%s\\n' 'fatal' >&2\nexit 17\n",
    );
    let handle = runtime(failing)
        .run_once(
            RunRequest {
                run_id: RunId::from("fail-run"),
                stream_id: StreamId::from("fail-stream"),
                prompt: "fail".into(),
                config: RequestConfig::default(),
            },
            Arc::new(CollectSink::default()),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    let outcome = handle.await_outcome().await.unwrap();
    assert_eq!(outcome.status, CompletionStatus::Failed);
    assert!(outcome.error.unwrap().contains("status"));
}

#[tokio::test]
async fn controls_resolve_as_events_and_delivery_failures_settle_the_run() {
    let temp = TempDir::new().unwrap();
    let response_capture = temp.path().join("control-response.jsonl");
    let body = format!(
        r#"#!/bin/sh
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"control-session"}}'
printf '%s\n' '{{"type":"control_request","request_id":"control-1","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"pwd"}},"tool_use_id":"tool-1"}}}}'
IFS= read -r response
printf '%s\n' "$response" > '{}'
printf '%s\n' '{{"type":"result","subtype":"success","result":"done"}}'
"#,
        response_capture.display()
    );
    let controls = Arc::new(ResolvingControls::default());
    let sink = Arc::new(CollectSink::default());
    let handle = runtime(script(&temp, "controls", &body))
        .run_once(
            RunRequest {
                run_id: RunId::from("control-run"),
                stream_id: StreamId::from("control-stream"),
                prompt: "ask".into(),
                config: RequestConfig::default(),
            },
            sink.clone(),
            controls.clone(),
        )
        .await
        .unwrap();
    assert_eq!(
        handle.await_outcome().await.unwrap().status,
        CompletionStatus::Completed
    );
    assert_eq!(controls.0.lock().unwrap().len(), 1);
    let response: serde_json::Value =
        serde_json::from_str(fs::read_to_string(&response_capture).unwrap().trim()).unwrap();
    assert_eq!(response["type"], "control_response");
    assert_eq!(response["response"]["request_id"], "control-1");
    assert_eq!(response["response"]["response"]["behavior"], "allow");
    {
        let events = sink.0.lock().unwrap();
        assert!(
            events
                .iter()
                .any(|event| matches!(event.payload, HarnessEventPayloadV1::ControlRequested(_)))
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event.payload, HarnessEventPayloadV1::ControlResolved(_)))
        );
    }

    let failed = runtime(script(&temp, "control-failure", &body))
        .run_once(
            RunRequest {
                run_id: RunId::from("control-fail"),
                stream_id: StreamId::from("control-fail-stream"),
                prompt: "ask".into(),
                config: RequestConfig::default(),
            },
            Arc::new(CollectSink::default()),
            Arc::new(FailingControls),
        )
        .await
        .unwrap();
    let outcome = failed.await_outcome().await.unwrap();
    assert_eq!(outcome.status, CompletionStatus::Failed);
    assert!(outcome.error.unwrap().contains("control request failed"));

    let failed = runtime(script(&temp, "sink-failure", &body))
        .run_once(
            RunRequest {
                run_id: RunId::from("sink-fail"),
                stream_id: StreamId::from("sink-fail-stream"),
                prompt: "ask".into(),
                config: RequestConfig::default(),
            },
            Arc::new(FailingSink),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    assert!(
        failed
            .await_outcome()
            .await
            .unwrap_err()
            .to_string()
            .contains("event sink")
    );
}

#[tokio::test]
async fn control_request_timeouts_deny_and_reply_for_one_shot_and_persistent_runs() {
    let temp = TempDir::new().unwrap();
    let one_shot_response = temp.path().join("one-shot-timeout-response.jsonl");
    let one_shot = script(
        &temp,
        "one-shot-control-timeout",
        &format!(
            r#"#!/bin/sh
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"timeout-run"}}'
printf '%s\n' '{{"type":"control_request","request_id":"timeout-one-shot","timeout_ms":10,"request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"pwd"}}}}}}'
IFS= read -r response
printf '%s\n' "$response" > '{}'
printf '%s\n' '{{"type":"result","subtype":"success","result":"done"}}'
"#,
            one_shot_response.display()
        ),
    );
    let one_shot_sink = Arc::new(CollectSink::default());
    let run = runtime(one_shot)
        .run_once(
            RunRequest {
                run_id: RunId::from("timeout-one-shot-run"),
                stream_id: StreamId::from("timeout-one-shot-stream"),
                prompt: "go".into(),
                config: RequestConfig::default(),
            },
            one_shot_sink.clone(),
            Arc::new(NeverControls),
        )
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), run.await_outcome())
            .await
            .unwrap()
            .unwrap()
            .status,
        CompletionStatus::Completed
    );
    assert_timeout_resolution(&one_shot_sink, "timeout-one-shot");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(
            fs::read_to_string(one_shot_response).unwrap().trim()
        )
        .unwrap()["response"]["response"]["behavior"],
        "deny"
    );

    let persistent_response = temp.path().join("persistent-timeout-response.jsonl");
    let persistent = script(
        &temp,
        "persistent-control-timeout",
        &format!(
            r#"#!/bin/sh
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"timeout-session"}}'
IFS= read -r _
printf '%s\n' '{{"type":"control_request","request_id":"timeout-persistent","timeout_ms":10,"request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"pwd"}}}}}}'
IFS= read -r response
printf '%s\n' "$response" > '{}'
printf '%s\n' '{{"type":"result","subtype":"success","result":"done"}}'
"#,
            persistent_response.display()
        ),
    );
    let persistent_sink = Arc::new(CollectSink::default());
    let session = runtime(persistent)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("timeout-session-request"),
                stream_id: StreamId::from("timeout-session-stream"),
                mode: SessionMode::New,
                config: RequestConfig::default(),
            },
            persistent_sink.clone(),
            Arc::new(NeverControls),
        )
        .await
        .unwrap();
    let turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::from("timeout-session-turn"),
            content: "go".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), turn.await_outcome())
            .await
            .unwrap()
            .unwrap()
            .status,
        CompletionStatus::Completed
    );
    assert_timeout_resolution(&persistent_sink, "timeout-persistent");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(
            fs::read_to_string(persistent_response).unwrap().trim()
        )
        .unwrap()["response"]["response"]["behavior"],
        "deny"
    );
}

#[tokio::test]
async fn ask_user_question_preserves_questions_and_writes_exact_answer_shape() {
    let temp = TempDir::new().unwrap();
    let response_capture = temp.path().join("question-response.jsonl");
    let executable = script(
        &temp,
        "questions",
        &format!(
            r#"#!/bin/sh
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"question-session"}}'
printf '%s\n' '{{"type":"control_request","request_id":"question-control","request":{{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{{"questions":[{{"question":"Which environment?","header":"Environment","options":[{{"label":"Staging","description":"Use staging"}},{{"label":"Production","description":"Use production"}}],"multiSelect":false}}]}}}}}}'
IFS= read -r response
printf '%s\n' "$response" > '{}'
printf '%s\n' '{{"type":"result","subtype":"success","result":"answered"}}'
"#,
            response_capture.display()
        ),
    );
    let handle = runtime(executable)
        .run_once(
            RunRequest {
                run_id: RunId::from("question-run"),
                stream_id: StreamId::from("question-stream"),
                prompt: "ask".into(),
                config: RequestConfig::default(),
            },
            Arc::new(CollectSink::default()),
            Arc::new(AnsweringQuestions),
        )
        .await
        .unwrap();
    assert_eq!(
        handle.await_outcome().await.unwrap().status,
        CompletionStatus::Completed
    );
    let response: serde_json::Value =
        serde_json::from_str(fs::read_to_string(response_capture).unwrap().trim()).unwrap();
    let updated_input = &response["response"]["response"]["updatedInput"];
    assert_eq!(response["response"]["request_id"], "question-control");
    assert_eq!(
        updated_input["questions"][0]["header"],
        serde_json::json!("Environment")
    );
    assert_eq!(
        updated_input["questions"][0]["options"][1]["description"],
        serde_json::json!("Use production")
    );
    assert_eq!(
        updated_input["answers"]["Which environment?"],
        serde_json::json!("Production")
    );
}

#[tokio::test]
async fn provider_control_cancel_aborts_pending_request_and_allows_future_controls() {
    let temp = TempDir::new().unwrap();
    let response_capture = temp.path().join("post-cancel-response.jsonl");
    let executable = script(
        &temp,
        "provider-cancel",
        &format!(
            r#"#!/bin/sh
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"cancel-session"}}'
printf '%s\n' '{{"type":"control_request","request_id":"cancelled-control","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"sleep 10"}}}}}}'
printf '%s\n' '{{"type":"control_cancel_request","request_id":"cancelled-control"}}'
printf '%s\n' '{{"type":"control_request","request_id":"future-control","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"pwd"}}}}}}'
IFS= read -r response
printf '%s\n' "$response" > '{}'
printf '%s\n' '{{"type":"result","subtype":"success","result":"done"}}'
"#,
            response_capture.display()
        ),
    );
    let sink = Arc::new(CollectSink::default());
    let handle = runtime(executable)
        .run_once(
            RunRequest {
                run_id: RunId::from("provider-cancel-run"),
                stream_id: StreamId::from("provider-cancel-stream"),
                prompt: "go".into(),
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(CancelThenResolve),
        )
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), handle.await_outcome())
            .await
            .unwrap()
            .unwrap()
            .status,
        CompletionStatus::Completed
    );
    let response: serde_json::Value =
        serde_json::from_str(fs::read_to_string(response_capture).unwrap().trim()).unwrap();
    assert_eq!(response["response"]["request_id"], "future-control");
    let events = sink.0.lock().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                &event.payload,
                HarnessEventPayloadV1::ControlResolved(resolution)
                    if resolution.request_id.as_str() == "cancelled-control"
                        && resolution.source == ResolutionSource::Provider
                        && resolution.decision == Some(ControlDecision::Cancel)
            ))
            .count(),
        1
    );
    assert!(events.iter().any(|event| matches!(
        &event.payload,
        HarnessEventPayloadV1::ControlResolved(resolution)
            if resolution.request_id.as_str() == "future-control"
                && resolution.source == ResolutionSource::Consumer
    )));
}

#[tokio::test]
async fn lost_persistent_process_settles_a_queued_or_active_turn() {
    let temp = TempDir::new().unwrap();
    let executable = script(
        &temp,
        "lost",
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"lost-session"}'
IFS= read -r _
exit 9
"#,
    );
    let runtime = runtime(executable);
    let sink = Arc::new(LifecycleProbeSink::default());
    let session = runtime
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("requested"),
                stream_id: StreamId::from("lost-stream"),
                mode: SessionMode::New,
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    let turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::from("lost-turn"),
            content: "hello".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();
    let outcome = sink
        .await_ordered_outcome(&turn, CompletionStatus::Failed)
        .await;
    assert!(outcome.error.as_deref().unwrap().contains("stdout"));
    let close = session.close().await.unwrap();
    assert_eq!(
        close.status,
        vertebrae_core::session::SessionCloseStatus::Failed
    );
}

#[tokio::test]
async fn explicit_close_dispatches_terminal_before_cancelling_outcome() {
    let temp = TempDir::new().unwrap();
    let executable = script(
        &temp,
        "ordered-close",
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"close-session"}'
IFS= read -r _
sleep 30
"#,
    );
    let sink = Arc::new(LifecycleProbeSink::default());
    let session = runtime(executable)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("close-requested"),
                stream_id: StreamId::from("close-stream"),
                mode: SessionMode::New,
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    let turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::from("close-turn"),
            content: "wait".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();
    let session_to_close = session.clone();
    let close = tokio::spawn(async move { session_to_close.close().await });

    let outcome = sink
        .await_ordered_outcome(&turn, CompletionStatus::Cancelled)
        .await;
    assert!(outcome.error.is_none());
    assert_eq!(
        close.await.unwrap().unwrap().status,
        vertebrae_core::session::SessionCloseStatus::Closed
    );
}

// The provider fixture keeps its first prompt in process memory, echoes the
// interrupt request ID, and accepts exactly one user frame for the next turn.
const INTERRUPT_PROVIDER: &str = r#"#!/usr/bin/env python3
import json
import sys
import time
from pathlib import Path

def send(**record):
    print(json.dumps(record), flush=True)

def read():
    return json.loads(sys.stdin.readline())

prompt = read()["message"]["content"]
order, result_kind, control = prompt.split()
send(type="system", subtype="init", session_id="interrupt-session")
if control == "permission":
    send(type="control_request", request_id="permission",
         request=dict(subtype="can_use_tool", tool_name="Bash", input=dict(command="pwd")))
elif control == "question":
    send(type="control_request", request_id="question",
         request=dict(subtype="can_use_tool", tool_name="AskUserQuestion", input=dict(questions=[
             dict(question="Which environment?", header="Environment", multiSelect=False, options=[
                 dict(label="Staging", description="Use staging"),
                 dict(label="Production", description="Use production")
             ])
         ])))
request = read()
assert request["type"] == "control_request" and request["request"]["subtype"] == "interrupt"

def reply():
    rejection = dict(error="fixture rejected Stop") if result_kind == "rejected" else {}
    send(type="control_response", response=dict(
        subtype="error" if rejection else "success", request_id=request["request_id"], **rejection
    ))

def result():
    if result_kind == "interrupted":
        send(type="result", subtype="error_during_execution", is_error=True)
    else:
        send(type="result", subtype="success", result="completed before Stop")

first, second = (reply, result) if order == "ack-first" else (result, reply)
first()
if control != "ungated":
    send(type="assistant", message=dict(content=[dict(type="text", text="interrupt barrier")]))
    while not Path(__file__).with_name("release-interrupt").exists():
        time.sleep(0.005)
second()

assert read()["type"] == "user"
send(type="result", subtype="success", result=prompt)
# A stale interrupt must not reach the provider, even when another turn owns it.
assert read()["type"] == "user"
send(type="result", subtype="success", result="third turn")
sys.stdin.read()
"#;

#[tokio::test]
async fn interrupt_protocol_matches_the_turn_lifecycle_model() {
    for order in ["ack-first", "result-first"] {
        for kind in ["interrupted", "completed", "rejected"] {
            for control in ["none", "permission", "question"] {
                tokio::time::timeout(Duration::from_secs(5), async {
                    let temp = TempDir::new().unwrap();
                    let executable = script(&temp, "interrupt", INTERRUPT_PROVIDER);
                    let sink = Arc::new(CollectSink::default());
                    let session = runtime(executable)
                        .start_session(
                            StartSessionRequest {
                                session_id: SessionId::from("requested"),
                                stream_id: StreamId::from("interrupt-stream"),
                                mode: SessionMode::New,
                                config: RequestConfig::default(),
                            },
                            sink.clone(),
                            Arc::new(NeverControls),
                        )
                        .await
                        .unwrap();
                    let prompt = format!("{order} {kind} {control}");
                    let send = |id, content: String| {
                        session.send(SendTurnRequest {
                            turn_id: TurnId::from(id),
                            content,
                            output_schema: None,
                            settings: Default::default(),
                        })
                    };
                    let first = send("first", prompt.clone()).await.unwrap();
                    if control != "none" {
                        wait_for_payload(&sink, |payload| {
                            matches!(payload, HarnessEventPayloadV1::ControlRequested(_))
                        })
                        .await;
                    }

                    let stop = {
                        let first = first.clone();
                        tokio::spawn(async move { first.interrupt().await })
                    };
                    wait_for_payload(&sink, |payload| matches!(
                        payload, HarnessEventPayloadV1::Text(text) if text.text == "interrupt barrier"
                    )).await;
                    if order == "result-first" || kind != "rejected" {
                        first.interrupt().await.unwrap();
                    }
                    assert!(send("too-early", "Must stay local".into()).await.is_err());
                    assert!(sink.0.lock().unwrap().iter().all(|event|
                        !matches!(event.payload, HarnessEventPayloadV1::TurnFinished(_))
                    ));
                    fs::write(temp.path().join("release-interrupt"), []).unwrap();
                    assert_eq!(stop.await.unwrap().is_err(), kind == "rejected");
                    let outcome = first.await_outcome().await.unwrap();
                    let expected = if kind == "interrupted" {
                        CompletionStatus::Interrupted
                    } else {
                        CompletionStatus::Completed
                    };
                    assert_eq!(outcome.status, expected);
                    assert_eq!(first.await_outcome().await.unwrap(), outcome);

                    let next = send("next", "What did I say?".into()).await.unwrap();
                    first.interrupt().await.unwrap();
                    let follow_up = next.await_outcome().await.unwrap();
                    assert_eq!(follow_up.result_text.as_deref(), Some(prompt.as_str()));
                    let third = send("third", "Continue".into()).await.unwrap();
                    assert_eq!(
                        third.await_outcome().await.unwrap().status,
                        CompletionStatus::Completed
                    );

                    assert_eq!(
                        session.close().await.unwrap().status,
                        vertebrae_core::session::SessionCloseStatus::Closed
                    );
                    let events = sink.0.lock().unwrap();
                    assert_balanced_turn(&events, first.turn_id().as_str(), &outcome);
                    assert_balanced_turn(&events, next.turn_id().as_str(), &follow_up);
                    assert_eq!(
                        events
                            .iter()
                            .filter(|event| matches!(
                                event.payload,
                                HarnessEventPayloadV1::SessionClosed(_)
                            ))
                            .count(),
                        1
                    );
                    assert!(matches!(
                        events.last().unwrap().payload,
                        HarnessEventPayloadV1::SessionClosed(_)
                    ));
                    for event in events.iter().filter(|event| {
                        matches!(
                            event.payload,
                            HarnessEventPayloadV1::TurnStarted(_)
                                | HarnessEventPayloadV1::TurnFinished(_)
                        )
                    }) {
                        assert_eq!(
                            event.correlation.session_id.as_ref().map(SessionId::as_str),
                            Some("interrupt-session")
                        );
                    }
                    if control != "none" {
                        let resolutions = events
                            .iter()
                            .filter_map(|event| match &event.payload {
                                HarnessEventPayloadV1::ControlResolved(resolution) => {
                                    Some(resolution)
                                }
                                _ => None,
                            })
                            .collect::<Vec<_>>();
                        assert_eq!(resolutions.len(), 1);
                        let expected = if kind == "interrupted" {
                            ResolutionSource::Interrupted
                        } else {
                            ResolutionSource::Cancelled
                        };
                        assert_eq!(resolutions[0].source, expected);
                    }
                })
                .await
                .unwrap_or_else(|_| panic!("timed out for {order} {kind} {control}"));
            }
        }
    }
}

#[tokio::test]
async fn provider_result_is_dispatched_before_outcome_and_settles_once_during_close() {
    let temp = TempDir::new().unwrap();
    let executable = script(
        &temp,
        "ordered-result",
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"ordered-session"}'
IFS= read -r _
printf '%s\n' '{"type":"result","subtype":"success","result":"done"}'
sleep 30
"#,
    );
    let sink = Arc::new(LifecycleProbeSink::default());
    let session = runtime(executable)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("ordered-requested"),
                stream_id: StreamId::from("ordered-stream"),
                mode: SessionMode::New,
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    let turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::from("ordered-turn"),
            content: "finish".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();

    sink.wait_until_terminal_dispatch().await;
    sink.assert_outcome_pending(&turn).await;
    let session_to_close = session.clone();
    let close = tokio::spawn(async move { session_to_close.close().await });
    sink.release_terminal();

    let outcome = turn.await_outcome().await.unwrap();
    assert_eq!(outcome.status, CompletionStatus::Completed);
    assert_eq!(outcome.result_text.as_deref(), Some("done"));
    assert_eq!(
        close.await.unwrap().unwrap().status,
        vertebrae_core::session::SessionCloseStatus::Closed
    );
    let events = sink.events();
    let finishes = events
        .iter()
        .filter(|event| {
            event.correlation.turn_id.as_ref() == Some(turn.turn_id())
                && matches!(event.payload, HarnessEventPayloadV1::TurnFinished(_))
        })
        .collect::<Vec<_>>();
    assert_eq!(finishes.len(), 1);
    assert!(matches!(
        &finishes[0].payload,
        HarnessEventPayloadV1::TurnFinished(event_outcome) if event_outcome == &outcome
    ));
    assert_balanced_turn(&events, turn.turn_id().as_str(), &outcome);
}

#[tokio::test]
async fn interrupt_dispatches_terminal_event_before_outcome() {
    let temp = TempDir::new().unwrap();
    let executable = script(&temp, "ordered-interrupt", INTERRUPT_PROVIDER);
    let sink = Arc::new(LifecycleProbeSink::default());
    let session = runtime(executable)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("interrupt-ordered-requested"),
                stream_id: StreamId::from("interrupt-ordered-stream"),
                mode: SessionMode::New,
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    let turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::from("interrupt-ordered-turn"),
            content: "ack-first interrupted ungated".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();
    let turn_to_interrupt = turn.clone();
    let interrupt = tokio::spawn(async move { turn_to_interrupt.interrupt().await });

    sink.wait_until_terminal_dispatch().await;
    sink.assert_outcome_pending(&turn).await;
    sink.release_terminal();

    interrupt.await.unwrap().unwrap();
    let outcome = turn.await_outcome().await.unwrap();
    assert_eq!(outcome.status, CompletionStatus::Interrupted);
    assert_balanced_turn(&sink.events(), turn.turn_id().as_str(), &outcome);
    assert_eq!(
        sink.events()
            .iter()
            .filter(|event| {
                event.correlation.turn_id.as_ref() == Some(turn.turn_id())
                    && matches!(event.payload, HarnessEventPayloadV1::TurnFinished(_))
            })
            .count(),
        1
    );
}

#[tokio::test]
async fn terminal_sink_failure_is_typed_and_not_retried() {
    let temp = TempDir::new().unwrap();
    let executable = script(
        &temp,
        "terminal-sink-failure",
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"sink-failure-session"}'
IFS= read -r _
printf '%s\n' '{"type":"result","subtype":"success","result":"unobservable"}'
sleep 30
"#,
    );
    let sink = Arc::new(FailTerminalSink::default());
    let session = runtime(executable)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("sink-failure-requested"),
                stream_id: StreamId::from("sink-failure-stream"),
                mode: SessionMode::New,
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    let turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::from("sink-failure-turn"),
            content: "finish".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();

    let error = turn.await_outcome().await.unwrap_err();
    assert!(matches!(
        error,
        HarnessError::EventSink(message) if message == "terminal sink failure"
    ));
    assert_eq!(sink.terminal_attempts.load(Ordering::SeqCst), 1);
    assert_eq!(
        session.close().await.unwrap().status,
        vertebrae_core::session::SessionCloseStatus::Failed
    );
    assert_eq!(sink.terminal_attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn resumed_session_handle_and_captured_launch_use_canonical_identity_and_exact_process_state()
{
    let temp = TempDir::new().unwrap();
    let cwd = temp.path().join("project");
    fs::create_dir(&cwd).unwrap();
    let capture = temp.path().join("launch.txt");
    let executable = script(
        &temp,
        "resume",
        &format!(
            r#"#!/bin/sh
{{ printf 'cwd=%s\n' "$PWD"; printf 'compat=%s\n' "$COMPAT"; printf 'arg=%s\n' "$@"; }} > '{}.tmp'
mv '{}.tmp' '{}'
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"resume-canonical","model":"sonnet"}}'
while IFS= read -r _; do :; done
"#,
            capture.display(),
            capture.display(),
            capture.display()
        ),
    );
    let runtime = runtime(executable);
    let session = runtime
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("placeholder"),
                stream_id: StreamId::from("resume-stream"),
                mode: SessionMode::Resume(vertebrae_core::session::ProviderResumeId::from(
                    "resume-canonical",
                )),
                config: RequestConfig {
                    verbosity: None,
                    working_directory: Some(cwd.clone()),
                    environment: std::collections::BTreeMap::from([(
                        "COMPAT".into(),
                        "yes".into(),
                    )]),
                    ..RequestConfig::default()
                },
            },
            Arc::new(CollectSink::default()),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    assert_eq!(session.session_id().as_str(), "placeholder");
    assert_eq!(
        session.provider_resume_id().unwrap().as_str(),
        "resume-canonical"
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        while !capture.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let launch = fs::read_to_string(capture).unwrap();
    let canonical_cwd = fs::canonicalize(&cwd).unwrap();
    assert!(
        launch.contains(&format!("cwd={}\n", canonical_cwd.display())),
        "captured launch:\n{launch}"
    );
    assert!(launch.contains("compat=yes\n"));
    assert!(launch.contains("arg=--print\n"));
    assert!(launch.contains("arg=--input-format\narg=stream-json\n"));
    assert!(launch.contains("arg=--resume=resume-canonical\n"));
    session.close().await.unwrap();
}

#[tokio::test]
async fn new_session_launches_with_its_engine_chosen_provider_id() {
    let temp = TempDir::new().unwrap();
    let capture = temp.path().join("launch.txt");
    let executable = script(
        &temp,
        "new-session",
        &format!(
            r#"#!/bin/sh
printf 'arg=%s\n' "$@" > '{}.tmp'
mv '{}.tmp' '{}'
while IFS= read -r _; do :; done
"#,
            capture.display(),
            capture.display(),
            capture.display()
        ),
    );
    let session = runtime(executable)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("execution-1"),
                stream_id: StreamId::from("new-stream"),
                mode: SessionMode::New,
                config: RequestConfig {
                    developer_instructions: Some("standing rules".into()),
                    model: Some("claude-fable-5-2".into()),
                    ..RequestConfig::default()
                },
            },
            Arc::new(CollectSink::default()),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    let provider_id = session.provider_resume_id().unwrap().as_str().to_owned();
    assert_ne!(provider_id, "execution-1");
    tokio::time::timeout(Duration::from_secs(2), async {
        while !capture.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let launch = fs::read_to_string(capture).unwrap();
    assert!(
        launch.contains(&format!("arg=--session-id\narg={provider_id}\n")),
        "captured launch:\n{launch}"
    );
    assert!(launch.contains("arg=--append-system-prompt\narg=standing rules\n"));
    assert!(!launch.contains("arg=--resume="));
    assert!(launch.contains("arg=--model\narg=claude-fable-5-2\n"));
    session.close().await.unwrap();
}

#[tokio::test]
async fn resumed_session_omits_creation_only_system_prompt() {
    let temp = TempDir::new().unwrap();
    let capture = temp.path().join("launch.txt");
    let executable = script(
        &temp,
        "resume-instructions",
        &format!(
            r#"#!/bin/sh
printf 'arg=%s\n' "$@" > '{}.tmp'
mv '{}.tmp' '{}'
while IFS= read -r _; do :; done
"#,
            capture.display(),
            capture.display(),
            capture.display()
        ),
    );
    let session = runtime(executable)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("execution-2"),
                stream_id: StreamId::from("resume-stream"),
                mode: SessionMode::Resume(vertebrae_core::session::ProviderResumeId::from("bound")),
                config: RequestConfig {
                    model: Some("sonnet".into()),
                    developer_instructions: Some("standing rules".into()),
                    ..RequestConfig::default()
                },
            },
            Arc::new(CollectSink::default()),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while !capture.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let launch = fs::read_to_string(capture).unwrap();
    assert!(
        launch.contains("arg=--resume=bound\n"),
        "captured launch:\n{launch}"
    );
    assert!(launch.contains("arg=--model\narg=sonnet\n"));
    assert!(!launch.contains("--append-system-prompt"));
    assert!(!launch.contains("--session-id"));
    session.close().await.unwrap();
}

#[tokio::test]
async fn resume_of_an_unknown_conversation_fails_with_the_provider_reason() {
    for exit in [ProviderExit::BeforeTheTurn, ProviderExit::AfterReadingIt] {
        let missing = vertebrae_core::session::ProviderResumeId::from("missing");
        assert_unknown_source_fails_with_provider_reason(SessionMode::Resume(missing), exit).await;
    }
}

#[tokio::test]
async fn unknown_resume_that_closes_stdin_before_reporting_fails_with_the_provider_reason() {
    let missing = vertebrae_core::session::ProviderResumeId::from("missing");
    assert_unknown_source_fails_with_provider_reason(
        SessionMode::Resume(missing),
        ProviderExit::AfterRefusingIt,
    )
    .await;
}

#[tokio::test]
async fn fork_of_an_unknown_conversation_fails_with_the_provider_reason() {
    for exit in [ProviderExit::BeforeTheTurn, ProviderExit::AfterReadingIt] {
        let missing = vertebrae_core::session::ProviderResumeId::from("missing");
        assert_unknown_source_fails_with_provider_reason(SessionMode::Fork(missing), exit).await;
    }
}

#[tokio::test]
async fn fork_starts_a_new_conversation_from_the_source_and_reports_its_id() {
    let temp = TempDir::new().unwrap();
    let capture = temp.path().join("launch.txt");
    let executable = script(
        &temp,
        "fork",
        &format!(
            r#"#!/bin/sh
printf 'arg=%s\n' "$@" > '{}.tmp'
mv '{}.tmp' '{}'
while IFS= read -r _; do :; done
"#,
            capture.display(),
            capture.display(),
            capture.display()
        ),
    );
    let session = runtime(executable)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("execution-5"),
                stream_id: StreamId::from("fork-stream"),
                mode: SessionMode::Fork(vertebrae_core::session::ProviderResumeId::from("source")),
                config: RequestConfig {
                    developer_instructions: Some("standing rules".into()),
                    ..RequestConfig::default()
                },
            },
            Arc::new(CollectSink::default()),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    let forked = session.provider_resume_id().unwrap().as_str().to_string();
    assert!(uuid::Uuid::parse_str(&forked).is_ok(), "fork id: {forked}");
    tokio::time::timeout(Duration::from_secs(2), async {
        while !capture.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let launch = fs::read_to_string(capture).unwrap();
    assert!(
        launch.contains(&format!(
            "arg=--resume=source\narg=--fork-session\narg=--session-id\narg={forked}\n"
        )),
        "captured launch:\n{launch}"
    );
    assert!(!launch.contains("--append-system-prompt"));
    session.close().await.unwrap();
}

/// When a provider that cannot find the conversation reports it and exits,
/// relative to the first turn.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ProviderExit {
    BeforeTheTurn,
    AfterReadingIt,
    /// It closes stdin first, so writing the turn fails before the reason arrives.
    AfterRefusingIt,
}

async fn assert_unknown_source_fails_with_provider_reason(mode: SessionMode, exit: ProviderExit) {
    let temp = TempDir::new().unwrap();
    let mut provider = Lifeline::new(temp.path());
    let release = temp.path().join("release");
    let until_exit = match exit {
        ProviderExit::BeforeTheTurn => String::new(),
        ProviderExit::AfterReadingIt => "IFS= read -r _".into(),
        ProviderExit::AfterRefusingIt => format!(
            "while [ ! -e '{}' ] && [ -d '{}' ]; do sleep 0.01; done",
            release.display(),
            temp.path().display()
        ),
    };
    let closed_stdin = if exit == ProviderExit::AfterRefusingIt {
        "exec </dev/null"
    } else {
        ""
    };
    let body = format!(
        r#"#!/bin/sh
{closed_stdin}
{hold}
{until_exit}
printf '%s\n' 'No conversation found with session ID: missing' >&2
printf '%s\n' '{{"type":"result","subtype":"error_during_execution","is_error":true,"num_turns":0,"session_id":"missing","errors":["No conversation found with session ID: missing"]}}'
exit 1
"#,
        hold = provider.hold()
    );
    let executable = script(&temp, "resume-missing", &body);
    let session = runtime(executable)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("execution-3"),
                stream_id: StreamId::from("missing-stream"),
                mode,
                config: RequestConfig::default(),
            },
            Arc::new(CollectSink::default()),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    provider.held().await;

    let send = tokio::time::timeout(
        WATCHDOG,
        session.send(SendTurnRequest {
            turn_id: TurnId::from("turn-1"),
            content: "continue".into(),
            output_schema: None,
            settings: Default::default(),
        }),
    );
    let send = match exit {
        ProviderExit::BeforeTheTurn => {
            provider.all_exited().await;
            send.await
        }
        ProviderExit::AfterReadingIt => send.await,
        ProviderExit::AfterRefusingIt => {
            let report = async {
                // The write has failed once the session has nothing left to do.
                settle().await;
                fs::write(&release, "").unwrap();
            };
            tokio::join!(send, report).0
        }
    }
    .expect("the turn was neither sent nor refused");
    let error = match send {
        Err(error) => {
            assert!(
                matches!(error, HarnessError::SessionNotFound(_)),
                "unexpected send error: {error:?}"
            );
            error.to_string()
        }
        Ok(turn) => {
            let outcome = tokio::time::timeout(WATCHDOG, turn.await_outcome())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(outcome.status, CompletionStatus::Failed);
            outcome.error.unwrap()
        }
    };
    assert!(
        error.contains("No conversation found with session ID: missing"),
        "unexpected error: {error}"
    );
    let close = session.close().await.unwrap_err();
    assert!(
        matches!(&close, HarnessError::SessionNotFound(message) if message.contains("No conversation found")),
        "unexpected close: {close:?}"
    );
}

#[tokio::test]
async fn a_turn_may_restate_the_process_output_schema() {
    let temp = TempDir::new().unwrap();
    let executable = script(
        &temp,
        "schema",
        r#"#!/bin/sh
initialized=0
while IFS= read -r line; do
  if [ "$initialized" -eq 0 ]; then
    printf '%s\n' '{"type":"system","subtype":"init","session_id":"schema-session","model":"sonnet"}'
    initialized=1
  fi
  printf '%s\n' '{"type":"result","subtype":"success","result":"","structured_output":{"ok":true}}'
done
"#,
    );
    let schema = serde_json::json!({"type": "object"});
    let session = runtime(executable)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("execution-4"),
                stream_id: StreamId::from("schema-stream"),
                mode: SessionMode::New,
                config: RequestConfig {
                    output_schema: Some(schema.clone()),
                    ..RequestConfig::default()
                },
            },
            Arc::new(CollectSink::default()),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    let turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::from("turn-1"),
            content: "answer".into(),
            output_schema: Some(schema),
            settings: Default::default(),
        })
        .await
        .unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(3), turn.await_outcome())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(outcome.status, CompletionStatus::Completed);
    assert_eq!(
        outcome.structured_output,
        Some(serde_json::json!({"ok": true}))
    );

    let error = match session
        .send(SendTurnRequest {
            turn_id: TurnId::from("turn-2"),
            content: "answer".into(),
            output_schema: Some(serde_json::json!({"type": "array"})),
            settings: Default::default(),
        })
        .await
    {
        Ok(_) => panic!("a different per-turn schema must be rejected"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("new Claude process"));
}

#[tokio::test]
async fn initialization_timeout_fails_and_reaps_instead_of_hanging() {
    let temp = TempDir::new().unwrap();
    let mut provider = Lifeline::new(temp.path());
    let executable = script(
        &temp,
        "no-init",
        &format!("#!/bin/sh\n{}\nsleep 600\n", provider.hold()),
    );
    let runtime = ClaudeRuntime::new(ClaudeProviderConfig {
        executable: Some(executable),
        initialization_timeout: Duration::from_millis(50),
        cleanup_timeout: Duration::from_millis(200),
        ..ClaudeProviderConfig::default()
    });
    let session = runtime
        .start_session(
            StartSessionRequest {
                session_id: SessionId::from("placeholder"),
                stream_id: StreamId::from("timeout-stream"),
                mode: SessionMode::New,
                config: RequestConfig::default(),
            },
            Arc::new(CollectSink::default()),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    provider.held().await;

    let send = session.send(SendTurnRequest {
        turn_id: TurnId::from("timeout-turn"),
        content: "hello".into(),
        output_schema: None,
        settings: Default::default(),
    });
    let result = tokio::time::timeout(WATCHDOG, send)
        .await
        .expect("the session waited for a provider that never initializes");
    let error = match result {
        Ok(_) => panic!("first turn should fail when Claude never initializes"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("timed out"));
    provider.all_exited().await;
}

#[tokio::test]
async fn terminal_result_then_hang_finishes_once_and_reaps_promptly() {
    let temp = TempDir::new().unwrap();
    let provider = Lifeline::new(temp.path());
    let executable = script(
        &temp,
        "terminal-hang",
        &format!(
            r#"#!/bin/sh
{}
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"terminal-session"}}'
printf '%s\n' '{{"type":"result","subtype":"success","result":"done"}}'
sleep 600
"#,
            provider.hold()
        ),
    );
    let sink = Arc::new(CollectSink::default());
    let handle = runtime(executable)
        .run_once(
            RunRequest {
                run_id: RunId::from("terminal-run"),
                stream_id: StreamId::from("terminal-stream"),
                prompt: "finish".into(),
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    let outcome = tokio::time::timeout(WATCHDOG, handle.await_outcome())
        .await
        .expect("the run waited for a provider that never exits")
        .unwrap();
    assert_eq!(outcome.status, CompletionStatus::Completed);
    provider.all_exited().await;
    assert_eq!(
        sink.0
            .lock()
            .unwrap()
            .iter()
            .filter(|event| matches!(event.payload, HarnessEventPayloadV1::RunFinished(_)))
            .count(),
        1
    );
}

#[tokio::test]
async fn never_resolving_controls_do_not_block_one_shot_cancel() {
    let temp = TempDir::new().unwrap();
    let control_line = r#"{"type":"control_request","request_id":"never","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"pwd"}}}"#;
    let one_shot = script(
        &temp,
        "never-run",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"never-run-session\"}}'\nprintf '%s\\n' '{}'\nsleep 30\n",
            control_line
        ),
    );
    let run_sink = Arc::new(CollectSink::default());
    let run = runtime(one_shot)
        .run_once(
            RunRequest {
                run_id: RunId::from("never-run"),
                stream_id: StreamId::from("never-run-stream"),
                prompt: "go".into(),
                config: RequestConfig::default(),
            },
            run_sink.clone(),
            Arc::new(NeverControls),
        )
        .await
        .unwrap();
    wait_for_payload(&run_sink, |payload| {
        matches!(payload, HarnessEventPayloadV1::ControlRequested(_))
    })
    .await;
    run.cancel().await.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), run.await_outcome())
            .await
            .unwrap()
            .unwrap()
            .status,
        CompletionStatus::Cancelled
    );
    assert!(run_sink.0.lock().unwrap().iter().any(|event| matches!(&event.payload, HarnessEventPayloadV1::ControlResolved(resolution) if resolution.source == ResolutionSource::Cancelled)));
}

#[tokio::test]
async fn usage_snapshots_and_terminal_delta_aggregate_exactly_once() {
    let temp = TempDir::new().unwrap();
    let executable = script(
        &temp,
        "usage",
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"usage-session"}'
printf '%s\n' '{"type":"stream_event","event":{"type":"message_delta","usage":{"input_tokens":5,"output_tokens":2}}}'
printf '%s\n' '{"type":"assistant","message":{"usage":{"input_tokens":10,"cache_read_input_tokens":3,"output_tokens":4},"content":[]}}'
printf '%s\n' '{"type":"result","subtype":"success","result":"done","total_cost_usd":0.25,"usage":{"input_tokens":10,"cache_read_input_tokens":3,"output_tokens":4}}'
"#,
    );
    let sink = Arc::new(CollectSink::default());
    let handle = runtime(executable)
        .run_once(
            RunRequest {
                run_id: RunId::from("usage-run"),
                stream_id: StreamId::from("usage-stream"),
                prompt: "usage".into(),
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    assert_eq!(
        handle.await_outcome().await.unwrap().status,
        CompletionStatus::Completed
    );
    let mut projection = HarnessProjection::new(64);
    for event in sink.0.lock().unwrap().iter().cloned() {
        projection.ingest(event).unwrap();
    }
    let stream = projection.stream(&StreamId::from("usage-stream")).unwrap();
    assert_eq!(stream.turn_usage_total.tokens.input_tokens, 10);
    assert_eq!(stream.turn_usage_total.tokens.cached_input_tokens, 3);
    assert_eq!(stream.turn_usage_total.tokens.output_tokens, 4);
    assert_eq!(stream.turn_usage_total.cost_microusd, 250_000);
    assert_eq!(
        stream.session_usage.as_ref().unwrap().tokens.input_tokens,
        10
    );
}

#[tokio::test]
async fn malformed_message_content_is_terminal_while_unknown_content_is_contained() {
    let temp = TempDir::new().unwrap();
    let malformed = script(
        &temp,
        "malformed-message-content",
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"malformed-message"}'
printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"missing-name","input":{}}]}}'
printf '%s\n' '{"type":"result","subtype":"success","result":"must-not-win"}'
"#,
    );
    let sink = Arc::new(CollectSink::default());
    let handle = runtime(malformed)
        .run_once(
            RunRequest {
                run_id: RunId::from("malformed-message-run"),
                stream_id: StreamId::from("malformed-message-stream"),
                prompt: "go".into(),
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    let outcome = handle.await_outcome().await.unwrap();
    assert_eq!(outcome.status, CompletionStatus::Failed);
    assert!(
        outcome
            .error
            .as_deref()
            .unwrap()
            .contains("tool_use content block has no name")
    );
    {
        let events = sink.0.lock().unwrap();
        assert!(events.iter().any(|event| matches!(
            &event.payload,
            HarnessEventPayloadV1::Error(error)
                if error.code.as_deref() == Some("claude_malformed_record")
        )));
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event.payload, HarnessEventPayloadV1::RunFinished(_)))
                .count(),
            1
        );
    }

    let unknown = script(
        &temp,
        "unknown-message-content",
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"unknown-message"}'
printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"future_content","payload":{"ok":true}},{"type":"text","text":"continued"}]}}'
printf '%s\n' '{"type":"result","subtype":"success","result":"done"}'
"#,
    );
    let sink = Arc::new(CollectSink::default());
    let handle = runtime(unknown)
        .run_once(
            RunRequest {
                run_id: RunId::from("unknown-message-run"),
                stream_id: StreamId::from("unknown-message-stream"),
                prompt: "go".into(),
                config: RequestConfig::default(),
            },
            sink.clone(),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    assert_eq!(
        handle.await_outcome().await.unwrap().status,
        CompletionStatus::Completed
    );
    let events = sink.0.lock().unwrap();
    assert!(events.iter().any(|event| matches!(
        &event.payload,
        HarnessEventPayloadV1::Warning(warning)
            if warning.code.as_deref() == Some("claude_unknown_content_block")
    )));
    assert!(events.iter().any(
        |event| matches!(&event.payload, HarnessEventPayloadV1::Text(text) if text.text == "continued")
    ));
}

#[tokio::test]
async fn diagnostic_sink_and_stdout_read_failures_are_terminal() {
    let temp = TempDir::new().unwrap();
    let warning = script(
        &temp,
        "warning-failure",
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"warning-session"}'
printf '%s\n' 'warning' >&2
sleep 1
"#,
    );
    let handle = runtime(warning)
        .run_once(
            RunRequest {
                run_id: RunId::from("warning-run"),
                stream_id: StreamId::from("warning-stream"),
                prompt: "warn".into(),
                config: RequestConfig::default(),
            },
            Arc::new(FailWarningsSink),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    assert!(
        handle
            .await_outcome()
            .await
            .unwrap_err()
            .to_string()
            .contains("event sink")
    );

    let invalid = script(
        &temp,
        "invalid-utf8",
        "#!/bin/sh\nprintf '%s\\n' '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"read-session\"}'\nprintf '\\377\\n'\n",
    );
    let handle = runtime(invalid)
        .run_once(
            RunRequest {
                run_id: RunId::from("read-run"),
                stream_id: StreamId::from("read-stream"),
                prompt: "read".into(),
                config: RequestConfig::default(),
            },
            Arc::new(CollectSink::default()),
            Arc::new(ResolvingControls::default()),
        )
        .await
        .unwrap();
    let outcome = handle.await_outcome().await.unwrap();
    assert_eq!(outcome.status, CompletionStatus::Failed);
    assert!(outcome.error.unwrap().contains("stdout"));
}

fn runtime(executable: PathBuf) -> ClaudeRuntime {
    ClaudeRuntime::new(ClaudeProviderConfig {
        executable: Some(executable),
        cleanup_timeout: Duration::from_secs(1),
        root_locator_resolver: Some(Arc::new(|session_id: &SessionId| {
            Ok(Some(ProviderThreadRef::new(format!(
                "fixture://root/{}",
                session_id.as_str()
            ))))
        })),
        ..ClaudeProviderConfig::default()
    })
}

#[tokio::test]
async fn capabilities_advertise_haiku_5_5_without_opus_fast_mode() {
    let temp = TempDir::new().unwrap();
    let executable = temp.path().join("claude");
    fs::write(&executable, "fixture").unwrap();

    let capabilities = runtime(executable).capabilities().await.unwrap();
    assert!(capabilities.available);
    let model = capabilities
        .models
        .iter()
        .find(|model| model.id == "claude-haiku-5-5")
        .expect("Haiku 5.5 must be discoverable by harness consumers");
    assert_eq!(model.label, "Claude Haiku 5.5");
    assert!(model.supported_speed_tiers.is_empty());
    assert_eq!(capabilities.default_model.as_deref(), Some("sonnet"));
}

#[tokio::test]
async fn capabilities_advertise_confirmed_fable_5_2_and_keep_legacy_ids() {
    let temp = TempDir::new().unwrap();
    let executable = temp.path().join("claude");
    fs::write(&executable, "fixture").unwrap();
    let capabilities = runtime(executable).capabilities().await.unwrap();
    let model = capabilities
        .models
        .iter()
        .find(|model| model.id == "claude-fable-5-2")
        .unwrap();
    assert_eq!(model.label, "Claude Fable 5.2");
    assert!(
        model
            .supported_speed_tiers
            .contains(&vertebrae_core::session::SpeedTier::Fast)
    );
    assert!(
        capabilities
            .models
            .iter()
            .any(|model| model.id == "claude-opus-4-8")
    );
}

async fn wait_for_payload(
    sink: &Arc<CollectSink>,
    predicate: impl Fn(&HarnessEventPayloadV1) -> bool,
) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if sink
                .0
                .lock()
                .unwrap()
                .iter()
                .any(|event| predicate(&event.payload))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("expected harness event was not emitted");
}

fn script(temp: &TempDir, name: &str, body: &str) -> PathBuf {
    vertebrae_test_executables::fake_executable(temp.path(), name, body).unwrap()
}

#[tokio::test]
async fn steering_echo_is_attributed_using_its_order_relative_to_the_result() {
    for follow_up in [false, true] {
        tokio::time::timeout(Duration::from_secs(5), async {
            let temp = TempDir::new().unwrap();
            let capture = temp.path().join("steer.jsonl");
            let executable = script(&temp, "steering", r#"#!/bin/sh
IFS= read -r initial || exit 1
printf '%s\n' '{"type":"system","subtype":"init","session_id":"provider-session","model":"sonnet","transcript_path":"opaque://steer.jsonl"}'
IFS= read -r steering || exit 1
printf '%s\n' "$steering" >> "$CAPTURE"
for status in queued started completed; do
    printf '{"type":"command_lifecycle","subtype":"%s","uuid":"steering-command","session_id":"provider-session"}\n' "$status"
done
result='{"type":"result","subtype":"success","result":"answer"}'
if [ "$FOLLOW_UP" = yes ]; then printf '%s\n' "$result"; fi
printf '%s\n' "$steering" "$steering" "$result"
while IFS= read -r line; do printf '%s\n' "$line" >> "$CAPTURE"; done
"#);
            let mut provider = ClaudeProviderConfig { executable: Some(executable), ..Default::default() };
            provider.environment.insert("CAPTURE".into(), capture.to_string_lossy().into_owned());
            provider.environment.insert("FOLLOW_UP".into(), if follow_up { "yes" } else { "no" }.into());
            let sink = Arc::new(CollectSink::default());
            let session = ClaudeRuntime::new(provider).start_session(StartSessionRequest {
                session_id: SessionId::new("local-session"),
                stream_id: StreamId::new("stream"),
                mode: SessionMode::New,
                config: RequestConfig::default(),
            }, sink.clone(), Arc::new(ResolvingControls::default())).await.unwrap();
            let turn_id = TurnId::new("local-turn");
            let turn = session.send(SendTurnRequest {
                turn_id: turn_id.clone(),
                content: "root".into(),
                output_schema: None,
                settings: Default::default(),
            }).await.unwrap();
            assert!(session.steer(&TurnId::new("stale"), "wrong".into()).await.is_err());
            let delivered = session.steer(&turn_id, "exact\nsteer".into()).await.unwrap();
            assert_eq!(delivered != turn_id, follow_up);
            let outcome = turn.await_outcome().await.unwrap();
            loop {
                if sink.0.lock().unwrap().iter().any(|event|
                    event.correlation.turn_id.as_ref() == Some(&delivered)
                        && matches!(event.payload, HarnessEventPayloadV1::TurnFinished(_))
                ) {
                    break;
                }
                tokio::task::yield_now().await;
            }
            assert!(session.steer(&turn_id, "too late".into()).await.is_err());
            session.close().await.unwrap();
            let frame: serde_json::Value = serde_json::from_str(&fs::read_to_string(capture).unwrap()).unwrap();
            assert!(uuid::Uuid::parse_str(frame["uuid"].as_str().unwrap()).is_ok());
            assert_eq!(frame, serde_json::json!({
                "type":"user", "uuid":frame["uuid"], "session_id":"provider-session",
                "parent_tool_use_id":null, "message":{"role":"user","content":"exact\nsteer"}
            }));
            let events = sink.0.lock().unwrap();
            assert_balanced_turn(&events, turn_id.as_str(), &outcome);
            assert_balanced_turn(&events, delivered.as_str(), &outcome);
            assert!(!events.iter().any(|event| matches!(&event.payload,
                HarnessEventPayloadV1::Warning(warning)
                    if warning.code.as_deref() == Some("claude_unknown_record"))));
            let finish = events.iter().find(|event|
                event.correlation.turn_id.as_ref() == Some(&turn_id)
                    && matches!(event.payload, HarnessEventPayloadV1::TurnFinished(_))
            ).unwrap();
            let inputs: Vec<_> = events.iter().filter(|event|
                matches!(&event.payload, HarnessEventPayloadV1::TurnInput(input) if input.content == "exact\nsteer")
            ).collect();
            assert_eq!(inputs.len(), 1);
            assert_eq!(finish.sequence < inputs[0].sequence, follow_up);
            assert_eq!(inputs[0].correlation.turn_id.as_ref(), Some(&delivered));
        }).await.unwrap();
    }
}

#[tokio::test]
async fn missing_steering_echo_retires_delivery_without_a_second_turn() {
    struct StopProbe {
        sink: CollectSink,
        written: tokio::sync::Notify,
    }

    #[async_trait]
    impl EventSink for StopProbe {
        async fn emit(&self, event: HarnessEventV1) -> Result<(), HarnessError> {
            let written = matches!(&event.payload, HarnessEventPayloadV1::Text(text)
                if text.text == "steer frame received");
            self.sink.emit(event).await?;
            if written {
                self.written.notify_one();
            }
            Ok(())
        }
    }

    for finish_turn in [false, true] {
        tokio::time::timeout(WATCHDOG, async {
            let temp = TempDir::new().unwrap();
            let executable = script(&temp, "stop-steering", r#"#!/bin/sh
IFS= read -r initial || exit 1
printf '%s\n' '{"type":"system","subtype":"init","session_id":"provider-session","model":"sonnet","transcript_path":"opaque://steer.jsonl"}'
IFS= read -r steering || exit 1
printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"steer frame received"}]}}'
if [ "$FINISH_TURN" = yes ]; then
    printf '%s\n' '{"type":"command_lifecycle","subtype":"completed","uuid":"steering-command"}'
    printf '%s\n' '{"type":"result","subtype":"success","result":"answer"}'
fi
while IFS= read -r line; do :; done
"#);
            let sink = Arc::new(StopProbe { sink: CollectSink::default(), written: tokio::sync::Notify::new() });
            let mut provider = ClaudeProviderConfig {
                executable: Some(executable),
                acknowledgement_timeout: Duration::from_secs(1),
                cleanup_timeout: Duration::from_millis(200),
                ..Default::default()
            };
            provider.environment.insert("FINISH_TURN".into(), if finish_turn { "yes" } else { "no" }.into());
            let session = ClaudeRuntime::new(provider)
                .start_session(StartSessionRequest {
                    session_id: SessionId::new("local-session"),
                    stream_id: StreamId::new("stream"),
                    mode: SessionMode::New,
                    config: RequestConfig::default(),
                }, sink.clone(), Arc::new(ResolvingControls::default())).await.unwrap();
            let turn_id = TurnId::new("local-turn");
            let turn = session.send(SendTurnRequest {
                turn_id: turn_id.clone(),
                content: "root".into(),
                output_schema: None,
                settings: Default::default(),
            }).await.unwrap();
            let send = {
                let session = session.clone();
                let turn_id = turn_id.clone();
                tokio::spawn(async move { session.steer(&turn_id, "unconfirmed".into()).await })
            };
            sink.written.notified().await;
            let (status, diagnostic) = if finish_turn {
                (CompletionStatus::Completed, "ended the turn without confirming")
            } else {
                let error = turn.interrupt().await.unwrap_err();
                assert!(error.to_string().contains("confirming steering delivery"));
                session.close().await.unwrap();
                (CompletionStatus::Cancelled, "before confirming")
            };
            assert!(send.await.unwrap().unwrap_err().to_string().contains(diagnostic));
            let outcome = turn.await_outcome().await.unwrap();
            assert_eq!(outcome.status, status);
            assert!(session.steer(&turn_id, "too late".into()).await.is_err());
            session.close().await.unwrap();
            let events = sink.sink.0.lock().unwrap();
            assert_balanced_turn(&events, turn_id.as_str(), &outcome);
            assert!(!events.iter().any(|event| matches!(&event.payload,
                HarnessEventPayloadV1::TurnInput(input) if input.content == "unconfirmed")));
            assert_eq!(events.iter().filter(|event| matches!(event.payload, HarnessEventPayloadV1::TurnStarted(_))).count(), 1);
        }).await.unwrap();
    }
}

#[tokio::test]
async fn long_root_stream_matches_transcript_with_default_and_overridden_locators() {
    const COUNT: usize = 160;
    let temp = TempDir::new().unwrap();
    let expected = (0..COUNT)
        .map(|index| format!("root-{index}"))
        .collect::<Vec<_>>();
    for (name, path, configure_resolver, locator) in [
        ("default", None, false, "claude://session/root"),
        ("resolver", None, true, "fixture://root/root"),
        (
            "path",
            Some("/fixture/root.jsonl"),
            true,
            "/fixture/root.jsonl",
        ),
    ] {
        let mut init = serde_json::json!({"type":"system","subtype":"init","session_id":"root"});
        if let Some(path) = path {
            init["transcript_path"] = path.into();
        }
        let mut source = format!("#!/bin/sh\ncat <<'CLAUDE_JSON'\n{init}\n");
        for text in &expected {
            source.push_str(&format!(
                "{}\n",
                serde_json::json!({
                    "type":"assistant",
                    "message":{"content":[{"type":"text","text":text}]}
                })
            ));
        }
        source.push_str(
            "{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"done\"}\nCLAUDE_JSON\n",
        );
        let executable = script(&temp, name, &source);
        let runtime = if configure_resolver {
            runtime(executable)
        } else {
            ClaudeRuntime::new(ClaudeProviderConfig {
                executable: Some(executable),
                ..ClaudeProviderConfig::default()
            })
        };
        let sink = Arc::new(CollectSink::default());
        let outcome = runtime
            .run_once(
                RunRequest {
                    run_id: RunId::new("root-run"),
                    stream_id: StreamId::new("root-stream"),
                    prompt: "work".into(),
                    config: RequestConfig::default(),
                },
                sink.clone(),
                Arc::new(ResolvingControls::default()),
            )
            .await
            .unwrap()
            .await_outcome()
            .await
            .unwrap();
        assert_eq!(outcome.status, CompletionStatus::Completed);
        let events = sink.0.lock().unwrap();
        let mut declared = false;
        let mut actual = Vec::new();
        for event in events.iter() {
            match &event.payload {
                HarnessEventPayloadV1::ThreadDeclared(thread) => {
                    assert!(!declared);
                    assert_eq!(thread.thread_id.as_str(), "root");
                    assert_eq!(
                        thread.provider_thread_ref.as_ref().unwrap().as_str(),
                        locator
                    );
                    declared = true;
                }
                HarnessEventPayloadV1::Text(text) => {
                    assert!(declared);
                    assert_eq!(event.provider_sequence, Some(actual.len() as u64 + 2));
                    actual.push(text.text.clone());
                }
                _ => {}
            }
        }
        assert_eq!(actual, expected);
    }
}
