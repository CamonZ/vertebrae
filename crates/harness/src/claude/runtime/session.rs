use std::sync::Arc;

use crate::runtime::{
    EventSequencer, SequencedEventSink, TraceRecord, TraceSource, process::StderrTail, trace,
};
use tokio::{
    process::{Child, ChildStdin},
    sync::{mpsc, oneshot, watch},
};
use vertebrae_core::session::{
    CompletionStatus, ControlSink, EventCorrelation, EventSink, HarnessError,
    HarnessEventPayloadV1, ResolutionSource, SessionCloseOutcome, SessionCloseStatus, StreamId,
    ThreadKind, TurnId, TurnInput, TurnInputProvenance, TurnOutcome, TurnSettings, TurnStarted,
};

use crate::claude::{ClaudeDecodeContext, ClaudeRootLocatorResolver, ClaudeStreamDecoder};

use super::{
    OutcomeState, PendingTurn, SessionCommand,
    controls::{ControlCompletion, Controls, dispatch_provider_draft},
    deadlines::{Expired, Handshake, SessionDeadlines, SessionTimeouts},
    events::{
        canonical_diagnostic_correlation, correlation, emit_stderr, encode_user_message,
        malformed_record, write_line,
    },
    process::{ProcessOutput, reap, spawn_output_readers, wait_then_reap},
    settings::{PendingSettings, TurnSubmission},
};

use vertebrae_core::session::HarnessEventDraftV1;

#[derive(Default)]
enum TurnPhase {
    #[default]
    Idle,
    ApplyingSettings(Box<PendingSettings>),
    Ready(Box<TurnSubmission>),
    Running(PendingTurn),
    Closing,
}

impl TurnPhase {
    fn active(&self) -> Option<&PendingTurn> {
        if let Self::Running(turn) = self {
            Some(turn)
        } else {
            None
        }
    }

    fn active_mut(&mut self) -> Option<&mut PendingTurn> {
        if let Self::Running(turn) = self {
            Some(turn)
        } else {
            None
        }
    }

    fn take_active(&mut self) -> Option<PendingTurn> {
        if !matches!(self, Self::Running(_)) {
            return None;
        }
        let Self::Running(turn) = std::mem::take(self) else {
            return None;
        };
        Some(turn)
    }

    fn take_ready(&mut self) -> Option<TurnSubmission> {
        if !matches!(self, Self::Ready(_)) {
            return None;
        }
        let Self::Ready(submission) = std::mem::take(self) else {
            return None;
        };
        Some(*submission)
    }

    fn resolve(&mut self, record: &serde_json::Value, confirmed: &mut TurnSettings) -> bool {
        let Self::ApplyingSettings(pending) = self else {
            return false;
        };
        if !pending.resolve(record, confirmed) {
            return false;
        }
        if pending.is_complete()
            && let Self::ApplyingSettings(pending) = std::mem::take(self)
        {
            *self = pending
                .finish()
                .map_or(Self::Idle, |turn| Self::Ready(Box::new(turn)));
        }
        true
    }

    fn close(&mut self) -> Self {
        std::mem::replace(self, Self::Closing)
    }
}

pub(super) struct PersistentProcess {
    pub(super) child: crate::runtime::process::ProcessGuard,
    pub(super) stdin: ChildStdin,
    pub(super) stdout: tokio::process::ChildStdout,
    pub(super) stderr: tokio::process::ChildStderr,
    pub(super) commands: mpsc::UnboundedReceiver<SessionCommand>,
    pub(super) close_tx: watch::Sender<OutcomeState<SessionCloseOutcome>>,
    pub(super) context: ClaudeDecodeContext,
    pub(super) resuming: bool,
    pub(super) event_sink: Arc<dyn EventSink>,
    pub(super) control_sink: Arc<dyn ControlSink>,
    pub(super) timeouts: SessionTimeouts,
    pub(super) root_locator_resolver: Option<Arc<dyn ClaudeRootLocatorResolver>>,
    pub(super) confirmed_settings: TurnSettings,
}

struct Session {
    stdin: ChildStdin,
    decoder: ClaudeStreamDecoder,
    stream_id: StreamId,
    sequenced: SequencedEventSink,
    phase: TurnPhase,
    steering: Option<PendingSteering>,
    interrupt: Option<PendingInterrupt>,
    deferred_result: Option<ProcessOutput>,
    deadlines: SessionDeadlines,
    stderr_tail: StderrTail,
    controls: Controls,
    confirmed_settings: TurnSettings,
    close_response: Option<oneshot::Sender<Result<SessionCloseOutcome, String>>>,
    stop_source: ResolutionSource,
    requested_stop: bool,
    close_status: SessionCloseStatus,
    close_error: Option<String>,
    startup_error: Option<String>,
}

