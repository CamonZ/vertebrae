use std::collections::HashMap;
use std::sync::Arc;

use tokio::{
    process::{Child, ChildStdin},
    sync::{mpsc, oneshot, watch},
};
use vertebrae_core::session::{
    CompletionStatus, ControlSink, EventCorrelation, EventSink, HarnessError,
    HarnessEventPayloadV1, ResolutionSource, SessionCloseOutcome, SessionCloseStatus, StreamId,
    ThreadKind, TurnId, TurnInput, TurnInputProvenance, TurnOutcome, TurnSettings, TurnStarted,
};
use vertebrae_harness_runtime::{EventSequencer, SequencedEventSink};

use crate::{ClaudeDecodeContext, ClaudeRootLocatorResolver, ClaudeStreamDecoder};

use super::{
    OutcomeState, PendingTurn, SessionCommand,
    controls::{
        ControlCompletion, dispatch_provider_draft, emit_control_resolution,
        provider_control_input, settle_pending_controls,
    },
    deadlines::{Expired, Handshake, SessionDeadlines, SessionTimeouts},
    events::{
        canonical_diagnostic_correlation, correlation, emit_diagnostic, emit_runtime_event,
        encode_user_message, trace, write_line,
    },
    process::{ProcessOutput, StderrTail, reap, spawn_output_readers, wait_then_reap},
    settings::{PendingSettings, TurnSubmission},
};

