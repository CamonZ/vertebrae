mod one_shot;
pub(crate) use one_shot::run_once;

use std::{collections::HashSet, sync::Arc, time::Duration};

use crate::runtime::{EventSequencer, SequencedEventSink};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
    time::{Instant, sleep_until},
};
use vertebrae_core::session::{
    CompletionStatus, ControlSink, DiagnosticEvent, EventCorrelation, EventSink, HarnessError,
    HarnessEventPayloadV1 as Event, ItemId, ProviderResumeId, SendTurnRequest, SessionCloseOutcome,
    SessionCloseStatus, SessionHandle, SessionId, SessionStarted, StreamId, ThreadId, TurnHandle,
    TurnId, TurnInput, TurnInputProvenance, TurnOutcome, TurnSettings, TurnStarted,
    UpdateSemantics,
};

use crate::acp::{
    AgentSession, SessionConfig,
    protocol::{Process, operation, response},
    structured_output::{self, INSTRUCTIONS, NUDGE, OutputTool},
    updates::{
        TextTracker, ToolCalls, cancel_permission, instruction_block, permission,
        permission_response, update,
    },
};

struct Session {
    id: SessionId,
    provider_resume_id: Option<ProviderResumeId>,
    output_schema: Option<Value>,
    turns: mpsc::Sender<Turn>,
    available: Arc<Semaphore>,
    steering: Option<mpsc::Sender<Steer>>,
    closing: watch::Sender<bool>,
    closed: watch::Receiver<OutcomeState<SessionCloseOutcome>>,
}

struct Steer {
    expected_turn: TurnId,
    content: String,
    result: oneshot::Sender<Result<(), HarnessError>>,
}

struct Turn {
    request: SendTurnRequest,
    interrupt: watch::Receiver<bool>,
    result: watch::Sender<OutcomeState<TurnOutcome>>,
    permit: OwnedSemaphorePermit,
}

struct TurnTicket {
    id: TurnId,
    interrupt: watch::Sender<bool>,
    result: watch::Receiver<OutcomeState<TurnOutcome>>,
}

use crate::runtime::{OutcomeState, await_state};
async fn settle<T: Clone>(result: watch::Receiver<OutcomeState<T>>) -> Result<T, HarnessError> {
    await_state(result, "ACP session stopped unexpectedly").await
}

pub(crate) async fn wait_for_signal(receiver: &mut watch::Receiver<bool>) {
    if receiver.wait_for(|value| *value).await.is_err() {
        std::future::pending::<()>().await;
    }
}

#[async_trait]
impl TurnHandle for TurnTicket {
    fn turn_id(&self) -> &TurnId {
        &self.id
    }
    async fn interrupt(&self) -> Result<(), HarnessError> {
        self.interrupt.send_replace(true);
        Ok(())
    }
    async fn await_outcome(&self) -> Result<TurnOutcome, HarnessError> {
        settle(self.result.clone()).await
    }
}

#[async_trait]
impl SessionHandle for Session {
    fn session_id(&self) -> &SessionId {
        &self.id
    }

    fn provider_resume_id(&self) -> Option<&ProviderResumeId> {
        self.provider_resume_id.as_ref()
    }

    async fn send(&self, request: SendTurnRequest) -> Result<Arc<dyn TurnHandle>, HarnessError> {
        if request.output_schema.is_some() && request.output_schema != self.output_schema {
            return Err(HarnessError::Unsupported(
                "ACP sessions return structured output only for the output_schema they started with"
                    .into(),
            ));
        }
        if request.content.trim().is_empty() {
            return Err(HarnessError::InvalidRequest("ACP prompt is empty".into()));
        }
        if self.turns.is_closed() {
            return Err(HarnessError::SessionNotFound(self.id.to_string()));
        }
        let permit = self
            .available
            .clone()
            .try_acquire_owned()
            .map_err(|_| operation("ACP session already has an active turn or is closed"))?;
        if *self.closing.borrow() {
            return Err(operation("ACP session is closing"));
        }
        let id = request.turn_id.clone();
        let (interrupt, receiver) = watch::channel(false);
        let (sender, result) = watch::channel(OutcomeState::Pending);
        self.turns
            .try_send(Turn {
                request,
                interrupt: receiver,
                result: sender,
                permit,
            })
            .map_err(|_| HarnessError::SessionNotFound(self.id.to_string()))?;
        Ok(Arc::new(TurnTicket {
            id,
            interrupt,
            result,
        }))
    }