impl PersistentProcess {
    pub(super) async fn run(self) {
        let mut session = Session {
            stdin: self.stdin,
            stream_id: self.context.root_stream_id.clone(),
            sequenced: SequencedEventSink::new(
                Arc::new(EventSequencer::default()),
                self.event_sink,
            ),
            decoder: ClaudeStreamDecoder::with_root_locator_resolver(
                self.context,
                self.root_locator_resolver,
            ),
            phase: TurnPhase::Idle,
            steering: None,
            interrupt: None,
            deferred_result: None,
            deadlines: SessionDeadlines::new(self.timeouts),
            stderr_tail: StderrTail::default(),
            controls: Controls::new("Claude", self.control_sink),
            confirmed_settings: self.confirmed_settings,
            close_response: None,
            stop_source: ResolutionSource::Fallback,
            requested_stop: false,
            close_status: SessionCloseStatus::ProcessLost,
            close_error: Some("Claude stdout closed unexpectedly".into()),
            startup_error: None,
        };
        trace(
            TraceSource::Claude,
            TraceRecord {
                session_id: Some(session.decoder.context().root_thread_id.as_str()),
                kind: "process.started",
                direction: "internal",
                turn_id: None,
                state: "running",
                detail: Some(&format!("pid={:?}", self.child.inner.id())),
                payload: None,
            },
        );
        let output = spawn_output_readers(self.stdout, self.stderr);
        if let Err(message) = session.drive(self.commands, output).await {
            session.close_status = SessionCloseStatus::Failed;
            session.close_error = Some(message);
        }
        session
            .finish(self.child, self.close_tx, self.resuming, self.timeouts)
            .await;
    }
}

async fn next_output(
    interrupt: Option<&PendingInterrupt>,
    deferred: &mut Option<ProcessOutput>,
    output: &mut mpsc::Receiver<ProcessOutput>,
) -> Option<ProcessOutput> {
    if interrupt.is_none_or(|stop| stop.response.is_none())
        && let Some(message) = deferred.take()
    {
        return Some(message);
    }
    output.recv().await
}

impl Session {
    async fn drive(
        &mut self,
        mut commands: mpsc::UnboundedReceiver<SessionCommand>,

        mut output: mpsc::Receiver<ProcessOutput>,
    ) -> Result<(), String> {
        loop {
            tokio::select! {
                expired = self.deadlines.expired() => {
                    self.expire(expired);
                    break;
                }
                _ = std::future::ready(()), if matches!(self.phase, TurnPhase::Ready(_)) => {
                    if let Some(submission) = self.phase.take_ready() {
                        self.start(submission).await?;
                    }
                }
                command = commands.recv() => {
                    if self.command(command).await?.is_break() {
                        break;
                    }
                }
                Some(completion) = self.controls.next(), if !self.controls.is_empty() => {
                    self.complete_control(completion).await?;
                }
                message = next_output(self.interrupt.as_ref(), &mut self.deferred_result, &mut output) => {
                    let Some(message) = message else { break };
                    self.output(message).await?;
                }
            }
        }
        Ok(())
    }

    async fn output(&mut self, message: ProcessOutput) -> Result<(), String> {
        match message {
            ProcessOutput::Stdout(line) => self.stdout(line).await,
            ProcessOutput::Stderr(line) => self.stderr(line).await,
            ProcessOutput::ReadError(error) => Err(error),
            ProcessOutput::StdoutClosed | ProcessOutput::StderrClosed => Ok(()),
        }
    }

    async fn command(
        &mut self,
        command: Option<SessionCommand>,
    ) -> Result<std::ops::ControlFlow<()>, String> {
        use std::ops::ControlFlow;
        match command {
            Some(SessionCommand::Send {
                request,
                outcome_tx,
                response,
            }) => {
                self.submit(TurnSubmission {
                    request,
                    outcome_tx,
                    response,
                })
                .await?
            }
            Some(SessionCommand::Steer {
                turn_id,
                content,
                response,
            }) => self.steer(turn_id, content, response).await?,
            Some(SessionCommand::Interrupt { turn_id, response }) => {
                self.interrupt_turn(turn_id, response).await?
            }
            Some(SessionCommand::Close { response }) => {
                self.close_response = Some(response);
                self.close_status = SessionCloseStatus::Closed;
                self.close_error = None;
                self.cancel();
                return Ok(ControlFlow::Break(()));
            }
            None => {
                self.cancel();
                return Ok(ControlFlow::Break(()));
            }
        }
        Ok(ControlFlow::Continue(()))
    }

