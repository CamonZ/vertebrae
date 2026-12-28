//! Provider mock that streams one assistant message in three text deltas and
//! waits for the scenario before the first and before the rest, so a scenario
//! can observe the message while it is incomplete.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::MockResponse;
use crate::mock_response::stdout_release_path;

const FIRST_DELTA: &str = r#"{"mock_wait_for_release":"first"}"#;
const REMAINING_DELTAS: &str = r#"{"mock_wait_for_release":"rest"}"#;
const ITEM_ID: &str = "msg-stream";
const SESSION_ID: &str = "sess-stream";

/// Token counts the mock provider reports for its turn.
#[derive(Debug, Clone, Copy)]
pub struct StreamedUsage {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
}

#[derive(Debug)]
pub struct StreamingMock {
    prompt: String,
    fixture: PathBuf,
}

impl StreamingMock {
    /// Write the fixture that streams `fragments` in the wire format of
    /// `harness`, with both checkpoints closed.
    pub fn new(
        response: MockResponse,
        harness: &str,
        fragments: &[String; 3],
        usage: StreamedUsage,
    ) -> Self {
        let output_dir = response.output_dir().to_path_buf();
        let response = match harness {
            "claude" => claude_stream(response, fragments, usage),
            "codex" => codex_stream(response, fragments, usage),
            other => panic!("unknown harness {other:?}"),
        };
        let prompt = response.build().expect("MockResponse envelope builds");
        let envelope: Value = serde_json::from_str(&prompt).expect("mock envelope");
        let fixture = output_dir.join(
            envelope["stdout_file"]
                .as_str()
                .expect("stream stdout file"),
        );
        let mock = Self { prompt, fixture };
        for checkpoint in [FIRST_DELTA, REMAINING_DELTAS] {
            let marker = mock.marker(checkpoint);
            if marker.exists() {
                std::fs::remove_file(marker).expect("clear previous stream checkpoint");
            }
        }
        mock
    }

    /// The envelope to use verbatim as the step's prompt.
    pub fn prompt(&self) -> &str {
        &self.prompt
    }

    pub fn release_first(&self) {
        self.release(FIRST_DELTA);
    }

    pub fn release_remaining(&self) {
        self.release(REMAINING_DELTAS);
    }

    fn release(&self, checkpoint: &str) {
        std::fs::write(self.marker(checkpoint), "").expect("release stream checkpoint");
    }

    fn marker(&self, checkpoint: &str) -> PathBuf {
        stdout_release_path(&self.fixture, checkpoint).expect("checkpoint directive")
    }
}

fn claude_stream(
    builder: MockResponse,
    fragments: &[String; 3],
    usage: StreamedUsage,
) -> MockResponse {
    let usage = json!({
        "input_tokens": usage.input,
        "cache_read_input_tokens": usage.cached,
        "output_tokens": usage.output
    });
    let stream_event = |event: Value| {
        line(json!({"type": "stream_event", "session_id": SESSION_ID, "event": event}))
    };
    let text_delta = |text: &str| {
        stream_event(json!({
            "type": "content_block_delta", "index": 0,
            "delta": {"type": "text_delta", "text": text}
        }))
    };

    builder
        .with_stdout_line(line(
            json!({"type": "system", "subtype": "init", "session_id": SESSION_ID}),
        ))
        .with_stdout_line(FIRST_DELTA)
        .with_stdout_line(stream_event(
            json!({"type": "message_start", "message": {"id": ITEM_ID}}),
        ))
        .with_stdout_line(stream_event(json!({
            "type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}
        })))
        .with_stdout_line(text_delta(&fragments[0]))
        .with_stdout_line(REMAINING_DELTAS)
        .with_stdout_line(text_delta(&fragments[1]))
        .with_stdout_line(text_delta(&fragments[2]))
        .with_stdout_line(line(json!({
            "type": "assistant", "session_id": SESSION_ID,
            "message": {
                "id": ITEM_ID, "role": "assistant",
                "content": [{"type": "text", "text": fragments.concat()}],
                "usage": usage
            }
        })))
        .with_stdout_line(stream_event(
            json!({"type": "content_block_stop", "index": 0}),
        ))
        .with_stdout_line(stream_event(json!({
            "type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": usage
        })))
        .with_stdout_line(stream_event(json!({"type": "message_stop"})))
        .with_stdout_line(line(json!({
            "type": "result", "subtype": "success", "is_error": false, "duration_ms": 1.0,
            "result": "done", "session_id": SESSION_ID, "usage": usage
        })))
}

fn codex_stream(
    builder: MockResponse,
    fragments: &[String; 3],
    usage: StreamedUsage,
) -> MockResponse {
    let notification =
        |method: &str, params: Value| line(json!({"method": method, "params": params}));
    let text_delta = |text: &str| {
        notification(
            "item/agentMessage/delta",
            json!({"itemId": ITEM_ID, "delta": text}),
        )
    };
    let tokens = json!({
        "totalTokens": usage.input + usage.output,
        "inputTokens": usage.input,
        "cachedInputTokens": usage.cached,
        "outputTokens": usage.output,
        "reasoningTokens": 0
    });

    builder
        .with_stdout_line(FIRST_DELTA)
        .with_stdout_line(notification(
            "item/started",
            json!({"item": {"id": ITEM_ID, "type": "agentMessage", "text": ""}}),
        ))
        .with_stdout_line(text_delta(&fragments[0]))
        .with_stdout_line(REMAINING_DELTAS)
        .with_stdout_line(text_delta(&fragments[1]))
        .with_stdout_line(text_delta(&fragments[2]))
        .with_stdout_line(notification(
            "item/completed",
            json!({"item": {"id": ITEM_ID, "type": "agentMessage", "text": fragments.concat()}}),
        ))
        .with_stdout_line(notification(
            "thread/tokenUsage/updated",
            json!({"tokenUsage": {"total": tokens, "last": tokens, "modelContextWindow": 258_400}}),
        ))
        .with_stdout_line(notification(
            "turn/completed",
            json!({"turn": {"status": "completed", "durationMs": 1}}),
        ))
}

fn line(value: Value) -> String {
    let mut encoded = value.to_string();
    while encoded.contains("}}") {
        encoded = encoded.replace("}}", "} }");
    }
    encoded
}