#[allow(clippy::too_many_arguments)]
#[expect(
    clippy::cognitive_complexity,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::wildcard_enum_match_arm,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(super) async fn run_persistent_process_v2(
    mut child: Child,
    mut stdin: ChildStdin,
    stdout: tokio::process::ChildStdout,
    stderr: tokio::process::ChildStderr,
    mut commands: mpsc::UnboundedReceiver<SessionCommand>,
    close_tx: watch::Sender<OutcomeState<SessionCloseOutcome>>,
    context: ClaudeDecodeContext,
    resuming: bool,
    event_sink: Arc<dyn EventSink>,
    control_sink: Arc<dyn ControlSink>,
    timeouts: SessionTimeouts,
    root_locator_resolver: Option<Arc<dyn ClaudeRootLocatorResolver>>,
    mut confirmed_settings: TurnSettings,
) {
    let stream_id = context.root_stream_id.clone();
    let sequenced = SequencedEventSink::new(Arc::new(EventSequencer::default()), event_sink);
    let mut decoder =
        ClaudeStreamDecoder::with_root_locator_resolver(context, root_locator_resolver);
    let mut output = spawn_output_readers(stdout, stderr);
    // The UUID echoed by Claude is the delivery boundary. A result before
    // that echo means the provider is consuming the input as a follow-up.
    let mut steering: Option<PendingSteering> = None;
    let mut pending_turn: Option<PendingTurn> = None;
    let mut interrupt: Option<PendingInterrupt> = None;
    let mut deferred_result = None;
    let mut pending_settings: Option<PendingSettings> = None;
    let mut ready_turn: Option<TurnSubmission> = None;
    let mut deadlines = SessionDeadlines::new(timeouts);
    let mut stderr_tail = StderrTail::default();
    let (control_tx, mut control_rx) = mpsc::unbounded_channel::<ControlCompletion>();
    let mut controls = HashMap::new();
    let mut close_response = None;
    // Unexpected process/runtime failures settle controls as fallbacks. Only an
    // explicit consumer stop is cancellation; keeping those cases distinct is
    // part of the cross-surface lifecycle contract.
    let mut stop_source = ResolutionSource::Fallback;
    let mut requested_stop = false;
    let mut close_status = SessionCloseStatus::ProcessLost;
    let mut close_error = Some("Claude stdout closed unexpectedly".to_string());
    let mut stdout_closed = false;
    let mut stderr_closed = false;
    // A failed result before system/init means the process never started a
    // conversation (for example an unknown --resume id). It is the session's
    // failure reason whatever happens afterwards, and on a resume or fork it
    // means the requested conversation cannot be opened here.
    let mut startup_error: Option<String> = None;

    trace(
        decoder.context().root_thread_id.as_str(),
        "process.started",
        "internal",
        None,
        "running",
        Some(&format!("pid={:?}", child.id())),
        None,
    );

    'process: loop {
        tokio::select! {
            expired = deadlines.expired() => {
                close_status = SessionCloseStatus::Failed;
                match expired {
                    Expired::Startup => {
                        close_error = Some(startup_timeout_error(
                            deadlines.timeouts().initialization,
                            &stderr_tail,
                        ));
                    }
                    // close_error already says why the process stopped reading.
                    Expired::Exit => {}
                    Expired::Handshake(Handshake::Steering) => {
                        close_error = Some("Claude ended the turn without confirming steering delivery".into());
                    }
                    Expired::Handshake(Handshake::Interrupt) => {
                        close_error = Some("Claude did not finish the interrupt handshake".into());
                        requested_stop = true;
                    }
                    Expired::Handshake(Handshake::Settings) => {
                        close_error = Some("Claude settings acknowledgement timed out; message was not sent. Session closed because applied settings are unknown.".into());
                    }
                }
                break 'process;
            }
            _ = std::future::ready(()), if ready_turn.is_some() => {
                let TurnSubmission { mut request, outcome_tx, response } = ready_turn.take().expect("ready turn branch is guarded");
                let request_turn_id = request.turn_id.to_string();
                let request_content = request.content.clone();
                request.settings = TurnSettings::default();
                // Armed before the write, so the budget covers every moment
                // the process could have read the turn.
                deadlines.turn_written();
                match begin_persistent_turn(
                    &mut stdin,
                    request,
                    outcome_tx,
                    response,
                    &mut decoder,
                    &sequenced,
                )
                .await
                {
                    Ok(turn) => {
                        let initialized_before_send = turn.input_emitted;
                        pending_turn = Some(turn);
                        trace(
                            decoder.context().root_thread_id.as_str(),
                            "message.accepted",
                            "internal",
                            Some(&request_turn_id),
                            "awaiting_provider",
                            None,
                            Some(&request_content),
                        );
                        if initialized_before_send
                            && let Some(turn) = pending_turn.as_mut()
                            && let Some(response) = turn.response.take()
                        {
                            let _ = response.send(Ok(()));
                        }
                    }
                    Err(BeginTurnError::StdinClosed(turn, error)) if !deadlines.is_initialized() => {
                        // The process stopped reading before it started a
                        // conversation, so it is exiting. Keep reading its
                        // output: its startup failure (for example an
                        // unknown resume id) is the reason this turn fails.
                        close_status = SessionCloseStatus::Failed;
                        close_error = Some(error);
                        pending_turn = Some(turn);
                        deadlines.stdin_closed();
                    }
                    Err(BeginTurnError::StdinClosed(turn, error)) => {
                        let _ = turn.outcome_tx.send(OutcomeState::Failed(error.clone()));
                        if let Some(response) = turn.response {
                            let _ = response.send(Err(error.clone()));
                        }
                        close_status = SessionCloseStatus::Failed;
                        close_error = Some(error);
                        break 'process;
                    }
                    Err(BeginTurnError::Failed(error)) => {
                        close_status = SessionCloseStatus::Failed;
                        close_error = Some(error);
                        break 'process;
                    }
                }
            }
            command = commands.recv() => match command {
                Some(SessionCommand::Send { request, outcome_tx, response }) => {
                    let request_turn_id = request.turn_id.to_string();
                    let request_content = request.content.clone();
                    if pending_turn.is_some() || pending_settings.is_some() || ready_turn.is_some() || steering.is_some() {
                        trace(
                            decoder.context().root_thread_id.as_str(),
                            "message.rejected",
                            "internal",
                            Some(&request_turn_id),
                            "pending_turn",
                            Some("Claude accepts only one active turn per session"),
                            Some(&request_content),
                        );
                        let _ = response.send(Err("Claude accepts only one active turn per session".into()));
                        continue;
                    }
                    if request.output_schema.is_some() {
                        let _ = response.send(Err("per-turn output schemas require a new Claude process".into()));
                        continue;
                    }
                    let pending = PendingSettings::new(TurnSubmission { request, outcome_tx, response }, &confirmed_settings);
                    if pending.is_complete() {
                        ready_turn = Some(pending.submission);
                        continue;
                    }
                    deadlines.arm(Handshake::Settings);
                    for request in &pending.requests {
                        let line = request.to_string();
                        trace(decoder.context().root_thread_id.as_str(), "settings.request", "harness_to_provider",
                            Some(&request_turn_id), "writing", None, Some(&line));
                        if let Err(error) = write_line(&mut stdin, &line).await {
                            let error = format!("failed to write Claude settings: {error}");
                            pending.submission.reject(error.clone());
                            close_status = SessionCloseStatus::Failed;
                            close_error = Some(error);
                            break 'process;
                        }
                    }
                    pending_settings = Some(pending);
                }
                Some(SessionCommand::Steer { turn_id, content, response }) => {
                    if content.trim().is_empty()
                        || steering.is_some()
                        || interrupt.is_some()
                        || !pending_turn.as_ref().is_some_and(|turn| turn.id == turn_id && turn.input_emitted)
                    {
                        let _ = response.send(Err("The requested turn is unavailable for steering".into()));
                        continue;
                    }
                    let id = uuid::Uuid::new_v4().to_string();
                    let mut frame = super::events::user_message(decoder.context().session_id.as_ref(), &content);
                    frame["uuid"] = serde_json::Value::String(id.clone());
                    if let Err(error) = write_line(&mut stdin, &frame.to_string()).await {
                        let _ = response.send(Err(format!("Claude steering delivery could not be confirmed: {error}")));
                        close_status = SessionCloseStatus::Failed;
                        close_error = Some(error.to_string());
                        break 'process;
                    }
                    steering = Some(PendingSteering { id, content, response });
                }
                Some(SessionCommand::Interrupt { turn_id, response }) => {
                    if pending_turn.as_ref().map(|turn| &turn.id) != Some(&turn_id)
                        || interrupt.is_some()
                        || deferred_result.is_some()
                    {
                        let _ = response.send(Ok(()));
                        continue;
                    }
                    // Until Claude echoes steering, that input can become a
                    // separate turn. A session-wide provider interrupt would
                    // risk stopping it instead of the requested turn.
                    if steering.is_some() {
                        let _ = response.send(Err("Claude is still confirming steering delivery".into()));
                        continue;
                    }
                    let request_id = uuid::Uuid::new_v4().to_string();
                    deadlines.arm(Handshake::Interrupt);
                    let frame = serde_json::json!({
                        "type": "control_request",
                        "request_id": request_id,
                        "request": {"subtype": "interrupt"},
                    });
                    if let Err(error) = write_line(&mut stdin, &frame.to_string()).await {
                        let error = format!("failed to write Claude interrupt: {error}");
                        let _ = response.send(Err(error.clone()));
                        close_status = SessionCloseStatus::Failed;
                        close_error = Some(error);
                        break 'process;
                    }
                    interrupt = Some(PendingInterrupt { request_id, response: Some(response) });
                }
                Some(SessionCommand::Close { response }) => {
                    close_response = Some(response);
                    close_status = SessionCloseStatus::Closed;
                    close_error = None;
                    stop_source = ResolutionSource::Cancelled;
                    requested_stop = true;
                    break 'process;
                }
                None => {
                    stop_source = ResolutionSource::Cancelled;
                    requested_stop = true;
                    break 'process;
                }
            },
            completion = control_rx.recv(), if !controls.is_empty() => {
                let Some(completion) = completion else { continue };
                let Some(pending_control) = controls.remove(&completion.request_id) else { continue };
                match completion.result {
                    Ok(resolution) => {
                        if emit_control_resolution(&sequenced, &pending_control, resolution.clone()).await.is_err() {
                            close_status = SessionCloseStatus::Failed;
                            close_error = Some("event sink failed while resolving Claude control".into());
                            break 'process;
                        }
                        match super::controls::encode_control_response(
                            &pending_control.request,
                            pending_control.provider_input.as_ref(),
                            &resolution,
                        ) {
                            Ok(line) => {
                                trace(
                                    decoder.context().root_thread_id.as_str(),
                                    "control.response",
                                    "harness_to_provider",
                                    pending_control
                                        .request
                                        .turn_id
                                        .as_ref()
                                        .map(|id| id.as_str()),
                                    "writing",
                                    Some(&pending_control.request.request_id.to_string()),
                                    Some(&line),
                                );
                                if let Err(error) = write_line(&mut stdin, &line).await {
                                    close_status = SessionCloseStatus::Failed;
                                    close_error = Some(format!("failed to write Claude control response: {error}"));
                                    break 'process;
                                }
                            }
                            Err(error) => {
                                close_status = SessionCloseStatus::Failed;
                                close_error = Some(error);
                                break 'process;
                            }
                        }
                    }
                    Err(error) => {
                        let resolution = vertebrae_core::session::ControlResolution {
                            request_id: pending_control.request.request_id.clone(),
                            source: ResolutionSource::Fallback,
                            decision: None,
                            message: Some(format!("Claude control request failed: {error}")),
                        };
                        if emit_control_resolution(&sequenced, &pending_control, resolution)
                            .await
                            .is_err()
                        {
                            close_error = Some(
                                "event sink failed while reporting Claude control failure".into(),
                            );
                            close_status = SessionCloseStatus::Failed;
                            break 'process;
                        }
                        close_status = SessionCloseStatus::Failed;
                        close_error = Some(format!("Claude control request failed: {error}"));
                        break 'process;
                    }
                }
            }
            message = async {
                if interrupt.as_ref().is_none_or(|stop| stop.response.is_none())
                    && deferred_result.is_some()
                {
                    deferred_result.take()
                } else {
                    output.recv().await
                }
            } => match message {
                Some(ProcessOutput::Stdout(line)) => {
                    trace(
                        decoder.context().root_thread_id.as_str(),
                        "stdout",
                        "provider_to_harness",
                        decoder.context().turn_id.as_ref().map(|id| id.as_str()),
                        "running",
                        None,
                        Some(&line),
                    );
                    let record = serde_json::from_str::<serde_json::Value>(&line).ok();
                    if let Some(record) = &record {
                        let reply = &record["response"];
                        if record["type"] == "control_response"
                            && let Some(stop) = interrupt.as_mut()
                            && reply["request_id"].as_str() == Some(&stop.request_id)
                        {
                            if let Some(response) = stop.response.take() {
                                if reply["subtype"] == "success" {
                                    let _ = response.send(Ok(()));
                                } else {
                                    let reason = reply["error"].as_str().unwrap_or("no reason given");
                                    let _ = response.send(Err(format!("Claude rejected interrupt: {reason}")));
                                    interrupt = None;
                                    deadlines.disarm(Handshake::Interrupt);
                                }
                            }
                            continue;
                        }
                        // A result can race the acknowledgement. Keep the
                        // turn active until the provider has consumed Stop.
                        if interrupt.as_ref().is_some_and(|stop| stop.response.is_some())
                            && record["type"] == "result"
                            && ["parent_tool_use_id", "agent_id", "agentId"]
                                .iter().all(|key| record[key].is_null())
                        {
                            deferred_result = Some(ProcessOutput::Stdout(line));
                            continue;
                        }
                        if let Some(pending) = pending_settings.as_mut()
                            && pending.resolve(record, &mut confirmed_settings)
                        {
                            decoder.context_mut().requested_speed_tier = confirmed_settings.speed_tier;
                            if pending.is_complete() {
                                ready_turn = pending_settings.take().expect("settings response has an owner").finish();
                                deadlines.disarm(Handshake::Settings);
                            }
                            continue;
                        }
                    }
                    if steering.as_ref().is_some_and(|steer| {
                        record.as_ref().is_some_and(|record|
                            record["type"] == "user" && record["uuid"].as_str() == Some(&steer.id))
                    }) && let Some(steer) = steering.take() {
                        deadlines.disarm(Handshake::Steering);
                        let turn_id = match accept_steering(&steer, &mut pending_turn, &mut decoder, &sequenced).await {
                            Ok(turn_id) => turn_id,
                            Err(error) => {
                                let _ = steer.response.send(Err(error.to_string()));
                                close_status = SessionCloseStatus::Failed;
                                close_error = Some(error.to_string());
                                break 'process;
                            }
                        };
                        let _ = steer.response.send(Ok(turn_id));
                        continue;
                    }
                    match decoder.decode_line(&line) {
                            Ok(drafts) => {
                        let mut saw_root_declaration = false;
                        for mut draft in drafts {
                            saw_root_declaration |= matches!(&draft.payload, HarnessEventPayloadV1::ThreadDeclared(declaration) if declaration.kind == ThreadKind::Root);
                            let interrupted = draft.stream_id == stream_id
                                && matches!(draft.payload, HarnessEventPayloadV1::TurnFinished(_))
                                && interrupt.take().is_some();
                            if interrupted {
                                deadlines.disarm(Handshake::Interrupt);
                            }
                            if interrupted
                                && let HarnessEventPayloadV1::TurnFinished(outcome) = &mut draft.payload
                                && outcome.status == CompletionStatus::Failed
                            {
                                outcome.status = CompletionStatus::Interrupted;
                                outcome.error = None;
                                outcome.result_text = None;
                                if let Err(error) = settle_pending_controls(
                                    &sequenced, &mut controls, ResolutionSource::Interrupted, "Claude turn interrupted",
                                ).await {
                                    close_status = SessionCloseStatus::Failed;
                                    close_error = Some(error.to_string());
                                    break 'process;
                                }
                            }
                            let terminal = match &draft.payload {
                                HarnessEventPayloadV1::TurnFinished(outcome)
                                    if draft.stream_id == stream_id =>
                                {
                                    Some((draft.correlation.turn_id.clone(), outcome.clone()))
                                }
                                _ => None,
                            };
                            let is_root_terminal = terminal.is_some();
                            let terminal_matches_pending = terminal.as_ref().is_some_and(
                                |(turn_id, _)| {
                                    pending_turn.as_ref().is_some_and(|pending| {
                                        turn_id.as_ref() == Some(&pending.id)
                                    })
                                },
                            );
                            let provider_input = provider_control_input(&mut decoder, &draft);
                            if let Err(error) = dispatch_provider_draft(&sequenced, control_sink.clone(), &control_tx, &mut controls, draft, provider_input).await {
                                if terminal_matches_pending
                                    && let Some(mut turn) = pending_turn.take()
                                {
                                    let sink_error = event_sink_message(&error);
                                    if let Some(response) = turn.response.take() {
                                        let _ = response.send(Err(sink_error.clone()));
                                    }
                                    let _ = turn.outcome_tx.send(OutcomeState::EventSinkFailed(
                                        sink_error,
                                    ));
                                    decoder.context_mut().turn_id = None;
                                }
                                close_status = SessionCloseStatus::Failed;
                                close_error = Some(error.to_string());
                                break 'process;
                            }
                            if !deadlines.is_initialized()
                                && let Some((_, outcome)) = &terminal
                                && outcome.status == CompletionStatus::Failed
                            {
                                let error = outcome.error.clone().unwrap_or_else(|| {
                                    "Claude session failed before initialization".into()
                                });
                                close_status = SessionCloseStatus::Failed;
                                close_error = Some(error.clone());
                                startup_error = Some(error);
                            }
                            if saw_root_declaration {
                                deadlines.initialized();
                                if let Some(turn) = pending_turn.as_mut()
                                    && !turn.input_emitted
                                    && let Err(error) = emit_pending_turn_input(turn, &decoder, &sequenced).await
                                {
                                    close_status = SessionCloseStatus::Failed;
                                    close_error = Some(error);
                                    break 'process;
                                }
                                if let Some(turn) = pending_turn.as_mut()
                                    && turn.input_emitted
                                    && let Some(response) = turn.response.take()
                                {
                                    let _ = response.send(Ok(()));
                                }
                            }
                            if terminal_matches_pending
                                && let Some((_, outcome)) = terminal
                                && let Some(mut turn) = pending_turn.take()
                            {
                                let settled_turn_id = turn.id.to_string();
                                trace(
                                    decoder.context().root_thread_id.as_str(),
                                    "turn.terminal",
                                    "provider_to_harness",
                                    Some(turn.id.as_str()),
                                    "settling",
                                    Some(&format!("status={:?}", outcome.status)),
                                    None,
                                );
                                if let Some(response) = turn.response.take() {
                                    let _ = response.send(Ok(()));
                                }
                                // Unechoed steering must now arrive as a
                                // follow-up. Armed before the turn settles, so
                                // the budget covers every moment after it ends.
                                if steering.is_some() {
                                    deadlines.arm(Handshake::Steering);
                                }
                                let _ = settle_turn(
                                    &sequenced,
                                    turn,
                                    outcome,
                                    None,
                                )
                                .await;
                                decoder.context_mut().turn_id = None;
                                trace(
                                    decoder.context().root_thread_id.as_str(),
                                    "turn.settled",
                                    "internal",
                                    Some(settled_turn_id.as_str()),
                                    "idle",
                                    None,
                                    None,
                                );
                                if let Err(error) = settle_pending_controls(
                                    &sequenced,
                                    &mut controls,
                                    ResolutionSource::Cancelled,
                                    "Claude turn ended",
                                )
                                .await
                                {
                                    close_status = SessionCloseStatus::Failed;
                                    close_error = Some(format!(
                                        "event sink failed while settling Claude controls: {error}"
                                    ));
                                    break 'process;
                                }
                            }
                            if is_root_terminal
                                && pending_turn.is_none()
                                && let Some(settled_turn_id) = decoder.context_mut().turn_id.take()
                            {
                                trace(
                                    decoder.context().root_thread_id.as_str(),
                                    "turn.terminal",
                                    "provider_to_harness",
                                    Some(settled_turn_id.as_str()),
                                    "settling",
                                    Some("background continuation"),
                                    None,
                                );
                                if let Err(error) = settle_pending_controls(
                                    &sequenced,
                                    &mut controls,
                                    ResolutionSource::Cancelled,
                                    "Claude turn ended",
                                )
                                .await
                                {
                                    close_status = SessionCloseStatus::Failed;
                                    close_error = Some(format!(
                                        "event sink failed while settling Claude controls: {error}"
                                    ));
                                    break 'process;
                                }
                                trace(
                                    decoder.context().root_thread_id.as_str(),
                                    "turn.settled",
                                    "internal",
                                    Some(settled_turn_id.as_str()),
                                    "idle",
                                    None,
                                    None,
                                );
                            }
                        }
                    }
                    Err(error) => {
                        let correlation = canonical_diagnostic_correlation(
                            decoder.context(),
                            decoder.root_declared(),
                        );
                        if emit_diagnostic(&sequenced, stream_id.clone(), correlation, error.to_string(), "claude_malformed_record", true).await.is_err() {
                            close_error = Some("event sink failed while reporting malformed Claude output".into());
                        } else {
                            close_error = Some(error.to_string());
                        }
                        close_status = SessionCloseStatus::Failed;
                        break 'process;
                    }
                    }
                },
                Some(ProcessOutput::Stderr(line)) => {
                    stderr_tail.push(&line);
                    trace(
                        decoder.context().root_thread_id.as_str(),
                        "stderr",
                        "provider_to_harness",
                        decoder.context().turn_id.as_ref().map(|id| id.as_str()),
                        "running",
                        None,
                        Some(&line),
                    );
                    if emit_diagnostic(&sequenced, stream_id.clone(), canonical_diagnostic_correlation(decoder.context(), decoder.root_declared()), line, "claude_stderr", false).await.is_err() {
                        close_status = SessionCloseStatus::Failed;
                        close_error = Some("event sink failed while reporting Claude stderr".into());
                        break 'process;
                    }
                }
                Some(ProcessOutput::ReadError(error)) => {
                    trace(
                        decoder.context().root_thread_id.as_str(),
                        "process.read_error",
                        "provider_to_harness",
                        decoder.context().turn_id.as_ref().map(|id| id.as_str()),
                        "failed",
                        Some(&error),
                        None,
                    );
                    close_status = SessionCloseStatus::Failed;
                    close_error = Some(error);
                    break 'process;
                }
                Some(ProcessOutput::StdoutClosed) => {
                    trace(
                        decoder.context().root_thread_id.as_str(),
                        "stdout.closed",
                        "provider_to_harness",
                        decoder.context().turn_id.as_ref().map(|id| id.as_str()),
                        "closed",
                        None,
                        None,
                    );
                    stdout_closed = true;
                    if stderr_closed {
                        break 'process;
                    }
                }
                Some(ProcessOutput::StderrClosed) => {
                    trace(
                        decoder.context().root_thread_id.as_str(),
                        "stderr.closed",
                        "provider_to_harness",
                        decoder.context().turn_id.as_ref().map(|id| id.as_str()),
                        "closed",
                        None,
                        None,
                    );
                    stderr_closed = true;
                    if stdout_closed {
                        break 'process;
                    }
                }
                None => break 'process,
            }
        }
    }

    if let Some(response) = interrupt.and_then(|stop| stop.response) {
        let _ = response.send(Err(close_error
            .clone()
            .unwrap_or_else(|| "Claude session closed during interrupt".into())));
    }
    if let Some(steer) = steering.take() {
        let message = close_error
            .clone()
            .unwrap_or_else(|| "Claude stopped before confirming steering delivery".into());
        let _ = steer.response.send(Err(message));
    }

    let unsent_error = close_error
        .clone()
        .unwrap_or_else(|| "Claude session closed; message was not sent".into());
    if let Some(pending) = pending_settings.take() {
        pending.submission.reject(unsent_error.clone());
    }
    if let Some(submission) = ready_turn.take() {
        submission.reject(unsent_error);
    }

    // Record a missing resumed conversation before answering any pending
    // command, so callers see the provider reason rather than a broken pipe.
    if resuming && let Some(error) = &startup_error {
        let _ = close_tx.send(OutcomeState::SessionNotFound(error.clone()));
    }
    for draft in decoder.unresolved_diagnostics() {
        if sequenced.emit(draft).await.is_err() {
            close_status = SessionCloseStatus::Failed;
            close_error = Some("event sink failed while reporting unresolved Claude agents".into());
        }
    }
    if let Err(error) = settle_pending_controls(
        &sequenced,
        &mut controls,
        stop_source,
        "Claude session ended",
    )
    .await
    {
        close_status = SessionCloseStatus::Failed;
        close_error = Some(format!(
            "event sink failed while settling Claude controls: {error}"
        ));
    }
    if let Some(mut turn) = pending_turn.take() {
        let was_initialized = deadlines.is_initialized();
        if was_initialized
            && !turn.input_emitted
            && let Err(error) = emit_pending_turn_input(&mut turn, &decoder, &sequenced).await
        {
            close_status = SessionCloseStatus::Failed;
            close_error = Some(error);
        }
        if let Some(response) = turn.response.take() {
            let error = close_error
                .clone()
                .unwrap_or_else(|| "Claude session ended before canonical initialization".into());
            let _ = response.send(if was_initialized && turn.input_emitted {
                Ok(())
            } else {
                Err(error)
            });
        }
        let error = close_error
            .clone()
            .unwrap_or_else(|| "Claude session closed during active turn".into());
        let outcome = TurnOutcome {
            status: if stop_source == ResolutionSource::Cancelled {
                CompletionStatus::Cancelled
            } else {
                CompletionStatus::Failed
            },
            result_text: None,
            structured_output: None,
            usage: None,
            metrics: vertebrae_core::session::OutcomeMetrics::default(),
            error: (stop_source != ResolutionSource::Cancelled).then_some(error),
        };
        let context = decoder.context().clone();
        let terminal_event = Some((
            stream_id.clone(),
            correlation(
                context.session_id,
                &context.root_thread_id,
                Some(turn.id.clone()),
                None,
            ),
        ));
        if let Err(error) = settle_turn(&sequenced, turn, outcome, terminal_event).await {
            close_status = SessionCloseStatus::Failed;
            close_error = Some(error.to_string());
        }
    }
    let (status, forced) = if requested_stop {
        (reap(&mut child, timeouts.cleanup).await, true)
    } else {
        wait_then_reap(&mut child, timeouts.cleanup).await
    };
    if !forced
        && let Some(status) = status
        && !status.success()
    {
        close_status = SessionCloseStatus::Failed;
        close_error = Some(format!("Claude exited with status {status}"));
    }
    if let Some(error) = &startup_error {
        close_status = SessionCloseStatus::Failed;
        close_error = Some(error.clone());
    }
    let outcome = SessionCloseOutcome {
        status: close_status,
        error: close_error,
    };
    let context = decoder.context();
    let _ = emit_runtime_event(
        &sequenced,
        stream_id,
        canonical_diagnostic_correlation(context, decoder.root_declared()),
        HarnessEventPayloadV1::SessionClosed(outcome.clone()),
    )
    .await;
    trace(
        decoder.context().root_thread_id.as_str(),
        "process.closed",
        "internal",
        None,
        "closed",
        Some(&format!(
            "status={:?}; error={:?}",
            outcome.status, outcome.error
        )),
        None,
    );
    if !(resuming && startup_error.is_some()) {
        let _ = close_tx.send(OutcomeState::Ready(outcome.clone()));
    }
    if let Some(response) = close_response {
        let _ = response.send(Ok(outcome));
    }
}

