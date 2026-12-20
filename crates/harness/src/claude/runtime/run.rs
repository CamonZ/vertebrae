use std::{process::ExitStatus, sync::Arc, time::Duration};

use crate::runtime::{EventSequencer, SequencedEventSink};
use tokio::{
    process::ChildStdin,
    sync::{mpsc, watch},
};
use vertebrae_core::session::{
    CompletionStatus, ControlSink, EventSink, HarnessEventPayloadV1, OutcomeMetrics,
    ResolutionSource, RunId, RunOutcome, StreamId, TurnInput, TurnInputProvenance,
};

use crate::claude::{ClaudeDecodeContext, ClaudeRootLocatorResolver, ClaudeStreamDecoder};

use super::{
    OutcomeState,
    controls::{ControlCompletion, Controls, dispatch_provider_draft},
    events::{canonical_diagnostic_correlation, emit_run_input, emit_stderr, malformed_record},
    process::{ProcessOutput, reap, spawn_output_readers},
};

pub(super) struct OneShotProcess {
    pub(super) child: crate::runtime::process::ProcessGuard,
    pub(super) stdin: ChildStdin,
    pub(super) stdout: tokio::process::ChildStdout,
    pub(super) stderr: tokio::process::ChildStderr,
    pub(super) cancel_rx: mpsc::UnboundedReceiver<()>,
    pub(super) outcome_tx: watch::Sender<OutcomeState<RunOutcome>>,
    pub(super) run_id: RunId,
    pub(super) context: ClaudeDecodeContext,
    pub(super) prompt: String,
    pub(super) event_sink: Arc<dyn EventSink>,
    pub(super) control_sink: Arc<dyn ControlSink>,
    pub(super) cleanup_timeout: Duration,
    pub(super) terminal_exit_timeout: Duration,
    pub(super) root_locator_resolver: Option<Arc<dyn ClaudeRootLocatorResolver>>,
}

struct RunLoopState {
    stream_id: StreamId,
    run_id: RunId,
    sequenced: SequencedEventSink,
    decoder: ClaudeStreamDecoder,
    controls: Controls,
    input: Option<String>,
    terminal: Option<RunOutcome>,
    failure: Option<String>,
    cancelled: bool,
    stdout_closed: bool,
    stderr_closed: bool,
}

impl OneShotProcess {
    pub(super) async fn run(mut self) {
        let mut output = spawn_output_readers(self.stdout, self.stderr);
        let sequenced =
            SequencedEventSink::new(Arc::new(EventSequencer::default()), self.event_sink);
        let decoder = ClaudeStreamDecoder::with_root_locator_resolver(
            self.context,
            self.root_locator_resolver,
        );
        let mut state = RunLoopState {
            stream_id: decoder.context().root_stream_id.clone(),
            run_id: self.run_id,
            sequenced,
            decoder,
            controls: Controls::new("Claude", self.control_sink),
            input: Some(self.prompt),
            terminal: None,
            failure: None,
            cancelled: false,
            stdout_closed: false,
            stderr_closed: false,
        };

        drive_one_shot(
            &mut state,
            &mut self.stdin,
            &mut self.cancel_rx,
            &mut output,
        )
        .await;
        settle_one_shot(&mut state).await;

        let root_declared = state.decoder.root_declared();
        let context = state.decoder.context().clone();
        let exit = wait_for_exit(
            &mut self.child.inner,
            &mut output,
            &state.sequenced,
            (&context, root_declared),
            (
                state.terminal.is_some(),
                self.terminal_exit_timeout,
                self.cleanup_timeout,
                &mut state.failure,
            ),
        )
        .await;
        if state.terminal.is_some() {
            drain_stderr(
                &mut output,
                &state.sequenced,
                (&context, root_declared),
                self.terminal_exit_timeout,
                &mut state.failure,
            )
            .await;
        }

        emit_fallback_input(&mut state, &context, root_declared).await;
        finish_one_shot(state, &context, root_declared, exit, self.outcome_tx).await;
    }
}

async fn settle_one_shot(state: &mut RunLoopState) {
    for draft in state.decoder.unresolved_diagnostics() {
        if state.sequenced.emit(draft).await.is_err() {
            state.failure =
                Some("event sink failed while reporting unresolved Claude agents".into());
        }
    }
    let source = if state.cancelled {
        ResolutionSource::Cancelled
    } else {
        ResolutionSource::Fallback
    };
    if let Err(error) = state
        .controls
        .settle(&state.sequenced, source, "Claude run ended")
        .await
    {
        state.failure = Some(format!(
            "event sink failed while settling Claude controls: {error}"
        ));
    }
}