    async fn steer(
        &self,
        expected_turn_id: &TurnId,
        content: String,
    ) -> Result<TurnId, HarnessError> {
        let sender = self
            .steering
            .as_ref()
            .ok_or_else(|| HarnessError::Unsupported("ACP live steering".into()))?;
        if content.trim().is_empty() || content.trim_start().starts_with('/') {
            return Err(HarnessError::InvalidRequest(
                "Steering requires a non-command message".into(),
            ));
        }
        let (result, received) = oneshot::channel();
        sender
            .send(Steer {
                expected_turn: expected_turn_id.clone(),
                content,
                result,
            })
            .await
            .map_err(|_| operation("ACP session is closed"))?;
        received
            .await
            .map_err(|_| operation("ACP session stopped before steering"))??;
        Ok(expected_turn_id.clone())
    }

    fn termination(
        &self,
    ) -> Option<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>> {
        let closed = self.closed.clone();
        Some(Box::pin(async move {
            let _ = settle(closed).await;
        }))
    }

    async fn close(&self) -> Result<SessionCloseOutcome, HarnessError> {
        self.closing.send_replace(true);
        settle(self.closed.clone()).await
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.closing.send_replace(true);
    }
}

struct SessionClient {
    process: Process,
    agent_session: String,
    config: SessionConfig,
    next_id: u64,
    stream: StreamId,
    events: Arc<SequencedEventSink>,
    output: Option<OutputTool>,
}

pub(crate) struct Reply {
    pub(crate) status: CompletionStatus,
    pub(crate) text: String,
    pub(crate) structured_output: Option<Value>,
    pub(crate) failure: Option<HarnessError>,
}

impl Reply {
    pub(crate) fn cancelled() -> Self {
        Self {
            status: CompletionStatus::Cancelled,
            text: String::new(),
            structured_output: None,
            failure: None,
        }
    }
}

struct Actor {
    initial_instructions: Option<String>,
    client: SessionClient,
    steers: mpsc::Receiver<Steer>,
    correlation: EventCorrelation,
    controls: Arc<dyn ControlSink>,
}

enum PromptMode<'a> {
    Interactive(InteractivePrompt<'a>),
    OneShot(&'a Arc<dyn ControlSink>),
}

impl PromptMode<'_> {
    fn requires_output(&self) -> bool {
        match self {
            Self::Interactive(interactive) => interactive.structured,
            Self::OneShot(_) => true,
        }
    }
}

struct InteractivePrompt<'a> {
    initial_instructions: Option<String>,
    structured: bool,
    closing: &'a mut watch::Receiver<bool>,
    steers: &'a mut mpsc::Receiver<Steer>,
    controls: &'a Arc<dyn ControlSink>,
}

pub(crate) struct StartSession<'a> {
    pub(crate) process: Process,
    pub(crate) session_id: SessionId,
    pub(crate) stream_id: StreamId,
    pub(crate) initial_instructions: Option<String>,
    pub(crate) settings: &'a TurnSettings,
    pub(crate) session: AgentSession,
    pub(crate) events: Arc<dyn EventSink>,
    pub(crate) controls: Arc<dyn ControlSink>,
}

