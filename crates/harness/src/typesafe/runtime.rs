use std::sync::Arc;

use crate::runtime::{
    ChannelRunHandle, EventSequencer, OutcomeState, RunCancel, SequencedEventSink,
};
use async_trait::async_trait;
use tokio::sync::watch;
use vertebrae_core::session::{
    CompletionStatus, EventCorrelation, EventSink, HarnessCapabilities, HarnessError,
    HarnessEventPayloadV1, HarnessRuntime, ModelCapability, OutcomeMetrics, QuestionCapabilities,
    RunHandle, RunId, RunOutcome, RunRequest, SessionHandle, StartSessionRequest,
    StructuredInferenceRequest, ThreadId, TokenUsage, TurnInput, TurnInputProvenance, TurnUsage,
    UsageEvent,
};

use crate::typesafe::{
    DEFAULT_MODEL, SystemOneRequest, SystemOneResponse, TypeSafeClient, TypeSafeClientConfig,
    TypeSafeError,
};

/// A TypeSafe runtime exposes stateless System One judgments through the
/// provider-neutral structured inference boundary.
#[derive(Clone)]
pub(crate) struct TypeSafeRuntime {
    client: TypeSafeClient,
}

impl std::fmt::Debug for TypeSafeRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TypeSafeRuntime")
            .field("client", &self.client)
            .finish()
    }
}

impl TypeSafeRuntime {
    pub fn new(client: TypeSafeClient) -> Self {
        Self { client }
    }

    pub fn from_config(config: TypeSafeClientConfig) -> Result<Self, TypeSafeError> {
        TypeSafeClient::from_config(config).map(Self::new)
    }
}

#[async_trait]
impl HarnessRuntime for TypeSafeRuntime {
    async fn capabilities(&self) -> Result<HarnessCapabilities, HarnessError> {
        Ok(HarnessCapabilities {
            provider: "typesafe".into(),
            available: true,
            unavailable_reason: None,
            persistent_sessions: false,
            one_shot_runs: true,
            structured_inference: true,
            session_resumption: false,
            default_model: Some(DEFAULT_MODEL.into()),
            models: Vec::<ModelCapability>::new(),
            default_permission_mode: None,
            permission_modes: Vec::new(),
            approval_categories: Default::default(),
            questions: QuestionCapabilities::default(),
        })
    }

    async fn start_session(
        &self,
        _request: StartSessionRequest,
        _event_sink: Arc<dyn EventSink>,
        _control_sink: Arc<dyn vertebrae_core::session::ControlSink>,
    ) -> Result<Arc<dyn SessionHandle>, HarnessError> {
        Err(HarnessError::Unsupported(
            "TypeSafe only supports one-shot judgment runs; persistent sessions are unsupported"
                .into(),
        ))
    }

    async fn run_once(
        &self,
        _request: RunRequest,
        _event_sink: Arc<dyn EventSink>,
        _control_sink: Arc<dyn vertebrae_core::session::ControlSink>,
    ) -> Result<Arc<dyn RunHandle>, HarnessError> {
        Err(HarnessError::Unsupported(
            "TypeSafe requires the structured inference request API".into(),
        ))
    }

    async fn run_structured_inference(
        &self,
        request: StructuredInferenceRequest,
        event_sink: Arc<dyn EventSink>,
    ) -> Result<Arc<dyn RunHandle>, HarnessError> {
        let questions =
            serde_json::from_value(serde_json::to_value(request.questions).map_err(|error| {
                HarnessError::InvalidRequest(format!("invalid structured questions: {error}"))
            })?)
            .map_err(|error| {
                HarnessError::InvalidRequest(format!("invalid System One questions: {error}"))
            })?;
        let judgment = SystemOneRequest::for_model(
            request.state,
            request.model.unwrap_or_else(|| DEFAULT_MODEL.into()),
            questions,
        );
        judgment
            .validate()
            .map_err(|error| HarnessError::InvalidRequest(error.to_string()))?;
        let prompt = serde_json::to_string(&judgment)
            .map_err(|error| HarnessError::InvalidRequest(error.to_string()))?;
        let run_request = RunRequest {
            run_id: request.run_id,
            stream_id: request.stream_id,
            prompt,
            config: Default::default(),
        };
        self.start_judgment(run_request, judgment, event_sink)
    }
}