async fn finish_one_shot(
    state: RunLoopState,
    context: &ClaudeDecodeContext,
    root_declared: bool,
    (status, forced): (Option<ExitStatus>, bool),
    outcome_tx: watch::Sender<OutcomeState<RunOutcome>>,
) {
    let outcome = build_run_outcome(
        state.cancelled,
        state.failure,
        state.terminal,
        status,
        forced,
    );
    let correlation = canonical_diagnostic_correlation(context, root_declared);
    let sent = state
        .sequenced
        .emit_snapshot(
            state.stream_id,
            correlation,
            HarnessEventPayloadV1::RunFinished(outcome.clone()),
        )
        .await;
    let final_state = match sent {
        Ok(()) => OutcomeState::Ready(outcome),
        Err(_) => OutcomeState::Failed(vertebrae_core::session::HarnessError::EventSink(
            "event sink failed while finishing Claude run".into(),
        )),
    };
    let _ = outcome_tx.send(final_state);
}

async fn drive_one_shot(
    state: &mut RunLoopState,
    stdin: &mut ChildStdin,
    cancel_rx: &mut mpsc::UnboundedReceiver<()>,
    output: &mut mpsc::Receiver<ProcessOutput>,
) {
    loop {
        tokio::select! {
            cancel = cancel_rx.recv() => {
                if cancel.is_some() {
                    state.cancelled = true;
                }
                break;
            }
            Some(completion) = state.controls.next(), if !state.controls.is_empty() => {
                if let Err(error) = answer_control(completion, &state.sequenced, stdin).await {
                    state.failure = Some(error);
                    break;
                }
            }
            message = output.recv() => {
                if !handle_process_output(state, message).await {
                    break;
                }
            }
        }
    }
}

async fn handle_process_output(state: &mut RunLoopState, message: Option<ProcessOutput>) -> bool {
    match message {
        Some(ProcessOutput::Stdout(line)) => handle_stdout_line(state, &line).await,
        Some(ProcessOutput::Stderr(line)) => {
            if let Err(error) = emit_stderr(
                &state.sequenced,
                state.decoder.context(),
                state.decoder.root_declared(),
                line,
            )
            .await
            {
                state.failure = Some(error);
                return false;
            }
            true
        }
        Some(ProcessOutput::ReadError(error)) => {
            state.failure = Some(error);
            false
        }
        Some(ProcessOutput::StdoutClosed) => {
            state.stdout_closed = true;
            !state.stderr_closed
        }
        Some(ProcessOutput::StderrClosed) => {
            state.stderr_closed = true;
            !state.stdout_closed
        }
        None => false,
    }
}

async fn handle_stdout_line(state: &mut RunLoopState, line: &str) -> bool {
    let drafts = match state.decoder.decode_line(line) {
        Ok(drafts) => drafts,
        Err(error) => {
            state.failure =
                Some(malformed_record(&state.sequenced, &state.decoder, error.to_string()).await);
            return false;
        }
    };

    for draft in drafts {
        let lifecycle_correlation = draft.correlation.clone();
        let lifecycle_thread = lifecycle_correlation.thread_id.clone();
        let root_declaration = matches!(
            &draft.payload,
            HarnessEventPayloadV1::ThreadDeclared(declaration)
                if declaration.kind == vertebrae_core::session::ThreadKind::Root
        );
        if let HarnessEventPayloadV1::RunFinished(outcome) = &draft.payload {
            state.terminal = Some(outcome.clone());
            break;
        }
        if let Err(error) = dispatch_provider_draft(
            &state.sequenced,
            &mut state.controls,
            draft,
            &mut state.decoder,
        )
        .await
        {
            state.failure = Some(error.to_string());
            return false;
        }
        if root_declaration
            && let Some(prompt) = state.input.take()
            && let Some(thread_id) = lifecycle_thread
            && emit_run_input(
                &state.sequenced,
                state.stream_id.clone(),
                lifecycle_correlation,
                TurnInput {
                    thread_id,
                    run_id: Some(state.run_id.clone()),
                    content: prompt,
                    provenance: TurnInputProvenance::Human,
                },
            )
            .await
            .is_err()
        {
            state.failure = Some("event sink failed while starting Claude run".into());
            return false;
        }
    }
    state.terminal.is_none()
}