pub(crate) async fn start(
    request: StartSession<'_>,
) -> Result<Arc<dyn SessionHandle>, HarnessError> {
    let (turns, receiver) = mpsc::channel(1);
    let (steering, steers) = mpsc::channel(1);
    let (closing, close_receiver) = watch::channel(false);
    let (closed_sender, closed) = watch::channel(OutcomeState::Pending);
    let capabilities = request.session.capabilities;
    let provider_resume_id = capabilities
        .continues()
        .then(|| ProviderResumeId::new(request.session.id.clone()));
    let output_schema = request.session.output.as_ref().map(|o| o.schema().clone());
    let session_id = request.session_id;
    let events = Arc::new(SequencedEventSink::new(
        Arc::new(EventSequencer::default()),
        request.events,
    ));
    let mut actor = Actor {
        initial_instructions: request.initial_instructions,
        client: SessionClient {
            process: request.process,
            agent_session: request.session.id,
            config: request.session.config,
            next_id: 2,
            stream: request.stream_id,
            events,
            output: request.session.output,
        },
        steers,
        correlation: EventCorrelation {
            session_id: Some(session_id.clone()),
            thread_id: Some(ThreadId::new(session_id.as_str())),
            ..Default::default()
        },
        controls: request.controls,
    };

    if let Err(error) = actor
        .initialize(
            request.settings,
            request.session.initial_events,
            provider_resume_id.clone(),
        )
        .await
    {
        actor.client.release().await;
        return Err(error);
    }

    tokio::spawn(actor.run(receiver, close_receiver, closed_sender));
    Ok(Arc::new(Session {
        id: session_id,
        provider_resume_id,
        output_schema,
        turns,
        steering: capabilities.steering.then_some(steering),
        available: Arc::new(Semaphore::new(1)),
        closing,
        closed,
    }))
}

struct TurnExecution {
    status: CompletionStatus,
    result_text: Option<String>,
    structured_output: Option<Value>,
    failure: Option<HarnessError>,
    fatal: bool,
}

impl Actor {
    async fn initialize(
        &mut self,
        settings: &TurnSettings,
        initial_events: Vec<Event>,
        provider_resume_id: Option<ProviderResumeId>,
    ) -> Result<(), HarnessError> {
        self.client.apply_settings(settings).await?;
        self.client
            .emit(
                Event::SessionStarted(SessionStarted {
                    provider: "acp".into(),
                    model: self.client.config.current("model").map(str::to_owned),
                    provider_resume_id,
                    speed_tier_status: None,
                    tools: Vec::new(),
                }),
                UpdateSemantics::Snapshot,
                &self.correlation,
            )
            .await?;
        for event in initial_events {
            self.client
                .emit(event, UpdateSemantics::Snapshot, &self.correlation)
                .await?;
        }
        Ok(())
    }

    async fn next_steer(receiver: &mut mpsc::Receiver<Steer>) -> Steer {
        match receiver.recv().await {
            Some(steer) => steer,
            None => std::future::pending().await,
        }
    }

    async fn handle_idle_message(
        &mut self,
        message: Result<Value, HarnessError>,
    ) -> Result<(), HarnessError> {
        let message = message?;
        if message["method"] == "session/update" {
            let params = &message["params"];
            self.client.update_config(params);
            if params["sessionId"] == self.client.agent_session
                && let Some(event) = crate::acp::updates::session_snapshot(&params["update"])
            {
                return self
                    .client
                    .emit(event, UpdateSemantics::Snapshot, &self.correlation)
                    .await;
            }
        } else if message.get("method").is_some() && message.get("id").is_some() {
            return self.client.process.reject(&message["id"]).await;
        }
        Ok(())
    }

    async fn run(
        mut self,
        mut turns: mpsc::Receiver<Turn>,
        mut closing: watch::Receiver<bool>,
        closed: watch::Sender<OutcomeState<SessionCloseOutcome>>,
    ) {
        let mut failure = None;
        loop {
            tokio::select! {
                biased;
                turn = turns.recv() => {
                    let Some(turn) = turn else { break };
                    if let Err(error) = self.run_turn(turn, &mut closing).await {
                        failure = Some(error);
                        break;
                    }
                }
                steer = Self::next_steer(&mut self.steers) => {
                    let _ = steer.result.send(Err(operation("ACP turn is no longer active")));
                }
                _ = wait_for_signal(&mut closing) => break,
                message = self.client.process.read() => {
                    if let Err(error) = self.handle_idle_message(message).await {
                        let _ = self.client.emit(
                            Event::Error(DiagnosticEvent { message: error.to_string(), code: None }),
                            UpdateSemantics::Snapshot,
                            &self.correlation,
                        ).await;
                        failure = Some(error);
                        break;
                    }
                }
            }
        }
        self.finish(turns, failure, closed).await;
    }