    fn cancel(&mut self) {
        self.stop_source = ResolutionSource::Cancelled;
        self.requested_stop = true;
    }

    fn expire(&mut self, expired: Expired) {
        self.close_status = SessionCloseStatus::Failed;
        match expired {
            Expired::Startup => {
                self.close_error = Some(startup_timeout_error(
                    self.deadlines.timeouts().initialization,
                    &self.stderr_tail,
                ));
            }
            // self.close_error already says why the process stopped reading.
            Expired::Exit => {}
            Expired::Handshake(Handshake::Steering) => {
                self.close_error =
                    Some("Claude ended the turn without confirming steering delivery".into());
            }
            Expired::Handshake(Handshake::Interrupt) => {
                self.close_error = Some("Claude did not finish the interrupt handshake".into());
                self.requested_stop = true;
            }
            Expired::Handshake(Handshake::Settings) => {
                self.close_error = Some("Claude settings acknowledgement timed out; message was not sent. Session closed because applied settings are unknown.".into());
            }
        }
    }

    async fn start(&mut self, mut submission: TurnSubmission) -> Result<(), String> {
        let request_turn_id = submission.request.turn_id.to_string();
        submission.request.settings = TurnSettings::default();
        self.deadlines.turn_written();
        match begin_persistent_turn(
            &mut self.stdin,
            submission,
            &mut self.decoder,
            &self.sequenced,
        )
        .await
        {
            Ok(turn) => {
                let initialized_before_send = turn.input_emitted;
                self.phase = TurnPhase::Running(turn);
                trace(
                    TraceSource::Claude,
                    TraceRecord {
                        session_id: Some(self.decoder.context().root_thread_id.as_str()),
                        kind: "message.accepted",
                        direction: "internal",
                        turn_id: Some(&request_turn_id),
                        state: "awaiting_provider",
                        detail: None,
                        payload: self.phase.active().map(|turn| turn.content.as_str()),
                    },
                );
                // On turn 2+ (initialized_before_send == true), keep
                // `turn.response` pending until Claude emits an echoed user
                // record (`--replay-user-messages`) or first output event,
                // rather than confirming immediately after writing to stdin.
                let _ = initialized_before_send;
            }
            Err(BeginTurnError::StdinClosed(turn, error)) if !self.deadlines.is_initialized() => {
                // The process stopped reading before it started a
                // conversation, so it is exiting. Keep reading its
                // output: its startup failure (for example an
                // unknown resume id) is the reason this turn fails.
                self.close_status = SessionCloseStatus::Failed;
                self.close_error = Some(error);
                self.phase = TurnPhase::Running(turn);
                self.deadlines.stdin_closed();
            }
            Err(BeginTurnError::StdinClosed(turn, error)) => {
                let _ = turn
                    .outcome_tx
                    .send(OutcomeState::Failed(HarnessError::Operation(error.clone())));
                if let Some(response) = turn.response {
                    let _ = response.send(Err(error.clone()));
                }
                return Err(error);
            }
            Err(BeginTurnError::Failed(error)) => {
                return Err(error);
            }
        }

        Ok(())
    }

    async fn submit(&mut self, submission: TurnSubmission) -> Result<(), String> {
        if !matches!(self.phase, TurnPhase::Idle) || self.steering.is_some() {
            submission.reject("Claude accepts only one active turn per session".into());
            return Ok(());
        }
        if submission.request.output_schema.is_some() {
            submission.reject("per-turn output schemas require a new Claude process".into());
            return Ok(());
        }
        let request_turn_id = submission.request.turn_id.to_string();
        let pending = PendingSettings::new(submission, &self.confirmed_settings);
        if pending.is_complete() {
            self.phase = TurnPhase::Ready(Box::new(pending.submission));
            return Ok(());
        }
        self.deadlines.arm(Handshake::Settings);
        for request in &pending.requests {
            let line = request.to_string();
            trace(
                TraceSource::Claude,
                TraceRecord {
                    session_id: Some(self.decoder.context().root_thread_id.as_str()),
                    kind: "settings.request",
                    direction: "harness_to_provider",
                    turn_id: Some(&request_turn_id),
                    state: "writing",
                    detail: None,
                    payload: Some(&line),
                },
            );
            if let Err(error) = write_line(&mut self.stdin, &line).await {
                let error = format!("failed to write Claude settings: {error}");
                pending.submission.reject(error.clone());
                return Err(error);
            }
        }
        self.phase = TurnPhase::ApplyingSettings(Box::new(pending));
        Ok(())
    }