impl TypeSafeRuntime {
    fn start_judgment(
        &self,
        request: RunRequest,
        judgment: SystemOneRequest,
        event_sink: Arc<dyn EventSink>,
    ) -> Result<Arc<dyn RunHandle>, HarnessError> {
        let run_id = request.run_id.clone();
        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        let (outcome_tx, outcome_rx) = watch::channel(OutcomeState::Pending);
        let client = self.client.clone();

        tokio::spawn(async move {
            let sequenced =
                SequencedEventSink::new(Arc::new(EventSequencer::default()), event_sink);
            let state =
                match execute_run(&client, request, judgment, &sequenced, &mut cancel_rx).await {
                    Ok(outcome) => OutcomeState::Ready(outcome),
                    Err(error) => OutcomeState::Failed(error),
                };
            let _ = outcome_tx.send(state);
        });

        Ok(Arc::new(ChannelRunHandle {
            run_id,
            cancel: RunCancel::Signal(cancel_tx),
            outcome: outcome_rx,
            dropped: "TypeSafe run ended without an outcome",
        }))
    }
}

async fn execute_run(
    client: &TypeSafeClient,
    request: RunRequest,
    judgment: SystemOneRequest,
    sequenced: &SequencedEventSink,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<RunOutcome, HarnessError> {
    let thread_id = ThreadId::new(request.run_id.as_str());
    let correlation = EventCorrelation {
        thread_id: Some(thread_id.clone()),
        run_id: Some(request.run_id.clone()),
        ..EventCorrelation::default()
    };

    sequenced
        .emit_snapshot(
            request.stream_id.clone(),
            correlation.clone(),
            HarnessEventPayloadV1::TurnInput(TurnInput {
                thread_id,
                run_id: Some(request.run_id.clone()),
                content: request.prompt,
                provenance: TurnInputProvenance::Human,
            }),
        )
        .await?;

    let response = await_judgment(client, judgment, &request.run_id, cancel_rx).await;
    let outcome = match response.filter(|_| !*cancel_rx.borrow()) {
        None => cancelled_outcome(),
        Some(Ok(response)) => match successful_outcome(response) {
            Ok((outcome, usage)) => {
                sequenced
                    .emit_snapshot(
                        request.stream_id.clone(),
                        correlation.clone(),
                        HarnessEventPayloadV1::Usage(UsageEvent {
                            turn_delta: Some(usage),
                            session_snapshot: None,
                        }),
                    )
                    .await?;
                outcome
            }
            Err(error) => failed_outcome(error.to_string()),
        },
        Some(Err(error)) => failed_outcome(type_safe_error_message(&error)),
    };

    sequenced
        .emit_snapshot(
            request.stream_id,
            correlation,
            HarnessEventPayloadV1::RunFinished(outcome.clone()),
        )
        .await?;
    Ok(outcome)
}

async fn await_judgment(
    client: &TypeSafeClient,
    judgment: SystemOneRequest,
    run_id: &RunId,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Option<Result<SystemOneResponse, TypeSafeError>> {
    if *cancel_rx.borrow() {
        return None;
    }
    let request_for_cancel = judgment.clone();
    tokio::select! {
        biased;
        changed = cancel_rx.changed() => {
            if changed.is_ok() && *cancel_rx.borrow() {
                None
            } else {
                Some(client.system_one_correlated(request_for_cancel, Some(run_id)).await)
            }
        }
        response = client.system_one_correlated(judgment, Some(run_id)) => Some(response),
    }
}

fn cancelled_outcome() -> RunOutcome {
    RunOutcome {
        status: CompletionStatus::Cancelled,
        result_text: None,
        structured_output: None,
        usage: None,
        metrics: OutcomeMetrics::default(),
        error: None,
    }
}

fn successful_outcome(
    response: SystemOneResponse,
) -> Result<(RunOutcome, TurnUsage), HarnessError> {
    let structured_output = serde_json::to_value(response.answers).map_err(|error| {
        HarnessError::Operation(format!("failed to encode TypeSafe answers: {error}"))
    })?;
    let usage = TurnUsage {
        tokens: TokenUsage {
            input_tokens: response.usage.input_tokens,
            cached_input_tokens: 0,
            output_tokens: response.usage.output_tokens,
            reasoning_tokens: 0,
        },
        cost_microusd: 0,
    };
    Ok((
        RunOutcome {
            status: CompletionStatus::Completed,
            result_text: None,
            structured_output: Some(structured_output),
            usage: Some(usage.clone()),
            metrics: OutcomeMetrics::default(),
            error: None,
        },
        usage,
    ))
}

fn failed_outcome(error: String) -> RunOutcome {
    RunOutcome {
        status: CompletionStatus::Failed,
        result_text: None,
        structured_output: None,
        usage: None,
        metrics: OutcomeMetrics::default(),
        error: Some(error),
    }
}

fn type_safe_error_message(error: &TypeSafeError) -> String {
    let message = error.to_string();
    match error.request_id() {
        Some(request_id) => format!("{message} (request id: {request_id})"),
        None => message,
    }
}