    async fn finish(
        mut self,
        mut turns: mpsc::Receiver<Turn>,
        failure: Option<HarnessError>,
        closed: watch::Sender<OutcomeState<SessionCloseOutcome>>,
    ) {
        turns.close();
        if let Some(turn) = turns.recv().await {
            let mut stopping = watch::channel(true).1;
            let _ = self.run_turn(turn, &mut stopping).await;
        }
        self.client.release().await;
        let outcome = SessionCloseOutcome {
            status: if failure.is_some() {
                SessionCloseStatus::ProcessLost
            } else {
                SessionCloseStatus::Closed
            },
            error: failure.map(|error| error.to_string()),
        };
        let result = self
            .client
            .emit(
                Event::SessionClosed(outcome.clone()),
                UpdateSemantics::Snapshot,
                &self.correlation,
            )
            .await
            .map(|()| outcome);
        closed.send_replace(result.into());
    }

    async fn execute_turn(
        &mut self,
        turn: &mut Turn,
        correlation: &EventCorrelation,
        closing: &mut watch::Receiver<bool>,
    ) -> TurnExecution {
        if *closing.borrow() || *turn.interrupt.borrow() {
            return TurnExecution {
                status: CompletionStatus::Interrupted,
                result_text: None,
                structured_output: None,
                failure: None,
                fatal: false,
            };
        }

        let original_config = self.client.config.clone();
        let settings = tokio::select! {
            biased;
            _ = wait_for_signal(closing) => None,
            _ = wait_for_signal(&mut turn.interrupt) => None,
            result = self.client.apply_settings(&turn.request.settings) => Some(result),
        };

        match settings {
            None => TurnExecution {
                status: CompletionStatus::Interrupted,
                result_text: None,
                structured_output: None,
                failure: Some(operation(
                    "ACP session closed because a settings change was interrupted",
                )),
                fatal: true,
            },
            Some(Ok(())) => self.prompt_turn(turn, correlation, closing).await,
            Some(Err(error)) => {
                let fatal = !matches!(error, HarnessError::InvalidRequest(_))
                    || self.client.config != original_config;
                TurnExecution {
                    status: CompletionStatus::Failed,
                    result_text: None,
                    structured_output: None,
                    failure: Some(error),
                    fatal,
                }
            }
        }
    }

    async fn prompt_turn(
        &mut self,
        turn: &mut Turn,
        correlation: &EventCorrelation,
        closing: &mut watch::Receiver<bool>,
    ) -> TurnExecution {
        let mode = PromptMode::Interactive(InteractivePrompt {
            initial_instructions: self.initial_instructions.take(),
            structured: turn.request.output_schema.is_some(),
            closing,
            steers: &mut self.steers,
            controls: &self.controls,
        });
        match self
            .client
            .prompt(
                &turn.request.content,
                &mut turn.interrupt,
                correlation,
                mode,
            )
            .await
        {
            Ok(reply) => TurnExecution {
                status: reply.status,
                result_text: (reply.status == CompletionStatus::Completed).then_some(reply.text),
                structured_output: reply.structured_output,
                failure: reply.failure,
                fatal: false,
            },
            Err(error) => TurnExecution {
                status: CompletionStatus::Failed,
                result_text: None,
                structured_output: None,
                failure: Some(error),
                fatal: true,
            },
        }
    }