    async fn steer(
        &mut self,
        turn_id: TurnId,
        content: String,
        response: oneshot::Sender<Result<TurnId, String>>,
    ) -> Result<(), String> {
        if content.trim().is_empty()
            || self.steering.is_some()
            || self.interrupt.is_some()
            || !self
                .phase
                .active()
                .is_some_and(|turn| turn.id == turn_id && turn.input_emitted)
        {
            let _ = response.send(Err("The requested turn is unavailable for steering".into()));
            return Ok(());
        }
        let id = uuid::Uuid::new_v4().to_string();
        let mut frame =
            super::events::user_message(self.decoder.context().session_id.as_ref(), &content);
        frame["uuid"] = serde_json::Value::String(id.clone());
        if let Err(error) = write_line(&mut self.stdin, &frame.to_string()).await {
            let _ = response.send(Err(format!(
                "Claude steering delivery could not be confirmed: {error}"
            )));
            return Err(error.to_string());
        }
        self.steering = Some(PendingSteering {
            id,
            content,
            response,
        });

        Ok(())
    }

    async fn interrupt_turn(
        &mut self,
        turn_id: TurnId,
        response: oneshot::Sender<Result<(), String>>,
    ) -> Result<(), String> {
        if self.phase.active().map(|turn| &turn.id) != Some(&turn_id)
            || self.interrupt.is_some()
            || self.deferred_result.is_some()
        {
            let _ = response.send(Ok(()));
            return Ok(());
        }
        // Until Claude echoes steering, that input can become a
        // separate turn. A session-wide provider self.interrupt would
        // risk stopping it instead of the requested turn.
        if self.steering.is_some() {
            let _ = response.send(Err("Claude is still confirming steering delivery".into()));
            return Ok(());
        }
        let request_id = uuid::Uuid::new_v4().to_string();
        self.deadlines.arm(Handshake::Interrupt);
        let frame = serde_json::json!({
            "type": "control_request",
            "request_id": request_id,
            "request": {"subtype": "interrupt"},
        });
        if let Err(error) = write_line(&mut self.stdin, &frame.to_string()).await {
            let error = format!("failed to write Claude interrupt: {error}");
            let _ = response.send(Err(error.clone()));
            return Err(error);
        }
        self.interrupt = Some(PendingInterrupt {
            request_id,
            response: Some(response),
        });

        Ok(())
    }

    async fn complete_control(&mut self, completion: ControlCompletion) -> Result<(), String> {
        let (pending, resolution) = completion.publish(&self.sequenced, "Claude").await?;
        let line = super::controls::encode_control_response(
            &pending.request,
            pending.meta.input.as_ref(),
            &resolution,
        )?;
        trace(
            TraceSource::Claude,
            TraceRecord {
                session_id: Some(self.decoder.context().root_thread_id.as_str()),
                kind: "control.response",
                direction: "harness_to_provider",
                turn_id: pending.request.turn_id.as_ref().map(|id| id.as_str()),
                state: "writing",
                detail: Some(&pending.request.request_id.to_string()),
                payload: Some(&line),
            },
        );
        write_line(&mut self.stdin, &line)
            .await
            .map_err(|error| format!("failed to write Claude control response: {error}"))?;

        Ok(())
    }

    fn trace_output(&self, kind: &str, line: &str) {
        trace(
            TraceSource::Claude,
            TraceRecord {
                session_id: Some(self.decoder.context().root_thread_id.as_str()),
                kind,
                direction: "provider_to_harness",
                turn_id: self
                    .decoder
                    .context()
                    .turn_id
                    .as_ref()
                    .map(|id| id.as_str()),
                state: "running",
                detail: None,
                payload: Some(line),
            },
        );
    }

    async fn stderr(&mut self, line: String) -> Result<(), String> {
        self.stderr_tail.push(&line);
        self.trace_output("stderr", &line);
        emit_stderr(
            &self.sequenced,
            self.decoder.context(),
            self.decoder.root_declared(),
            line,
        )
        .await
    }

    async fn stdout(&mut self, line: String) -> Result<(), String> {
        self.trace_output("stdout", &line);
        let record = serde_json::from_str::<serde_json::Value>(&line).ok();
        if let Some(record) = &record {
            if self.handle_response(record) {
                return Ok(());
            }
            // A result can race the acknowledgement. Keep the
            // turn active until the provider has consumed Stop.
            if self
                .interrupt
                .as_ref()
                .is_some_and(|stop| stop.response.is_some())
                && record["type"] == "result"
                && ["parent_tool_use_id", "agent_id", "agentId"]
                    .iter()
                    .all(|key| record[key].is_null())
            {
                self.deferred_result = Some(ProcessOutput::Stdout(line));
                return Ok(());
            }
        }
        if self.steering.as_ref().is_some_and(|steer| {
            record.as_ref().is_some_and(|record| {
                record["type"] == "user" && record["uuid"].as_str() == Some(&steer.id)
            })
        }) && let Some(steer) = self.steering.take()
        {
            self.deadlines.disarm(Handshake::Steering);
            let turn_id =
                match accept_steering(&steer, &mut self.phase, &mut self.decoder, &self.sequenced)
                    .await
                {
                    Ok(turn_id) => turn_id,
                    Err(error) => {
                        let _ = steer.response.send(Err(error.to_string()));
                        return Err(error.to_string());
                    }
                };
            let _ = steer.response.send(Ok(turn_id));
            return Ok(());
        }
        self.decode(&line).await
    }