fn startup_timeout_error(budget: std::time::Duration, stderr: &StderrTail) -> String {
    let waited = format!(
        "Claude session initialization timed out after {} ms waiting for system/init",
        budget.as_millis()
    );
    match stderr.describe() {
        Some(recent) => format!("{waited}; recent stderr: {recent}"),
        None => format!("{waited}; Claude wrote nothing to stderr"),
    }
}

async fn settle_turn(
    sink: &SequencedEventSink,
    turn: PendingTurn,
    outcome: TurnOutcome,
    terminal_event: Option<(StreamId, EventCorrelation)>,
) -> Result<(), HarnessError> {
    if let Some((stream_id, correlation)) = terminal_event
        && let Err(error) = emit_runtime_event(
            sink,
            stream_id,
            correlation,
            HarnessEventPayloadV1::TurnFinished(outcome.clone()),
        )
        .await
    {
        let sink_error = event_sink_message(&error);
        let _ = turn
            .outcome_tx
            .send(OutcomeState::EventSinkFailed(sink_error));
        return Err(error);
    }

    let _ = turn.outcome_tx.send(OutcomeState::Ready(outcome));
    Ok(())
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn event_sink_message(error: &HarnessError) -> String {
    match error {
        HarnessError::EventSink(message) => message.clone(),
        error => error.to_string(),
    }
}

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(super) async fn begin_persistent_turn(
    stdin: &mut ChildStdin,
    request: vertebrae_core::session::SendTurnRequest,
    outcome_tx: watch::Sender<OutcomeState<TurnOutcome>>,
    response: oneshot::Sender<Result<(), String>>,
    decoder: &mut ClaudeStreamDecoder,
    sink: &SequencedEventSink,
) -> Result<PendingTurn, BeginTurnError> {
    if request.output_schema.is_some() {
        let error = "per-turn output schemas require a new Claude process".to_string();
        let _ = response.send(Err(error.clone()));
        return Err(BeginTurnError::Failed(error));
    }
    decoder.clear_pending_background_turn();
    let context = decoder.context().clone();
    let request_turn_id = request.turn_id.to_string();
    let line = encode_user_message(context.session_id.as_ref(), &request.content);
    trace(
        context.root_thread_id.as_str(),
        "stdin",
        "harness_to_provider",
        Some(&request_turn_id),
        "writing",
        None,
        Some(&line),
    );
    let written = write_line(stdin, &line).await;
    if let Err(error) = written {
        trace(
            context.root_thread_id.as_str(),
            "stdin.write_failed",
            "harness_to_provider",
            Some(&request_turn_id),
            "failed",
            Some(&error.to_string()),
            None,
        );
        let turn = PendingTurn {
            id: request.turn_id,
            content: request.content,
            input_emitted: false,
            response: Some(response),
            outcome_tx,
        };
        return Err(BeginTurnError::StdinClosed(
            turn,
            format!("failed to write Claude stdin: {error}"),
        ));
    }
    decoder.context_mut().turn_id = Some(request.turn_id.clone());
    let mut pending = PendingTurn {
        id: request.turn_id,
        content: request.content,
        input_emitted: false,
        response: Some(response),
        outcome_tx,
    };
    if decoder.root_declared()
        && let Err(error) = emit_pending_turn_input(&mut pending, decoder, sink).await
    {
        let _ = pending.outcome_tx.send(OutcomeState::Failed(error.clone()));
        if let Some(response) = pending.response.take() {
            let _ = response.send(Err(error.clone()));
        }
        return Err(BeginTurnError::Failed(error));
    }
    Ok(pending)
}

/// Why a turn could not be handed to the Claude process.
pub(super) enum BeginTurnError {
    /// Writing the prompt failed; the turn is returned unanswered so the
    /// caller decides how it settles.
    StdinClosed(PendingTurn, String),
    /// The turn was rejected and already answered.
    Failed(String),
}

struct PendingInterrupt {
    request_id: String,
    // None means Claude acknowledged the interrupt. The active turn still
    // owns the stream until its result arrives.
    response: Option<oneshot::Sender<Result<(), String>>>,
}

struct PendingSteering {
    id: String,
    content: String,
    response: oneshot::Sender<Result<TurnId, String>>,
}

async fn accept_steering(
    steer: &PendingSteering,
    pending_turn: &mut Option<PendingTurn>,
    decoder: &mut ClaudeStreamDecoder,
    sink: &SequencedEventSink,
) -> Result<TurnId, HarnessError> {
    let context = decoder.context().clone();
    let active_turn = pending_turn
        .as_ref()
        .map(|turn| turn.id.clone())
        .or(context.turn_id);
    let is_follow_up = active_turn.is_none();
    let turn_id = active_turn.unwrap_or_else(|| TurnId::new(&steer.id));
    let mut correlation = correlation(
        context.session_id,
        &context.root_thread_id,
        Some(turn_id.clone()),
        None,
    );
    correlation.provider_resume_id = context.provider_resume_id;
    if is_follow_up {
        decoder.clear_pending_background_turn();
        decoder.context_mut().turn_id = Some(turn_id.clone());
        emit_runtime_event(
            sink,
            context.root_stream_id.clone(),
            correlation.clone(),
            HarnessEventPayloadV1::TurnStarted(TurnStarted {
                input_summary: super::events::summary(&steer.content),
            }),
        )
        .await?;
        *pending_turn = Some(PendingTurn {
            id: turn_id.clone(),
            content: steer.content.clone(),
            input_emitted: true,
            response: None,
            outcome_tx: watch::channel(OutcomeState::Pending).0,
        });
    }
    correlation.item_id = Some(vertebrae_core::session::ItemId::new(format!(
        "steer:{}",
        steer.id
    )));
    emit_runtime_event(
        sink,
        context.root_stream_id,
        correlation,
        HarnessEventPayloadV1::TurnInput(TurnInput {
            thread_id: context.root_thread_id,
            run_id: None,
            content: steer.content.clone(),
            provenance: TurnInputProvenance::Human,
        }),
    )
    .await?;
    Ok(turn_id)
}

pub(super) async fn emit_pending_turn_input(
    turn: &mut PendingTurn,
    decoder: &ClaudeStreamDecoder,
    sink: &SequencedEventSink,
) -> Result<(), String> {
    if turn.input_emitted {
        return Ok(());
    }
    let context = decoder.context().clone();
    let mut event_correlation = correlation(
        context.session_id,
        &context.root_thread_id,
        Some(turn.id.clone()),
        None,
    );
    event_correlation.provider_resume_id = context.provider_resume_id;
    if emit_runtime_event(
        sink,
        context.root_stream_id.clone(),
        event_correlation.clone(),
        HarnessEventPayloadV1::TurnStarted(TurnStarted {
            input_summary: super::events::summary(&turn.content),
        }),
    )
    .await
    .is_err()
        || emit_runtime_event(
            sink,
            context.root_stream_id,
            event_correlation,
            HarnessEventPayloadV1::TurnInput(TurnInput {
                thread_id: context.root_thread_id,
                run_id: None,
                content: turn.content.clone(),
                provenance: TurnInputProvenance::Human,
            }),
        )
        .await
        .is_err()
    {
        return Err("event sink failed while starting Claude turn".into());
    }
    turn.input_emitted = true;
    Ok(())
}