    async fn run_turn(
        &mut self,
        mut turn: Turn,
        closing: &mut watch::Receiver<bool>,
    ) -> Result<(), HarnessError> {
        let correlation = EventCorrelation {
            turn_id: Some(turn.request.turn_id.clone()),
            ..self.correlation.clone()
        };
        let started = Event::TurnStarted(TurnStarted {
            input_summary: None,
        });
        if let Err(error) = self
            .client
            .emit(started, UpdateSemantics::Snapshot, &correlation)
            .await
        {
            turn.result
                .send_replace(OutcomeState::Failed(error.clone()));
            return Err(error);
        }

        let execution = self.execute_turn(&mut turn, &correlation, closing).await;
        if let Some(error) = &execution.failure {
            let diagnostic = DiagnosticEvent {
                message: error.to_string(),
                code: None,
            };
            let event = if execution.fatal {
                Event::Error(diagnostic)
            } else {
                Event::Warning(diagnostic)
            };
            let _ = self
                .client
                .emit(event, UpdateSemantics::Snapshot, &correlation)
                .await;
        }

        let outcome = TurnOutcome {
            status: execution.status,
            result_text: execution.result_text,
            structured_output: execution.structured_output,
            usage: None,
            metrics: Default::default(),
            error: execution.failure.as_ref().map(ToString::to_string),
        };
        drop(turn.permit);
        let finished = Event::TurnFinished(outcome.clone());
        let delivered = self
            .client
            .emit(finished, UpdateSemantics::Snapshot, &correlation)
            .await;
        turn.result
            .send_replace(delivered.clone().map(|()| outcome).into());
        delivered?;
        execution
            .fatal
            .then_some(execution.failure)
            .flatten()
            .map_or(Ok(()), Err)
    }
}

impl SessionClient {
    async fn emit(
        &self,
        payload: Event,
        semantics: UpdateSemantics,
        correlation: &EventCorrelation,
    ) -> Result<(), HarnessError> {
        self.events
            .emit_payload(self.stream.clone(), correlation.clone(), payload, semantics)
            .await
    }

    async fn apply_settings(&mut self, settings: &TurnSettings) -> Result<(), HarnessError> {
        tokio::time::timeout(
            Duration::from_secs(10),
            self.config.apply(
                &mut self.process,
                &mut self.next_id,
                &self.agent_session,
                settings,
            ),
        )
        .await
        .map_err(|_| operation("ACP agent did not confirm its settings in time"))?
    }

    fn update_config(&mut self, params: &Value) {
        if params["sessionId"] != self.agent_session {
            return;
        }
        let update = &params["update"];
        match update["sessionUpdate"].as_str() {
            Some("config_option_update") => self.config.replace(update),
            Some("current_mode_update") => self.config.update_mode(update),
            _ => {}
        }
    }

    async fn write_prompt(
        &mut self,
        content: &str,
        instructions: Option<&str>,
    ) -> Result<u64, HarnessError> {
        self.next_id += 1;
        // ACP has no developer instruction field. Send the shared context as a
        // separate text block on the first prompt of this attachment, including resume.
        let mut prompt = Vec::new();
        if let Some(instructions) = instructions {
            prompt.push(json!({"type": "text", "text": instruction_block(instructions)}));
        }
        prompt.push(json!({"type": "text", "text": content}));
        self.process
            .write(json!({
                "jsonrpc":"2.0", "id": self.next_id, "method":"session/prompt",
                "params":{"sessionId": self.agent_session, "prompt": prompt}
            }))
            .await?;
        Ok(self.next_id)
    }

    async fn finish_prose(
        &self,
        text: &mut TextTracker,
        correlation: &EventCorrelation,
        status: CompletionStatus,
    ) -> Result<(), HarnessError> {
        if let Some((id, event)) = text.boundary(status) {
            let mut item = correlation.clone();
            item.item_id = Some(id);
            self.emit(Event::Text(event), UpdateSemantics::Snapshot, &item)
                .await?;
        }
        Ok(())
    }

    async fn prompt(
        &mut self,
        content: &str,
        interrupt: &mut watch::Receiver<bool>,
        correlation: &EventCorrelation,
        mode: PromptMode<'_>,
    ) -> Result<Reply, HarnessError> {
        let structured = mode.requires_output() && self.output.is_some();
        let mut exchange = Exchange::new(interrupt, correlation, mode);
        let instructions = exchange.instructions(structured);
        if structured {
            self.reset_submission();
        }

        let mut status = self
            .exchange(content, instructions.as_deref(), &mut exchange)
            .await?;
        let mut structured_output = None;
        let mut failure = None;

        if structured && status == CompletionStatus::Completed {
            structured_output = self.take_submission();
            if structured_output.is_none() {
                status = self.nudge(&mut exchange).await?;
                structured_output = self.take_submission();
            }
            if status == CompletionStatus::Completed && structured_output.is_none() {
                status = CompletionStatus::Failed;
                failure = Some(operation(
                    "ACP agent finished without submitting its answer through StructuredOutput",
                ));
            }
        }

        Ok(Reply {
            status,
            text: exchange.text.result(),
            structured_output,
            failure,
        })
    }