    async fn decode(&mut self, line: &str) -> Result<(), String> {
        match self.decoder.decode_line(line) {
            Ok(drafts) => {
                let mut declared = false;
                for draft in drafts {
                    declared |= matches!(&draft.payload, HarnessEventPayloadV1::ThreadDeclared(declaration) if declaration.kind == ThreadKind::Root);
                    self.dispatch(draft, declared).await?;
                }
            }
            Err(error) => {
                return Err(
                    malformed_record(&self.sequenced, &self.decoder, error.to_string()).await,
                );
            }
        }

        Ok(())
    }

    fn handle_response(&mut self, record: &serde_json::Value) -> bool {
        let reply = &record["response"];
        if record["type"] == "control_response"
            && let Some(stop) = self.interrupt.as_mut()
            && reply["request_id"].as_str() == Some(&stop.request_id)
        {
            if let Some(response) = stop.response.take() {
                if reply["subtype"] == "success" {
                    let _ = response.send(Ok(()));
                } else {
                    let reason = reply["error"].as_str().unwrap_or("no reason given");
                    let _ = response.send(Err(format!("Claude rejected interrupt: {reason}")));
                    self.interrupt = None;
                    self.deadlines.disarm(Handshake::Interrupt);
                }
            }
            return true;
        }

        if !self.phase.resolve(record, &mut self.confirmed_settings) {
            return false;
        }
        self.decoder.context_mut().requested_speed_tier = self.confirmed_settings.speed_tier;
        if !matches!(self.phase, TurnPhase::ApplyingSettings(_)) {
            self.deadlines.disarm(Handshake::Settings);
        }
        true
    }

    async fn root_outcome(
        &mut self,
        draft: &mut HarnessEventDraftV1,
    ) -> Result<Option<(Option<TurnId>, TurnOutcome)>, String> {
        if draft.stream_id != self.stream_id {
            return Ok(None);
        }
        let HarnessEventPayloadV1::TurnFinished(outcome) = &mut draft.payload else {
            return Ok(None);
        };
        if self.interrupt.take().is_some() {
            self.deadlines.disarm(Handshake::Interrupt);
            if outcome.status == CompletionStatus::Failed {
                outcome.status = CompletionStatus::Interrupted;
                outcome.error = None;
                outcome.result_text = None;
                self.controls
                    .settle(
                        &self.sequenced,
                        ResolutionSource::Interrupted,
                        "Claude turn interrupted",
                    )
                    .await
                    .map_err(|error| error.to_string())?;
            }
        }
        Ok(Some((draft.correlation.turn_id.clone(), outcome.clone())))
    }

    async fn dispatch(
        &mut self,
        mut draft: HarnessEventDraftV1,
        declared: bool,
    ) -> Result<(), String> {
        let terminal = self.root_outcome(&mut draft).await?;
        let terminal_matches_pending = terminal.as_ref().is_some_and(|(turn_id, _)| {
            self.phase
                .active()
                .is_some_and(|pending| turn_id.as_ref() == Some(&pending.id))
        });
        if let Err(error) = dispatch_provider_draft(
            &self.sequenced,
            &mut self.controls,
            draft,
            &mut self.decoder,
        )
        .await
        {
            if terminal_matches_pending && let Some(mut turn) = self.phase.take_active() {
                let sink_error = event_sink_message(&error);
                if let Some(response) = turn.response.take() {
                    let _ = response.send(Err(sink_error.clone()));
                }
                let _ = turn
                    .outcome_tx
                    .send(OutcomeState::Failed(HarnessError::EventSink(sink_error)));
                self.decoder.context_mut().turn_id = None;
            }
            return Err(error.to_string());
        }
        if declared {
            self.initialized().await?;
        }
        // Confirm turn 2+ once Claude emits an echoed user record or first
        // provider output event for the active turn.
        if let Some(turn) = self.phase.active_mut() {
            confirm_turn_if_input_emitted(turn);
        }
        if let Some((_, outcome)) = terminal {
            self.terminal(outcome, terminal_matches_pending).await?;
        }

        Ok(())
    }

