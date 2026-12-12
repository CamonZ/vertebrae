mod one_shot;
pub(crate) use one_shot::run_once;

use std::{collections::HashSet, sync::Arc, time::Duration};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
    time::{Instant, sleep_until},
};
use vertebrae_core::session::{
    CompletionStatus, ControlSink, DiagnosticEvent, EventCorrelation, EventSink, HarnessError,
    HarnessEventDraftV1, HarnessEventPayloadV1 as Event, ItemId, ProviderResumeId, SendTurnRequest,
    SessionCloseOutcome, SessionCloseStatus, SessionHandle, SessionId, SessionStarted, StreamId,
    ThreadId, TurnHandle, TurnId, TurnInput, TurnInputProvenance, TurnOutcome, TurnSettings,
    TurnStarted, UpdateSemantics,
};
use vertebrae_harness_runtime::{EventSequencer, SequencedEventSink};

use crate::{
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
    closed: watch::Receiver<Option<Result<SessionCloseOutcome, String>>>,
}

struct Steer {
    expected_turn: TurnId,
    content: String,
    result: oneshot::Sender<Result<(), HarnessError>>,
}

struct Turn {
    request: SendTurnRequest,
    interrupt: watch::Receiver<bool>,
    result: watch::Sender<Option<Result<TurnOutcome, String>>>,
    permit: OwnedSemaphorePermit,
}

struct TurnTicket {
    id: TurnId,
    interrupt: watch::Sender<bool>,
    result: watch::Receiver<Option<Result<TurnOutcome, String>>>,
}