    async fn exchange(
        &mut self,
        content: &str,
        instructions: Option<&str>,
        exchange: &mut Exchange<'_, '_>,
    ) -> Result<CompletionStatus, HarnessError> {
        let latest = self.write_prompt(content, instructions).await?;
        let outcome = self.read_prompt(latest, exchange).await;

        if !matches!(outcome, Err(HarnessError::EventSink(_))) {
            let status = outcome
                .as_ref()
                .copied()
                .unwrap_or(CompletionStatus::Failed);
            let settlement = self
                .finish_prose(&mut exchange.text, exchange.correlation, status)
                .await;
            if outcome.is_ok() {
                settlement?;
            }
        }

        outcome
    }

    async fn nudge(
        &mut self,
        exchange: &mut Exchange<'_, '_>,
    ) -> Result<CompletionStatus, HarnessError> {
        let prompt = self
            .output
            .as_ref()
            .map_or_else(|| NUDGE.to_owned(), OutputTool::nudge_prompt);

        if let Some(thread_id) = exchange.correlation.thread_id.clone() {
            let mut item = exchange.correlation.clone();
            item.item_id = Some(ItemId::new(format!("nudge:{}", uuid::Uuid::new_v4())));
            let input = TurnInput {
                thread_id,
                run_id: item.run_id.clone(),
                content: prompt.clone(),
                provenance: TurnInputProvenance::System,
            };
            self.emit(Event::TurnInput(input), UpdateSemantics::Snapshot, &item)
                .await?;
        }

        self.exchange(&prompt, None, exchange).await
    }

    fn reset_submission(&self) {
        if let Some(output) = &self.output {
            output.reset();
        }
    }

    fn take_submission(&self) -> Option<Value> {
        self.output.as_ref().and_then(OutputTool::take)
    }

    async fn release(&mut self) {
        self.process.reap().await;
        if let Some(output) = self.output.take() {
            output.shutdown().await;
        }
    }

    async fn read_prompt(
        &mut self,
        latest: u64,
        exchange: &mut Exchange<'_, '_>,
    ) -> Result<CompletionStatus, HarnessError> {
        let Exchange {
            interrupt,
            correlation,
            mode,
            text,
        } = exchange;
        let correlation = *correlation;
        let (mut closing, mut steers, controls, cancel_status) = match mode {
            PromptMode::Interactive(interactive) => (
                Some(&mut *interactive.closing),
                Some(&mut *interactive.steers),
                interactive.controls,
                CompletionStatus::Interrupted,
            ),
            PromptMode::OneShot(controls) => (None, None, *controls, CompletionStatus::Cancelled),
        };
        let mut state = PromptState {
            latest,
            pending: HashSet::from([latest]),
            status: CompletionStatus::Completed,
            cancel_status,
            tool_calls: ToolCalls::default(),
            approval: crate::runtime::controls::ControlBroker::new("ACP", controls.clone()),
            deadline: None,
        };

        loop {
            tokio::select! {
                biased;
                _ = wait_for_signal(interrupt), if state.deadline.is_none() => {
                    self.begin_cancel(&mut state).await?;
                }
                _ = wait_optional_signal(closing.as_deref_mut()), if state.deadline.is_none() => {
                    self.begin_cancel(&mut state).await?;
                }
                _ = wait_until(state.deadline), if state.deadline.is_some() => {
                    return Err(operation("ACP agent did not acknowledge cancellation"));
                }
                Some(answer) = state.approval.next(), if !state.approval.is_empty() => {
                    let PendingApproval { rpc_id, options } = answer.pending.meta;
                    self.process.write(permission_response(
                        &rpc_id, &answer.pending.request, &options, answer.result.ok(),
                    )).await?;
                }
                steer = wait_optional_steer(steers.as_deref_mut()) => {
                    self.handle_steer(steer, &mut state, text, correlation).await?;
                }
                message = self.process.read() => {
                    if let Some(done) = self
                        .handle_prompt_message(message?, &mut state, text, correlation)
                        .await?
                    {
                        return Ok(done);
                    }
                }
            }
        }
    }