    async fn initialized(&mut self) -> Result<(), String> {
        self.deadlines.initialized();
        if let Some(turn) = self.phase.active_mut()
            && !turn.input_emitted
            && let Err(error) = emit_pending_turn_input(turn, &self.decoder, &self.sequenced).await
        {
            return Err(error);
        }
        if let Some(turn) = self.phase.active_mut()
            && turn.input_emitted
            && let Some(response) = turn.response.take()
        {
            let _ = response.send(Ok(()));
        }

        Ok(())
    }

    fn trace_terminal(&self, id: &TurnId, detail: &str) {
        trace(
            TraceSource::Claude,
            TraceRecord {
                session_id: Some(self.decoder.context().root_thread_id.as_str()),
                kind: "turn.terminal",
                direction: "provider_to_harness",
                turn_id: Some(id.as_str()),
                state: "settling",
                detail: Some(detail),
                payload: None,
            },
        );
    }

    async fn terminal(
        &mut self,
        outcome: TurnOutcome,
        matches_pending: bool,
    ) -> Result<(), String> {
        if !self.deadlines.is_initialized() && outcome.status == CompletionStatus::Failed {
            let error = outcome
                .error
                .clone()
                .unwrap_or_else(|| "Claude session failed before initialization".into());
            self.close_status = SessionCloseStatus::Failed;
            self.close_error = Some(error.clone());
            self.startup_error = Some(error);
        }
        let settled = if matches_pending && let Some(mut turn) = self.phase.take_active() {
            let id = turn.id.clone();
            self.trace_terminal(&id, &format!("status={:?}", outcome.status));
            if let Some(response) = turn.response.take() {
                let _ = response.send(Ok(()));
            }
            if self.steering.is_some() {
                self.deadlines.arm(Handshake::Steering);
            }
            let _ = settle_turn(&self.sequenced, turn, outcome, None).await;
            self.decoder.context_mut().turn_id = None;
            id
        } else if self.phase.active().is_none()
            && let Some(id) = self.decoder.context_mut().turn_id.take()
        {
            self.trace_terminal(&id, "background continuation");
            id
        } else {
            return Ok(());
        };
        trace(
            TraceSource::Claude,
            TraceRecord {
                session_id: Some(self.decoder.context().root_thread_id.as_str()),
                kind: "turn.settled",
                direction: "internal",
                turn_id: Some(settled.as_str()),
                state: "idle",
                detail: None,
                payload: None,
            },
        );
        self.controls
            .settle(
                &self.sequenced,
                ResolutionSource::Cancelled,
                "Claude turn ended",
            )
            .await
            .map_err(|error| {
                format!("event sink failed while settling Claude controls: {error}")
            })?;

        Ok(())
    }

    fn close_phase(&mut self) -> Option<PendingTurn> {
        if let Some(response) = self.interrupt.take().and_then(|stop| stop.response) {
            let _ = response
                .send(Err(self.close_error.clone().unwrap_or_else(|| {
                    "Claude session closed during interrupt".into()
                })));
        }
        if let Some(steer) = self.steering.take() {
            let message = self
                .close_error
                .clone()
                .unwrap_or_else(|| "Claude stopped before confirming steering delivery".into());
            let _ = steer.response.send(Err(message));
        }

        let unsent_error = self
            .close_error
            .clone()
            .unwrap_or_else(|| "Claude session closed; message was not sent".into());

        let phase = self.phase.close();
        match phase {
            TurnPhase::ApplyingSettings(pending) => {
                pending.submission.reject(unsent_error);
                None
            }
            TurnPhase::Ready(submission) => {
                submission.reject(unsent_error);
                None
            }
            TurnPhase::Running(turn) => Some(turn),
            TurnPhase::Idle | TurnPhase::Closing => None,
        }
    }
    async fn finish(
        mut self,
        mut child: crate::runtime::process::ProcessGuard,
        close_tx: watch::Sender<OutcomeState<SessionCloseOutcome>>,
        resuming: bool,
        timeouts: SessionTimeouts,
    ) {
        let running = self.close_phase();
        // Record a missing resumed conversation before answering any pending
        // command, so callers see the provider reason rather than a broken pipe.
        if resuming && let Some(error) = &self.startup_error {
            let _ = close_tx.send(OutcomeState::Failed(HarnessError::SessionNotFound(
                error.clone(),
            )));
        }
        for draft in self.decoder.unresolved_diagnostics() {
            if self.sequenced.emit(draft).await.is_err() {
                self.close_status = SessionCloseStatus::Failed;
                self.close_error =
                    Some("event sink failed while reporting unresolved Claude agents".into());
            }
        }
        if let Err(error) = self
            .controls
            .settle(&self.sequenced, self.stop_source, "Claude session ended")
            .await
        {
            self.close_status = SessionCloseStatus::Failed;
            self.close_error = Some(format!(
                "event sink failed while settling Claude controls: {error}"
            ));
        }
        if let Some(turn) = running {
            self.close_turn(turn).await;
        }
        self.reap_and_close(&mut child.inner, close_tx, resuming, timeouts)
            .await;
    }