async fn settle<T: Clone>(
    mut result: watch::Receiver<Option<Result<T, String>>>,
) -> Result<T, HarnessError> {
    loop {
        if let Some(result) = result.borrow_and_update().clone() {
            return result.map_err(operation);
        }
        result
            .changed()
            .await
            .map_err(|_| operation("ACP session stopped unexpectedly"))?;
    }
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
        let (sender, result) = watch::channel(None);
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

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(crate) async fn start(
    process: Process,
    session_id: SessionId,
    stream_id: StreamId,
    initial_instructions: Option<String>,
    settings: &TurnSettings,
    session: AgentSession,
    events: Arc<dyn EventSink>,
    controls: Arc<dyn ControlSink>,
) -> Result<Arc<dyn SessionHandle>, HarnessError> {
    let (turns, receiver) = mpsc::channel(1);
    let (steering, steers) = mpsc::channel(1);
    let (closing, close_receiver) = watch::channel(false);
    let (closed_sender, closed) = watch::channel(None);
    let provider_resume_id = session
        .capabilities
        .continues()
        .then(|| ProviderResumeId::new(session.id.clone()));
    let output_schema = session
        .output
        .as_ref()
        .map(|output| output.schema().clone());
    let mut actor = Actor {
        initial_instructions,
        client: SessionClient {
            process,
            agent_session: session.id,
            config: session.config,
            next_id: 2,
            stream: stream_id,
            events: Arc::new(SequencedEventSink::new(
                Arc::new(EventSequencer::default()),
                events,
            )),
            output: session.output,
        },
        steers,
        correlation: EventCorrelation {
            session_id: Some(session_id.clone()),
            thread_id: Some(ThreadId::new(session_id.as_str())),
            ..Default::default()
        },
        controls,
    };

    if let Err(error) = actor.client.apply_settings(settings).await {
        actor.client.release().await;
        return Err(error);
    }

    let started = actor
        .client
        .emit(
            Event::SessionStarted(SessionStarted {
                provider: "acp".into(),
                model: actor.client.config.current("model").map(str::to_owned),
                provider_resume_id: provider_resume_id.clone(),
                speed_tier_status: None,
                tools: Vec::new(),
            }),
            UpdateSemantics::Snapshot,
            &actor.correlation,
        )
        .await;
    if let Err(error) = started {
        actor.client.release().await;
        return Err(error);
    }
    for event in session.initial_events {
        if let Err(error) = actor
            .client
            .emit(event, UpdateSemantics::Snapshot, &actor.correlation)
            .await
        {
            actor.client.release().await;
            return Err(error);
        }
    }
    tokio::spawn(actor.run(receiver, close_receiver, closed_sender));
    Ok(Arc::new(Session {
        id: session_id,
        provider_resume_id,
        output_schema,
        turns,
        steering: session.capabilities.steering.then_some(steering),
        available: Arc::new(Semaphore::new(1)),
        closing,
        closed,
    }))
}

impl Actor {
    async fn next_steer(receiver: &mut mpsc::Receiver<Steer>) -> Steer {
        match receiver.recv().await {
            Some(steer) => steer,
            None => std::future::pending().await,
        }
    }

    #[expect(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn run(
        mut self,
        mut turns: mpsc::Receiver<Turn>,
        mut closing: watch::Receiver<bool>,
        closed: watch::Sender<Option<Result<SessionCloseOutcome, String>>>,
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
                    let result = match message {
                        Ok(message) if message["method"] == "session/update" => {
                            let params = &message["params"];
                            self.client.update_config(params);
                            if params["sessionId"] == self.client.agent_session
                                && let Some(event) = crate::updates::session_snapshot(&params["update"])
                            {
                                self.client.emit(event, UpdateSemantics::Snapshot, &self.correlation).await
                            } else {
                                Ok(())
                            }
                        }
                        Ok(message) if message.get("method").is_some() && message.get("id").is_some() => {
                            self.client.process.reject(&message["id"]).await
                        }
                        Ok(_) => Ok(()),
                        Err(error) => Err(error),
                    };
                    if let Err(error) = result {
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
            .map(|()| outcome)
            .map_err(|error| error.to_string());
        closed.send_replace(Some(result));
    }

    #[expect(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn run_turn(
        &mut self,
        mut turn: Turn,
        closing: &mut watch::Receiver<bool>,
    ) -> Result<(), HarnessError> {
        let correlation = EventCorrelation {
            turn_id: Some(turn.request.turn_id.clone()),
            ..self.correlation.clone()
        };
        if let Err(error) = self
            .client
            .emit(
                Event::TurnStarted(TurnStarted {
                    input_summary: None,
                }),
                UpdateSemantics::Snapshot,
                &correlation,
            )
            .await
        {
            turn.result.send_replace(Some(Err(error.to_string())));
            return Err(error);
        }

        let mut structured_output = None;
        let (status, result_text, failure, fatal) = if *closing.borrow() || *turn.interrupt.borrow()
        {
            (CompletionStatus::Interrupted, None, None, false)
        } else {
            let original_config = self.client.config.clone();
            let settings = tokio::select! {
                biased;
                _ = wait_for_signal(closing) => None,
                _ = wait_for_signal(&mut turn.interrupt) => None,
                result = self.client.apply_settings(&turn.request.settings) => Some(result),
            };
            match settings {
                None => (
                    CompletionStatus::Interrupted,
                    None,
                    Some(operation(
                        "ACP session closed because a settings change was interrupted",
                    )),
                    true,
                ),
                Some(Ok(())) => match self
                    .client
                    .prompt(
                        &turn.request.content,
                        &mut turn.interrupt,
                        &correlation,
                        PromptMode::Interactive(InteractivePrompt {
                            initial_instructions: self.initial_instructions.take(),
                            structured: turn.request.output_schema.is_some(),
                            closing,
                            steers: &mut self.steers,
                            controls: &self.controls,
                        }),
                    )
                    .await
                {
                    Ok(reply) => {
                        structured_output = reply.structured_output;
                        (
                            reply.status,
                            (reply.status == CompletionStatus::Completed).then_some(reply.text),
                            reply.failure,
                            false,
                        )
                    }
                    Err(error) => (CompletionStatus::Failed, None, Some(error), true),
                },
                Some(Err(error)) => {
                    let fatal = !matches!(error, HarnessError::InvalidRequest(_))
                        || self.client.config != original_config;
                    (CompletionStatus::Failed, None, Some(error), fatal)
                }
            }
        };
        if let Some(error) = &failure {
            let diagnostic = DiagnosticEvent {
                message: error.to_string(),
                code: None,
            };
            let _ = self
                .client
                .emit(
                    if fatal {
                        Event::Error(diagnostic)
                    } else {
                        Event::Warning(diagnostic)
                    },
                    UpdateSemantics::Snapshot,
                    &correlation,
                )
                .await;
        }
        let outcome = TurnOutcome {
            status,
            result_text,
            structured_output,
            usage: None,
            metrics: Default::default(),
            error: failure.as_ref().map(ToString::to_string),
        };
        drop(turn.permit);
        let delivered = self
            .client
            .emit(
                Event::TurnFinished(outcome.clone()),
                UpdateSemantics::Snapshot,
                &correlation,
            )
            .await;
        turn.result.send_replace(Some(
            delivered
                .as_ref()
                .map(|()| outcome)
                .map_err(ToString::to_string),
        ));
        delivered?;
        if fatal {
            failure.map_or(Ok(()), Err)
        } else {
            Ok(())
        }
    }
}

