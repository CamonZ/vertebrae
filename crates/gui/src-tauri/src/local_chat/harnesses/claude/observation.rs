use super::super::interactive::{lock, SessionObserver};
#[cfg(unix)]
use crate::local_chat::permissions::PermissionSocketGuard;
use crate::telemetry;
use std::{collections::HashMap, sync::Mutex};
use vertebrae_core::session::TurnId;

pub(super) struct ClaudeObserver {
    traces: Mutex<HashMap<TurnId, telemetry::ClaudeInferenceTrace>>,
    #[cfg(unix)]
    socket: Mutex<Option<PermissionSocketGuard>>,
}

impl ClaudeObserver {
    pub(super) fn new(#[cfg(unix)] socket: PermissionSocketGuard) -> Self {
        Self {
            traces: Mutex::default(),
            #[cfg(unix)]
            socket: Mutex::new(Some(socket)),
        }
    }
}

impl SessionObserver for ClaudeObserver {
    fn trace(&self, session_id: &str, id: &TurnId, len: usize) -> tracing::Span {
        if !telemetry::traces_enabled(vertebrae_sacrum_client::ObservabilitySubsystem::ClaudeCode) {
            return tracing::Span::none();
        }

        let span = tracing::info_span!(
            target: "vertebrae.claude_code.local_chat",
            "local_chat.send_message",
            session.id = session_id,
            turn.id = %id,
            message.content_len = len,
            send.outcome = tracing::field::Empty,
            turn.outcome = tracing::field::Empty,
            inference.delta_count = tracing::field::Empty,
            inference.delta_events_dropped = tracing::field::Empty
        );

        lock(&self.traces).insert(
            id.clone(),
            telemetry::ClaudeInferenceTrace::new(span.clone()),
        );
        span
    }

    fn submitted(&self, span: &tracing::Span, status: &'static str) {
        telemetry::record_message_outcome("live_submission", status);
        span.record("send.outcome", status);
    }

    fn settled(&self, span: &tracing::Span, status: &'static str) {
        telemetry::record_message_outcome("live_turn", status);
        span.record("turn.outcome", status);
    }

    fn finish_trace(&self, id: &TurnId) {
        if let Some(mut trace) = lock(&self.traces).remove(id) {
            trace.finish()
        }
    }

    fn finish(&self) {
        for mut trace in std::mem::take(&mut *lock(&self.traces)).into_values() {
            trace.finish();
        }
        #[cfg(unix)]
        lock(&self.socket).take();
    }

    fn observe(&self, backend: &str, e: &vertebrae_core::session::HarnessEventV1) {
        use vertebrae_core::session::{
            HarnessEventPayloadV1 as P, TurnInputProvenance, UpdateSemantics,
        };

        let c = &e.correlation;
        let session_id = c.session_id.as_ref().map_or(backend, |id| id.as_str());
        let timestamp = &e.timestamp.to_rfc3339();

        if let P::TurnInput(input) = &e.payload {
            if input.provenance == TurnInputProvenance::Human {
                telemetry::record_message_received(
                    "live_connection",
                    session_id,
                    input.thread_id.as_str(),
                    c.turn_id.as_ref().map(TurnId::as_str),
                    e.provider_sequence.or(Some(e.sequence)),
                    Some(timestamp),
                    &input.content,
                );
            }
        }

        if let (UpdateSemantics::Delta, P::Text(text), Some(id)) =
            (e.semantics, &e.payload, &c.turn_id)
        {
            if let Some(trace) = lock(&self.traces).get_mut(id) {
                trace.record_text_delta(
                    telemetry::InferenceDelta {
                        event_id: e.event_id.as_str(),
                        stream_id: e.stream_id.as_str(),
                        sequence: e.sequence,
                        provider_sequence: e.provider_sequence,
                        timestamp,
                        session_id,
                        turn_id: id.as_str(),
                        thread_id: c.thread_id.as_ref().map(|i| i.as_str()),
                        run_id: c.run_id.as_ref().map(|i| i.as_str()),
                        item_id: c.item_id.as_ref().map(|i| i.as_str()),
                        tool_call_id: c.tool_call_id.as_ref().map(|i| i.as_str()),
                        parent_tool_call_id: c.parent_tool_call_id.as_ref().map(|i| i.as_str()),
                        provider_resume_id: c.provider_resume_id.as_ref().map(|i| i.as_str()),
                    },
                    &text.text,
                );
            }
        }
    }
}
