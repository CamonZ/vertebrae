use std::sync::Arc;

use crate::runtime::{EventSequencer, SequencedEventSink};
use tokio::{
    process::ChildStdin,
    sync::{mpsc, watch},
};
use vertebrae_core::session::{
    CompletionStatus, ControlSink, EventSink, HarnessEventPayloadV1, ResolutionSource, RunOutcome,
};

use crate::claude::{ClaudeDecodeContext, ClaudeRootLocatorResolver, ClaudeStreamDecoder};

use super::{
    OutcomeState,
    controls::{ControlCompletion, Controls, dispatch_provider_draft},
    events::{canonical_diagnostic_correlation, emit_run_input, emit_stderr, malformed_record},
    process::{ProcessOutput, reap, spawn_output_readers},
};

#[allow(clippy::too_many_arguments)]
#[expect(
    clippy::cognitive_complexity,
    clippy::expect_used,
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(super) async fn run_one_shot_process_v2(
    mut child: crate::runtime::process::ProcessGuard,
    mut stdin: ChildStdin,
    stdout: tokio::process::ChildStdout,
    stderr: tokio::process::ChildStderr,
    mut cancel_rx: mpsc::UnboundedReceiver<()>,
    outcome_tx: watch::Sender<OutcomeState<RunOutcome>>,
    context: ClaudeDecodeContext,
    prompt: String,
    event_sink: Arc<dyn EventSink>,
    control_sink: Arc<dyn ControlSink>,
    cleanup_timeout: std::time::Duration,
    terminal_exit_timeout: std::time::Duration,
    root_locator_resolver: Option<Arc<dyn ClaudeRootLocatorResolver>>,
) {
    let stream_id = context.root_stream_id.clone();
    let run_id = context.run_id.clone().expect("one-shot context has run id");
    let sequenced = SequencedEventSink::new(Arc::new(EventSequencer::default()), event_sink);
    let mut decoder =
        ClaudeStreamDecoder::with_root_locator_resolver(context, root_locator_resolver);
    let mut output = spawn_output_readers(stdout, stderr);
    let mut controls = Controls::new("Claude", control_sink);
    let mut input = Some(prompt);
    let mut terminal: Option<RunOutcome> = None;
    let mut failure: Option<String> = None;
    let mut cancelled = false;
    let mut stdout_closed = false;
    let mut stderr_closed = false;

    'process: loop {
        tokio::select! {
            cancel = cancel_rx.recv() => {
                if cancel.is_some() { cancelled = true; }
                break 'process;
            }
            Some(completion) = controls.next(), if !controls.is_empty() => {
                if let Err(error) = answer_control(completion, &sequenced, &mut stdin).await {
                    failure = Some(error);
                    break 'process;
                }
            }
            message = output.recv() => match message {
                Some(ProcessOutput::Stdout(line)) => match decoder.decode_line(&line) {
                    Ok(drafts) => {
                        for draft in drafts {
                            let lifecycle_correlation = draft.correlation.clone();
                            let lifecycle_thread = lifecycle_correlation.thread_id.clone();
                            let root_declaration = matches!(&draft.payload, HarnessEventPayloadV1::ThreadDeclared(declaration) if declaration.kind == vertebrae_core::session::ThreadKind::Root);
                            if let HarnessEventPayloadV1::RunFinished(outcome) = &draft.payload {
                                terminal = Some(outcome.clone());
                                break;
                            }
                            if let Err(error) = dispatch_provider_draft(&sequenced, &mut controls, draft, &mut decoder).await {
                                failure = Some(error.to_string());
                                break 'process;
                            }
                            if root_declaration
                                && let Some(prompt) = input.take()
                                && let Some(thread_id) = lifecycle_thread
                                && emit_run_input(&sequenced, stream_id.clone(), lifecycle_correlation, thread_id, run_id.clone(), prompt).await.is_err()
                            {
                                failure = Some("event sink failed while starting Claude run".into());
                                break 'process;
                            }
                        }
                        if terminal.is_some() { break 'process; }
                    }
                    Err(error) => {
                        failure = Some(malformed_record(&sequenced, &decoder, error.to_string()).await);
                        break 'process;
                    }
                },
                Some(ProcessOutput::Stderr(line)) => {
                    if let Err(error) = emit_stderr(&sequenced, decoder.context(), decoder.root_declared(), line).await {
                        failure = Some(error);
                        break 'process;
                    }
                }
                Some(ProcessOutput::ReadError(error)) => { failure = Some(error); break 'process; }
                Some(ProcessOutput::StdoutClosed) => {
                    stdout_closed = true;
                    if stderr_closed {
                        break 'process;
                    }
                }
                Some(ProcessOutput::StderrClosed) => {
                    stderr_closed = true;
                    if stdout_closed {
                        break 'process;
                    }
                }
                None => break 'process,
            }
        }
    }

    let root_declared = decoder.root_declared();
    for draft in decoder.unresolved_diagnostics() {
        if sequenced.emit(draft).await.is_err() {
            failure = Some("event sink failed while reporting unresolved Claude agents".into());
        }
    }
    let control_source = if cancelled {
        ResolutionSource::Cancelled
    } else {
        ResolutionSource::Fallback
    };
    if let Err(error) = controls
        .settle(&sequenced, control_source, "Claude run ended")
        .await
    {
        failure = Some(format!(
            "event sink failed while settling Claude controls: {error}"
        ));
    }
    let context = decoder.context().clone();
    let (status, forced) = if terminal.is_some() {
        let deadline = tokio::time::sleep(terminal_exit_timeout);
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                result = child.inner.wait() => {
                    break (result.ok(), false);
                }
                message = output.recv() => match message {
                    Some(ProcessOutput::Stderr(line)) => {
                        if let Err(error) = emit_stderr(&sequenced, &context, root_declared, line).await {
                            failure = Some(error);
                        }
                    }
                    Some(ProcessOutput::ReadError(error)) => failure = Some(error),
                    Some(ProcessOutput::StdoutClosed | ProcessOutput::StderrClosed) | None => {}
                    Some(ProcessOutput::Stdout(_)) => {}
                },
                () = &mut deadline => {
                    break (reap(&mut child.inner, cleanup_timeout).await, true);
                }
            }
        }
    } else {
        (reap(&mut child.inner, cleanup_timeout).await, true)
    };
    if terminal.is_some() {
        let drain_deadline = tokio::time::sleep(terminal_exit_timeout);
        tokio::pin!(drain_deadline);
        loop {
            tokio::select! {
                message = output.recv() => match message {
                    Some(ProcessOutput::Stderr(line)) => {
                        if let Err(error) = emit_stderr(&sequenced, &context, root_declared, line).await {
                            failure = Some(error);
                            break;
                        }
                    }
                    Some(ProcessOutput::ReadError(error)) => failure = Some(error),
                    Some(ProcessOutput::StdoutClosed | ProcessOutput::StderrClosed) => {}
                    Some(ProcessOutput::Stdout(_)) => {}
                    None => break,
                },
                () = &mut drain_deadline => break,
            }
        }
    }
    if root_declared && let Some(prompt) = input.take() {
        let fallback_thread = context.root_thread_id.clone();
        if emit_run_input(
            &sequenced,
            stream_id.clone(),
            super::events::correlation(
                context.session_id.clone(),
                &fallback_thread,
                None,
                Some(run_id.clone()),
            ),
            fallback_thread,
            run_id.clone(),
            prompt,
        )
        .await
        .is_err()
        {
            failure = Some("event sink failed while starting Claude run".into());
        }
    }
    let mut outcome = if cancelled {
        RunOutcome {
            status: CompletionStatus::Cancelled,
            result_text: None,
            structured_output: None,
            usage: None,
            metrics: vertebrae_core::session::OutcomeMetrics::default(),
            error: None,
        }
    } else if let Some(error) = failure {
        RunOutcome {
            status: CompletionStatus::Failed,
            result_text: None,
            structured_output: None,
            usage: None,
            metrics: vertebrae_core::session::OutcomeMetrics::default(),
            error: Some(error),
        }
    } else if let Some(outcome) = terminal {
        outcome
    } else if status.is_some_and(|status| status.success()) {
        RunOutcome {
            status: CompletionStatus::Completed,
            result_text: None,
            structured_output: None,
            usage: None,
            metrics: vertebrae_core::session::OutcomeMetrics::default(),
            error: None,
        }
    } else {
        RunOutcome {
            status: CompletionStatus::Failed,
            result_text: None,
            structured_output: None,
            usage: None,
            metrics: vertebrae_core::session::OutcomeMetrics::default(),
            error: Some(
                status
                    .map(|status| {
                        format!("Claude exited with status {status} without a result record")
                    })
                    .unwrap_or_else(|| "Claude exited without a result record".into()),
            ),
        }
    };
    if !forced
        && matches!(outcome.status, CompletionStatus::Completed)
        && let Some(status) = status
        && !status.success()
    {
        outcome.status = CompletionStatus::Failed;
        outcome.error = Some(format!("Claude exited with status {status}"));
    }
    let terminal_correlation = canonical_diagnostic_correlation(&context, root_declared);
    if sequenced
        .emit_snapshot(
            stream_id,
            terminal_correlation,
            HarnessEventPayloadV1::RunFinished(outcome.clone()),
        )
        .await
        .is_err()
    {
        let _ = outcome_tx.send(OutcomeState::Failed(
            vertebrae_core::session::HarnessError::EventSink(
                "event sink failed while finishing Claude run".into(),
            ),
        ));
    } else {
        let _ = outcome_tx.send(OutcomeState::Ready(outcome));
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