impl SessionClient {
    async fn emit(
        &self,
        payload: Event,
        semantics: UpdateSemantics,
        correlation: &EventCorrelation,
    ) -> Result<(), HarnessError> {
        let mut draft = HarnessEventDraftV1::new(self.stream.clone(), semantics, payload);
        draft.correlation = correlation.clone();
        self.events.emit(draft).await?;
        Ok(())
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

    #[expect(
        clippy::cognitive_complexity,
        clippy::expect_used,
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn read_prompt(
        &mut self,
        mut latest: u64,
        exchange: &mut Exchange<'_, '_>,
    ) -> Result<CompletionStatus, HarnessError> {
        let Exchange {
            interrupt,
            correlation,
            mode,
            text,
        } = exchange;
        let correlation = *correlation;
        let mut tool_calls = ToolCalls::default();
        let (mut closing, mut steers, controls, cancel_status) = match mode {
            PromptMode::Interactive(interactive) => (
                Some(&mut *interactive.closing),
                Some(&mut *interactive.steers),
                interactive.controls,
                CompletionStatus::Interrupted,
            ),
            PromptMode::OneShot(controls) => (None, None, *controls, CompletionStatus::Cancelled),
        };
        let mut pending = HashSet::from([latest]);
        let mut status = CompletionStatus::Completed;
        let mut approval = None;
        let mut deadline = None;
        loop {
            tokio::select! {
                biased;
                _ = wait_for_signal(interrupt), if deadline.is_none() => {
                    self.cancel(&mut approval).await?;
                    deadline = Some(Instant::now() + Duration::from_secs(5));
                }
                _ = async {
                    match closing.as_deref_mut() {
                        Some(closing) => wait_for_signal(closing).await,
                        None => std::future::pending().await,
                    }
                }, if deadline.is_none() => {
                    self.cancel(&mut approval).await?;
                    deadline = Some(Instant::now() + Duration::from_secs(5));
                }
                _ = async { sleep_until(deadline.expect("deadline set")).await }, if deadline.is_some() => {
                    return Err(operation("ACP agent did not acknowledge cancellation"));
                }
                answered = async {
                    let (_, _, _, receiver): &mut PendingApproval = approval.as_mut().expect("approval set");
                    receiver.await.ok().and_then(Result::ok)
                }, if approval.is_some() => {
                    let (rpc_id, request, options, _) = approval.take().expect("approval set");
                    self.process.write(permission_response(&rpc_id, &request, &options, answered)).await?;
                }
                steer = async {
                    match steers.as_deref_mut() {
                        Some(steers) => Actor::next_steer(steers).await,
                        None => std::future::pending().await,
                    }
                } => {
                    if deadline.is_some() || correlation.turn_id.as_ref() != Some(&steer.expected_turn) {
                        let _ = steer.result.send(Err(operation("ACP turn is no longer active")));
                    } else if approval.is_some() {
                        let _ = steer.result.send(Err(operation("Answer the agent before steering")));
                    } else {
                        latest = self.write_prompt(&steer.content, None).await?;
                        self.finish_prose(text, correlation, CompletionStatus::Completed).await?;
                        pending.insert(latest);
                        let mut item = correlation.clone();
                        item.item_id = Some(ItemId::new(format!("steer:{}", uuid::Uuid::new_v4())));
                        self.emit(Event::TurnInput(TurnInput {
                            thread_id: item.thread_id.clone().expect("interactive thread"),
                            run_id: None,
                            content: steer.content,
                            provenance: TurnInputProvenance::Human,
                        }), UpdateSemantics::Snapshot, &item).await?;
                        let _ = steer.result.send(Ok(()));
                    }
                }
                message = self.process.read() => {
                    let message = message?;
                    if message.get("method").is_none()
                        && let Some(id) = message["id"].as_u64()
                        && pending.remove(&id)
                    {
                        let stop = response(message, "session/prompt")?;
                        let completion = match stop["stopReason"].as_str() {
                            Some("cancelled") => cancel_status,
                            Some("end_turn" | "max_tokens" | "max_turn_requests" | "refusal") => CompletionStatus::Completed,
                            _ => return Err(operation("ACP prompt returned an invalid stop reason")),
                        };
                        if id == latest {
                            status = completion;
                        }
                        if pending.is_empty() {
                            return Ok(status);
                        }
                        continue;
                    }
                    let params = &message["params"];
                    match (message["method"].as_str(), message.get("id")) {
                        (Some("session/update"), None) if params["sessionId"] == self.agent_session => {
                            self.update_config(params);
                            let payload = &params["update"];
                            let events = tool_calls.update(payload)
                                .unwrap_or_else(|| update(payload).into_iter().collect());
                            self.emit_updates(events, text, correlation).await?;
                        }
                        (Some("session/request_permission"), Some(rpc_id)) => {
                            let output_approval = self
                                .output
                                .as_ref()
                                .filter(|_| deadline.is_none() && params["sessionId"] == self.agent_session)
                                .and_then(|_| structured_output::approve(rpc_id, params));
                            if let Some(output_approval) = output_approval {
                                self.process.write(output_approval).await?;
                            } else if deadline.is_none() && approval.is_none() && params["sessionId"] == self.agent_session
                                && let Some(request) = permission(params, correlation) {
                                self.finish_prose(text, correlation, CompletionStatus::Completed).await?;
                                let controls = controls.clone();
                                let control = request.clone();
                                let (sender, receiver) = oneshot::channel();
                                tokio::spawn(async move {
                                    let mut sender = sender;
                                    tokio::select! {
                                        _ = sender.closed() => {}
                                        resolution = controls.request(control) => { let _ = sender.send(resolution); }
                                    }
                                });
                                approval = Some((rpc_id.clone(), request, params["options"].clone(), receiver));
                            } else {
                                self.process.write(cancel_permission(rpc_id)).await?;
                            }
                        }
                        (Some(_), Some(id)) => self.process.reject(id).await?,
                        _ => {}
                    }
                }
            }
        }
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn emit_updates(
        &self,
        events: Vec<(Event, UpdateSemantics)>,
        text: &mut TextTracker,
        correlation: &EventCorrelation,
    ) -> Result<(), HarnessError> {
        for (event, semantics) in events {
            let mut item = correlation.clone();
            match &event {
                Event::Text(chunk) => item.item_id = Some(text.push(&chunk.text)),
                Event::ToolCall(call) => item.tool_call_id = Some(call.tool_call_id.clone()),
                Event::ToolOutput(output) => item.tool_call_id = Some(output.tool_call_id.clone()),
                _ => {}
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

    async fn cancel(&mut self, approval: &mut Option<PendingApproval>) -> Result<(), HarnessError> {
        self.process.write(json!({
            "jsonrpc":"2.0", "method":"session/cancel", "params":{"sessionId":self.agent_session}
        })).await?;
        if let Some((rpc_id, _, _, _)) = approval.take() {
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

type PendingApproval = (
    Value,
    vertebrae_core::session::ControlRequestEnvelope,
    Value,
    oneshot::Receiver<Result<vertebrae_core::session::ControlResolution, HarnessError>>,
);