async fn wait_for_exit(
    child: &mut tokio::process::Child,
    output: &mut mpsc::Receiver<ProcessOutput>,
    sequenced: &SequencedEventSink,
    (context, root_declared): (&ClaudeDecodeContext, bool),
    (has_terminal, terminal_exit_timeout, cleanup_timeout, failure): (
        bool,
        Duration,
        Duration,
        &mut Option<String>,
    ),
) -> (Option<ExitStatus>, bool) {
    if !has_terminal {
        return (reap(child, cleanup_timeout).await, true);
    }

    let deadline = tokio::time::sleep(terminal_exit_timeout);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            result = child.wait() => return (result.ok(), false),
            message = output.recv() => match message {
                Some(ProcessOutput::Stderr(line)) => {
                    if let Err(error) = emit_stderr(sequenced, context, root_declared, line).await {
                        *failure = Some(error);
                    }
                }
                Some(ProcessOutput::ReadError(error)) => *failure = Some(error),
                Some(ProcessOutput::Stdout(_) | ProcessOutput::StdoutClosed | ProcessOutput::StderrClosed) | None => {}
            },
            () = &mut deadline => return (reap(child, cleanup_timeout).await, true),
        }
    }
}

async fn drain_stderr(
    output: &mut mpsc::Receiver<ProcessOutput>,
    sequenced: &SequencedEventSink,
    (context, root_declared): (&ClaudeDecodeContext, bool),
    timeout: Duration,
    failure: &mut Option<String>,
) {
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            message = output.recv() => match message {
                Some(ProcessOutput::Stderr(line)) => {
                    if let Err(error) = emit_stderr(sequenced, context, root_declared, line).await {
                        *failure = Some(error);
                        break;
                    }
                }
                Some(ProcessOutput::ReadError(error)) => *failure = Some(error),
                Some(ProcessOutput::Stdout(_) | ProcessOutput::StdoutClosed | ProcessOutput::StderrClosed) => {}
                None => break,
            },
            () = &mut deadline => break,
        }
    }
}

async fn emit_fallback_input(
    state: &mut RunLoopState,
    context: &ClaudeDecodeContext,
    root_declared: bool,
) {
    if !root_declared {
        return;
    }
    let Some(prompt) = state.input.take() else {
        return;
    };
    let fallback_thread = context.root_thread_id.clone();
    let correlation = super::events::correlation(
        context.session_id.clone(),
        &fallback_thread,
        None,
        Some(state.run_id.clone()),
    );
    if emit_run_input(
        &state.sequenced,
        state.stream_id.clone(),
        correlation,
        TurnInput {
            thread_id: fallback_thread,
            run_id: Some(state.run_id.clone()),
            content: prompt,
            provenance: TurnInputProvenance::Human,
        },
    )
    .await
    .is_err()
    {
        state.failure = Some("event sink failed while starting Claude run".into());
    }
}

fn build_run_outcome(
    cancelled: bool,
    failure: Option<String>,
    terminal: Option<RunOutcome>,
    status: Option<ExitStatus>,
    forced: bool,
) -> RunOutcome {
    let mut outcome = if cancelled {
        simple_outcome(CompletionStatus::Cancelled, None)
    } else if let Some(error) = failure {
        simple_outcome(CompletionStatus::Failed, Some(error))
    } else if let Some(outcome) = terminal {
        outcome
    } else if status.is_some_and(|status| status.success()) {
        simple_outcome(CompletionStatus::Completed, None)
    } else {
        let error = status
            .map(|status| format!("Claude exited with status {status} without a result record"))
            .unwrap_or_else(|| "Claude exited without a result record".into());
        simple_outcome(CompletionStatus::Failed, Some(error))
    };

    if !forced
        && matches!(outcome.status, CompletionStatus::Completed)
        && let Some(status) = status
        && !status.success()
    {
        outcome.status = CompletionStatus::Failed;
        outcome.error = Some(format!("Claude exited with status {status}"));
    }
    outcome
}

fn simple_outcome(status: CompletionStatus, error: Option<String>) -> RunOutcome {
    RunOutcome {
        status,
        result_text: None,
        structured_output: None,
        usage: None,
        metrics: OutcomeMetrics::default(),
        error,
    }
}

async fn answer_control(
    completion: ControlCompletion,
    sink: &SequencedEventSink,
    stdin: &mut ChildStdin,
) -> Result<(), String> {
    let (pending, resolution) = completion.publish(sink, "Claude").await?;
    let line = super::controls::encode_control_response(
        &pending.request,
        pending.meta.input.as_ref(),
        &resolution,
    )?;
    super::events::write_line(stdin, &line)
        .await
        .map_err(|error| format!("failed to write Claude control response: {error}"))
}