    async fn close_turn(&mut self, mut turn: PendingTurn) {
        let was_initialized = self.deadlines.is_initialized();
        if was_initialized
            && !turn.input_emitted
            && let Err(error) =
                emit_pending_turn_input(&mut turn, &self.decoder, &self.sequenced).await
        {
            self.close_status = SessionCloseStatus::Failed;
            self.close_error = Some(error);
        }
        if let Some(response) = turn.response.take() {
            let error = self
                .close_error
                .clone()
                .unwrap_or_else(|| "Claude session ended before canonical initialization".into());
            let _ = response.send(if was_initialized && turn.input_emitted {
                Ok(())
            } else {
                Err(error)
            });
        }
        let error = self
            .close_error
            .clone()
            .unwrap_or_else(|| "Claude session closed during active turn".into());
        let outcome = if self.stop_source == ResolutionSource::Cancelled {
            crate::runtime::outcome::cancelled_outcome(CompletionStatus::Cancelled, None, None)
        } else {
            crate::runtime::outcome::failed_outcome(error)
        };
        let context = self.decoder.context().clone();
        let terminal_event = Some((
            self.stream_id.clone(),
            correlation(
                context.session_id,
                &context.root_thread_id,
                Some(turn.id.clone()),
                None,
            ),
        ));
        if let Err(error) = settle_turn(&self.sequenced, turn, outcome, terminal_event).await {
            self.close_status = SessionCloseStatus::Failed;
            self.close_error = Some(error.to_string());
        }
    }

