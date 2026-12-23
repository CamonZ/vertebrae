//! Lightweight tracing-based telemetry for `vertebrae-chat-runtime`.
//!
//! Host applications (such as the desktop GUI or daemon) can subscribe to the
//! emitted `tracing` spans/events with OpenTelemetry or any other subscriber.

use std::sync::atomic::{AtomicBool, Ordering};
use vertebrae_sacrum_client::ObservabilitySubsystem;

static CLAUDE_TRACES_ENABLED: AtomicBool = AtomicBool::new(false);

pub fn set_claude_traces_enabled(enabled: bool) {
    CLAUDE_TRACES_ENABLED.store(enabled, Ordering::Relaxed);
}

pub(crate) fn traces_enabled(subsystem: ObservabilitySubsystem) -> bool {
    matches!(subsystem, ObservabilitySubsystem::ClaudeCode)
        && CLAUDE_TRACES_ENABLED.load(Ordering::Relaxed)
}

#[allow(dead_code)]
pub(crate) struct InferenceDelta<'a> {
    pub(crate) event_id: &'a str,
    pub(crate) stream_id: &'a str,
    pub(crate) sequence: u64,
    pub(crate) provider_sequence: Option<u64>,
    pub(crate) timestamp: &'a str,
    pub(crate) session_id: &'a str,
    pub(crate) turn_id: &'a str,
    pub(crate) thread_id: Option<&'a str>,
    pub(crate) run_id: Option<&'a str>,
    pub(crate) item_id: Option<&'a str>,
    pub(crate) tool_call_id: Option<&'a str>,
    pub(crate) parent_tool_call_id: Option<&'a str>,
    pub(crate) provider_resume_id: Option<&'a str>,
}

pub(crate) struct ClaudeInferenceTrace {
    span: tracing::Span,
    delta_count: u64,
    dropped: u64,
}

impl ClaudeInferenceTrace {
    pub(crate) fn new(span: tracing::Span) -> Self {
        Self {
            span,
            delta_count: 0,
            dropped: 0,
        }
    }

    pub(crate) fn record_text_delta(&mut self, _delta: InferenceDelta<'_>, _text: &str) {
        self.delta_count = self.delta_count.saturating_add(1);
    }

    pub(crate) fn finish(&mut self) {
        self.span.record("inference.delta_count", self.delta_count);
        self.span
            .record("inference.delta_events_dropped", self.dropped);
    }
}

pub(crate) fn record_message_outcome(stage: &'static str, status: &'static str) {
    tracing::debug!(
        target: "vertebrae.local_chat.claude_code",
        stage,
        status,
        "local_chat.message_outcome"
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn record_message_received(
    source: &'static str,
    session_id: &str,
    thread_id: &str,
    turn_id: Option<&str>,
    sequence: Option<u64>,
    timestamp: Option<&str>,
    content: &str,
) {
    tracing::debug!(
        target: "vertebrae.local_chat.claude_code",
        source,
        session_id,
        thread_id,
        turn_id = turn_id.unwrap_or(""),
        sequence = sequence.unwrap_or(0),
        timestamp = timestamp.unwrap_or(""),
        content_len = content.len(),
        "local_chat.message_received"
    );
}
