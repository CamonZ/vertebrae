use crate::runtime::SequencedEventSink;

use tokio::{io::AsyncWriteExt, process::ChildStdin};
use vertebrae_core::session::{
    DiagnosticEvent, EventCorrelation, HarnessError, HarnessEventPayloadV1, RunId, SessionId,
    StreamId, ThreadId, TurnInput, TurnInputProvenance, TurnStarted,
};

use super::ClaudeDecodeContext;

pub(super) async fn emit_stderr(
    sink: &SequencedEventSink,
    context: &ClaudeDecodeContext,
    root_declared: bool,
    message: String,
) -> Result<(), String> {
    sink.emit_diagnostic(
        context.root_stream_id.clone(),
        canonical_diagnostic_correlation(context, root_declared),
        DiagnosticEvent {
            message,
            code: Some("claude_stderr".into()),
        },
        false,
    )
    .await
    .map_err(|_| "event sink failed while reporting Claude stderr".into())
}

pub(super) async fn malformed_record(
    sink: &SequencedEventSink,
    decoder: &crate::claude::ClaudeStreamDecoder,
    message: String,
) -> String {
    let context = decoder.context();
    let diagnostic = DiagnosticEvent {
        message: message.clone(),
        code: Some("claude_malformed_record".into()),
    };
    match sink
        .emit_diagnostic(
            context.root_stream_id.clone(),
            canonical_diagnostic_correlation(context, decoder.root_declared()),
            diagnostic,
            true,
        )
        .await
    {
        Ok(()) => message,
        Err(_) => "event sink failed while reporting malformed Claude output".into(),
    }
}

pub(super) fn canonical_diagnostic_correlation(
    context: &ClaudeDecodeContext,
    root_declared: bool,
) -> EventCorrelation {
    if root_declared {
        correlation(
            context.session_id.clone(),
            &context.root_thread_id,
            context.turn_id.clone(),
            context.run_id.clone(),
        )
    } else {
        EventCorrelation {
            run_id: context.run_id.clone(),
            ..EventCorrelation::default()
        }
    }
}

pub(super) fn correlation(
    session_id: Option<SessionId>,
    thread_id: &ThreadId,
    turn_id: Option<vertebrae_core::session::TurnId>,
    run_id: Option<RunId>,
) -> EventCorrelation {
    EventCorrelation {
        session_id,
        thread_id: Some(thread_id.clone()),
        turn_id,
        run_id,
        ..EventCorrelation::default()
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(super) async fn emit_run_input(
    sink: &SequencedEventSink,
    stream_id: StreamId,
    correlation: EventCorrelation,
    thread_id: ThreadId,
    run_id: RunId,
    prompt: String,
) -> Result<(), HarnessError> {
    sink.emit_snapshot(
        stream_id.clone(),
        correlation.clone(),
        HarnessEventPayloadV1::TurnStarted(TurnStarted {
            input_summary: summary(&prompt),
        }),
    )
    .await?;
    sink.emit_snapshot(
        stream_id,
        correlation,
        HarnessEventPayloadV1::TurnInput(TurnInput {
            thread_id,
            run_id: Some(run_id),
            content: prompt,
            provenance: TurnInputProvenance::Human,
        }),
    )
    .await
}

pub(super) fn encode_user_message(session_id: Option<&SessionId>, content: &str) -> String {
    user_message(session_id, content).to_string()
}

pub(super) fn user_message(session_id: Option<&SessionId>, content: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "user",
        "session_id": session_id.map(SessionId::as_str),
        "parent_tool_use_id": serde_json::Value::Null,
        "message": { "role": "user", "content": content },
    })
}

pub(super) fn summary(content: &str) -> Option<String> {
    const MAX_CHARS: usize = 160;
    let mut chars = content.chars();
    let summary = chars.by_ref().take(MAX_CHARS).collect::<String>();
    if summary.is_empty() {
        None
    } else if chars.next().is_some() {
        Some(format!("{summary}…"))
    } else {
        Some(summary)
    }
}

pub(super) async fn write_line(stdin: &mut ChildStdin, line: &str) -> std::io::Result<()> {
    stdin.write_all(line.as_bytes()).await?;
    stdin.write_all(b"\n").await?;
    stdin.flush().await
}