    async fn reap_and_close(
        mut self,
        child: &mut Child,
        close_tx: watch::Sender<OutcomeState<SessionCloseOutcome>>,
        resuming: bool,
        timeouts: SessionTimeouts,
    ) {
        let (status, forced) = if self.requested_stop {
            (reap(child, timeouts.cleanup).await, true)
        } else {
            wait_then_reap(child, timeouts.cleanup).await
        };
        if !forced
            && let Some(status) = status
            && !status.success()
        {
            self.close_status = SessionCloseStatus::Failed;
            self.close_error = Some(format!("Claude exited with status {status}"));
        }
        if let Some(error) = &self.startup_error {
            self.close_status = SessionCloseStatus::Failed;
            self.close_error = Some(error.clone());
        }
        let outcome = SessionCloseOutcome {
            status: self.close_status,
            error: self.close_error,
        };
        let context = self.decoder.context();
        let _ = self
            .sequenced
            .emit_snapshot(
                self.stream_id,
                canonical_diagnostic_correlation(context, self.decoder.root_declared()),
                HarnessEventPayloadV1::SessionClosed(outcome.clone()),
            )
            .await;
        trace(
            TraceSource::Claude,
            TraceRecord {
                session_id: Some(self.decoder.context().root_thread_id.as_str()),
                kind: "process.closed",
                direction: "internal",
                turn_id: None,
                state: "closed",
                detail: Some(&format!(
                    "status={:?}; error={:?}",
                    outcome.status, outcome.error
                )),
                payload: None,
            },
        );
        if !(resuming && self.startup_error.is_some()) {
            let _ = close_tx.send(OutcomeState::Ready(outcome.clone()));
        }
        if let Some(response) = self.close_response {
            let _ = response.send(Ok(outcome));
        }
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
        && let Err(error) = sink
            .emit_snapshot(
                stream_id,
                correlation,
                HarnessEventPayloadV1::TurnFinished(outcome.clone()),
            )
            .await
    {
        let sink_error = event_sink_message(&error);
        let _ = turn
            .outcome_tx
            .send(OutcomeState::Failed(HarnessError::EventSink(sink_error)));
        return Err(error);
    }

    let _ = turn.outcome_tx.send(OutcomeState::Ready(outcome));
    Ok(())
}

fn event_sink_message(error: &HarnessError) -> String {
    if let HarnessError::EventSink(message) = error {
        message.clone()
    } else {
        error.to_string()
    }
}

async fn write_turn(
    stdin: &mut ChildStdin,
    context: &ClaudeDecodeContext,
    request_turn_id: &str,
    content: &str,
) -> Result<(), std::io::Error> {
    let line = encode_user_message(context.session_id.as_ref(), content);
    trace(
        TraceSource::Claude,
        TraceRecord {
            session_id: Some(context.root_thread_id.as_str()),
            kind: "stdin",
            direction: "harness_to_provider",
            turn_id: Some(request_turn_id),
            state: "writing",
            detail: None,
            payload: Some(&line),
        },
    );
    let written = write_line(stdin, &line).await;
    if let Err(error) = &written {
        trace(
            TraceSource::Claude,
            TraceRecord {
                session_id: Some(context.root_thread_id.as_str()),
                kind: "stdin.write_failed",
                direction: "harness_to_provider",
                turn_id: Some(request_turn_id),
                state: "failed",
                detail: Some(&error.to_string()),
                payload: None,
            },
        );
    }
    written
}

async fn begin_persistent_turn(
    stdin: &mut ChildStdin,
    submission: TurnSubmission,
    decoder: &mut ClaudeStreamDecoder,
    sink: &SequencedEventSink,
) -> Result<PendingTurn, BeginTurnError> {
    let TurnSubmission {
        request,
        response,
        outcome_tx,
    } = submission;
    decoder.clear_pending_background_turn();
    let context = decoder.context().clone();
    let written = write_turn(stdin, &context, request.turn_id.as_str(), &request.content).await;
    let mut pending = PendingTurn {
        id: request.turn_id,
        content: request.content,
        input_emitted: false,
        response: Some(response),
        outcome_tx,
    };
    if let Err(error) = written {
        return Err(BeginTurnError::StdinClosed(
            pending,
            format!("failed to write Claude stdin: {error}"),
        ));
    }
    decoder.context_mut().turn_id = Some(pending.id.clone());
    if decoder.root_declared()
        && let Err(error) = emit_pending_turn_input(&mut pending, decoder, sink).await
    {
        let _ = pending
            .outcome_tx
            .send(OutcomeState::Failed(HarnessError::Operation(error.clone())));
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
    phase: &mut TurnPhase,
    decoder: &mut ClaudeStreamDecoder,
    sink: &SequencedEventSink,
) -> Result<TurnId, HarnessError> {
    let context = decoder.context().clone();
    let active_turn = phase
        .active()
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
        sink.emit_snapshot(
            context.root_stream_id.clone(),
            correlation.clone(),
            HarnessEventPayloadV1::TurnStarted(TurnStarted {
                input_summary: super::events::summary(&steer.content),
            }),
        )
        .await?;
        *phase = TurnPhase::Running(PendingTurn {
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
    sink.emit_snapshot(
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
    if sink
        .emit_snapshot(
            context.root_stream_id.clone(),
            event_correlation.clone(),
            HarnessEventPayloadV1::TurnStarted(TurnStarted {
                input_summary: super::events::summary(&turn.content),
            }),
        )
        .await
        .is_err()
        || sink
            .emit_snapshot(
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

fn confirm_turn_if_input_emitted(turn: &mut PendingTurn) -> bool {
    if turn.input_emitted
        && let Some(response) = turn.response.take()
    {
        let _ = response.send(Ok(()));
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_two_confirmation_waits_for_echo_or_output_event() {
        let (tx, mut rx) = oneshot::channel();
        let (outcome_tx, _outcome_rx) = watch::channel(OutcomeState::Pending);
        let mut turn = PendingTurn {
            id: TurnId::new("turn-2"),
            content: "follow-up".into(),
            input_emitted: true,
            response: Some(tx),
            outcome_tx,
        };

        // Before Claude emits an echoed user record or first output event,
        // turn 2+ confirmation must remain pending.
        assert!(rx.try_recv().is_err());

        // Once Claude emits an echoed user record or first output event,
        // confirmation resolves once and never re-sends.
        assert!(confirm_turn_if_input_emitted(&mut turn));
        assert_eq!(rx.try_recv(), Ok(Ok(())));
        assert!(!confirm_turn_if_input_emitted(&mut turn));
    }

    #[test]
    fn uninitialized_turn_does_not_confirm_before_input_emitted() {
        let (tx, mut rx) = oneshot::channel();
        let (outcome_tx, _outcome_rx) = watch::channel(OutcomeState::Pending);
        let mut turn = PendingTurn {
            id: TurnId::new("turn-1"),
            content: "first".into(),
            input_emitted: false,
            response: Some(tx),
            outcome_tx,
        };

        assert!(!confirm_turn_if_input_emitted(&mut turn));
        assert!(rx.try_recv().is_err());
    }
}