    async fn begin_cancel(&mut self, state: &mut PromptState) -> Result<(), HarnessError> {
        self.cancel(&mut state.approval).await?;
        state.deadline = Some(Instant::now() + Duration::from_secs(5));
        Ok(())
    }

    async fn handle_steer(
        &mut self,
        steer: Steer,
        state: &mut PromptState,
        text: &mut TextTracker,
        correlation: &EventCorrelation,
    ) -> Result<(), HarnessError> {
        if state.deadline.is_some() || correlation.turn_id.as_ref() != Some(&steer.expected_turn) {
            let _ = steer
                .result
                .send(Err(operation("ACP turn is no longer active")));
            return Ok(());
        }
        if !state.approval.is_empty() {
            let _ = steer
                .result
                .send(Err(operation("Answer the agent before steering")));
            return Ok(());
        }

        state.latest = self.write_prompt(&steer.content, None).await?;
        self.finish_prose(text, correlation, CompletionStatus::Completed)
            .await?;
        state.pending.insert(state.latest);
        let mut item = correlation.clone();
        item.item_id = Some(ItemId::new(format!("steer:{}", uuid::Uuid::new_v4())));
        let thread_id = item
            .thread_id
            .clone()
            .ok_or_else(|| operation("ACP interactive session missing thread id"))?;
        self.emit(
            Event::TurnInput(TurnInput {
                thread_id,
                run_id: None,
                content: steer.content,
                provenance: TurnInputProvenance::Human,
            }),
            UpdateSemantics::Snapshot,
            &item,
        )
        .await?;
        let _ = steer.result.send(Ok(()));
        Ok(())
    }

    async fn handle_prompt_message(
        &mut self,
        message: Value,
        state: &mut PromptState,
        text: &mut TextTracker,
        correlation: &EventCorrelation,
    ) -> Result<Option<CompletionStatus>, HarnessError> {
        if message.get("method").is_none()
            && let Some(id) = message["id"].as_u64()
            && state.pending.remove(&id)
        {
            let stop = response(message, "session/prompt")?;
            let completion = match stop["stopReason"].as_str() {
                Some("cancelled") => state.cancel_status,
                Some("end_turn" | "max_tokens" | "max_turn_requests" | "refusal") => {
                    CompletionStatus::Completed
                }
                _ => return Err(operation("ACP prompt returned an invalid stop reason")),
            };
            if id == state.latest {
                state.status = completion;
            }
            return Ok(state.pending.is_empty().then_some(state.status));
        }

        let params = &message["params"];
        match (message["method"].as_str(), message.get("id")) {
            (Some("session/update"), None) if params["sessionId"] == self.agent_session => {
                self.update_config(params);
                let payload = &params["update"];
                let events = state
                    .tool_calls
                    .update(payload)
                    .unwrap_or_else(|| update(payload).into_iter().collect());
                self.emit_updates(events, text, correlation).await?;
            }
            (Some("session/request_permission"), Some(rpc_id)) => {
                self.handle_permission_request((rpc_id, params), state, text, correlation)
                    .await?;
            }
            (Some(_), Some(id)) => self.process.reject(id).await?,
            _ => {}
        }
        Ok(None)
    }

    async fn handle_permission_request(
        &mut self,
        (rpc_id, params): (&Value, &Value),
        state: &mut PromptState,
        text: &mut TextTracker,
        correlation: &EventCorrelation,
    ) -> Result<(), HarnessError> {
        let same_session = params["sessionId"] == self.agent_session;
        let output_approval = self
            .output
            .as_ref()
            .filter(|_| state.deadline.is_none() && same_session)
            .and_then(|_| structured_output::approve(rpc_id, params));
        if let Some(output_approval) = output_approval {
            self.process.write(output_approval).await?;
        } else if state.deadline.is_none()
            && state.approval.is_empty()
            && same_session
            && let Some(request) = permission(params, correlation)
        {
            self.finish_prose(text, correlation, CompletionStatus::Completed)
                .await?;
            state.approval.start(
                request,
                PendingApproval {
                    rpc_id: rpc_id.clone(),
                    options: params["options"].clone(),
                },
            );
        } else {
            self.process.write(cancel_permission(rpc_id)).await?;
        }
        Ok(())
    }

    async fn emit_updates(
        &self,
        events: Vec<(Event, UpdateSemantics)>,
        text: &mut TextTracker,
        correlation: &EventCorrelation,
    ) -> Result<(), HarnessError> {
        for (event, semantics) in events {
            let mut item = correlation.clone();
            if let Event::Text(chunk) = &event {
                item.item_id = Some(text.push(&chunk.text));
            } else if let Event::ToolCall(call) = &event {
                item.tool_call_id = Some(call.tool_call_id.clone());
            } else if let Event::ToolOutput(output) = &event {
                item.tool_call_id = Some(output.tool_call_id.clone());
            }
            if item.tool_call_id.is_some() {
                self.finish_prose(text, correlation, CompletionStatus::Completed)
                    .await?;
            }
            self.emit(event, semantics, &item).await?;
        }
        Ok(())
    }

    async fn close(&mut self) {
        self.next_id += 1;
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            self.process.request(
                self.next_id,
                "session/close",
                json!({"sessionId": self.agent_session}),
            ),
        )
        .await;
    }

    async fn cancel(
        &mut self,
        approval: &mut crate::runtime::controls::ControlBroker<PendingApproval>,
    ) -> Result<(), HarnessError> {
        self.process.write(json!({
            "jsonrpc":"2.0", "method":"session/cancel", "params":{"sessionId":self.agent_session}
        })).await?;
        for pending in approval.drain() {
            let rpc_id = pending.meta.rpc_id;
            self.process.write(cancel_permission(&rpc_id)).await?;
        }
        Ok(())
    }
}

struct Exchange<'t, 'm> {
    interrupt: &'t mut watch::Receiver<bool>,
    correlation: &'t EventCorrelation,
    mode: PromptMode<'m>,
    text: TextTracker,
}

impl<'t, 'm> Exchange<'t, 'm> {
    fn new(
        interrupt: &'t mut watch::Receiver<bool>,
        correlation: &'t EventCorrelation,
        mode: PromptMode<'m>,
    ) -> Self {
        let text = match mode {
            PromptMode::Interactive(_) => TextTracker::segmented(),
            PromptMode::OneShot(_) => TextTracker::default(),
        };

        Self {
            interrupt,
            correlation,
            mode,
            text,
        }
    }

    fn instructions(&mut self, structured: bool) -> Option<String> {
        let session = match &mut self.mode {
            PromptMode::Interactive(interactive) => interactive.initial_instructions.take(),
            PromptMode::OneShot(_) => None,
        };
        let parts: Vec<&str> = session
            .as_deref()
            .into_iter()
            .chain(structured.then_some(INSTRUCTIONS))
            .collect();

        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }
}

struct PromptState {
    latest: u64,
    pending: HashSet<u64>,
    status: CompletionStatus,
    cancel_status: CompletionStatus,
    tool_calls: ToolCalls,
    approval: crate::runtime::controls::ControlBroker<PendingApproval>,
    deadline: Option<Instant>,
}

async fn wait_optional_signal(receiver: Option<&mut watch::Receiver<bool>>) {
    match receiver {
        Some(receiver) => wait_for_signal(receiver).await,
        None => std::future::pending().await,
    }
}

async fn wait_optional_steer(receiver: Option<&mut mpsc::Receiver<Steer>>) -> Steer {
    match receiver {
        Some(receiver) => Actor::next_steer(receiver).await,
        None => std::future::pending().await,
    }
}

async fn wait_until(deadline: Option<Instant>) {
    match deadline {
        Some(at) => sleep_until(at).await,
        None => std::future::pending().await,
    }
}

struct PendingApproval {
    rpc_id: Value,
    options: Value,
}
