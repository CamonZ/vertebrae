use std::{collections::BTreeMap, future::Future, path::PathBuf, pin::Pin, sync::Arc};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::session::{
    ControlRequestEnvelope, ControlResolution, HarnessCapabilities, HarnessEventV1,
    OutputVerbosity, PermissionMode, ProviderResumeId, RunId, RunOutcome, SessionCloseOutcome,
    SessionId, SpeedTier, StreamId, TurnId, TurnOutcome,
};

/// Portable, per-request behavior shared by provider adapters.
///
/// Provider-specific process paths, launch arguments, endpoints, credentials,
/// protocol clients, and permission plumbing belong in adapter constructor
/// configuration. They must not be tunneled through this type or its
/// `environment` field.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RequestConfig {
    /// Constrain this runtime to reading, without filesystem writes or tool approvals.
    /// The factory rejects adapters without support for this policy.
    #[serde(default)]
    pub read_only: bool,
    /// Constrain this runtime to reading, and to changing files in its working
    /// directory, without asking for approvals.
    /// The factory rejects adapters without support for this policy.
    #[serde(default)]
    pub files_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    /// Optional provider-neutral serving speed override. When unset, the
    /// provider's existing default behavior is preserved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_tier: Option<SpeedTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personality: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verbosity: Option<OutputVerbosity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    /// Additive instructions for the provider's developer/system layer.
    /// Adapters preserve their built-in instructions and merge this value
    /// through their native provider mechanism.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub developer_instructions: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub environment: BTreeMap<String, String>,
}

impl RequestConfig {
    /// Whether the runtime gets nothing that its agent or the user configured:
    /// no servers, plugins, hooks or approvals.
    pub fn locked_down(&self) -> bool {
        self.read_only || self.files_only
    }
}

/// How a started session enters its provider conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "source_id", rename_all = "snake_case")]
pub enum SessionMode {
    /// Start a new conversation.
    #[default]
    New,
    /// Continue the conversation, keeping its provider id.
    Resume(ProviderResumeId),
    /// Start a new conversation branched from the source, which is left
    /// unchanged and can be resumed or forked again.
    Fork(ProviderResumeId),
}

impl SessionMode {
    /// The existing conversation a resume or fork opens.
    pub fn source_id(&self) -> Option<&ProviderResumeId> {
        match self {
            Self::New => None,
            Self::Resume(id) | Self::Fork(id) => Some(id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StartSessionRequest {
    pub session_id: SessionId,
    pub stream_id: StreamId,
    #[serde(default)]
    pub mode: SessionMode,
    #[serde(default)]
    pub config: RequestConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SendTurnRequest {
    pub turn_id: TurnId,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    /// Session settings this turn changes before it runs.
    #[serde(default, skip_serializing_if = "TurnSettings::is_empty")]
    pub settings: TurnSettings,
}

/// Session settings a turn can change without leaving its conversation.
/// Adapters apply them inside the same native session, so history and the
/// provider resume id are kept. An unset field keeps the session's current
/// value; a successfully applied field also applies to later turns. Adapters
/// must confirm requested changes before submitting the prompt and must not
/// remember rejected changes as applied. Provider identity is fixed for a
/// session and is deliberately absent from this type.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_tier: Option<SpeedTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
}

impl TurnSettings {
    pub fn is_empty(&self) -> bool {
        self.model.is_none()
            && self.reasoning_effort.is_none()
            && self.permission_mode.is_none()
            && self.speed_tier.is_none()
    }

    /// The fields of `requested` that differ from these settings. Adapters
    /// keep the applied settings and send a provider only the changes.
    pub fn changes(&self, requested: &TurnSettings) -> TurnSettings {
        fn changed<T: Clone + PartialEq>(current: &Option<T>, requested: &Option<T>) -> Option<T> {
            requested
                .as_ref()
                .filter(|value| current.as_ref() != Some(*value))
                .cloned()
        }
        TurnSettings {
            speed_tier: changed(&self.speed_tier, &requested.speed_tier),
            model: changed(&self.model, &requested.model),
            reasoning_effort: changed(&self.reasoning_effort, &requested.reasoning_effort),
            permission_mode: changed(&self.permission_mode, &requested.permission_mode),
        }
    }

    /// Records `applied` over these settings; unset fields are kept.
    pub fn merge(&mut self, applied: TurnSettings) {
        if applied.speed_tier.is_some() {
            self.speed_tier = applied.speed_tier;
        }
        if applied.model.is_some() {
            self.model = applied.model;
        }
        if applied.reasoning_effort.is_some() {
            self.reasoning_effort = applied.reasoning_effort;
        }
        if applied.permission_mode.is_some() {
            self.permission_mode = applied.permission_mode;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunRequest {
    pub run_id: RunId,
    pub stream_id: StreamId,
    pub prompt: String,
    #[serde(default)]
    pub config: RequestConfig,
}

/// Provider-neutral input for one structured inference call. `state` and
/// `questions` are already resolved and validated by the workflow service.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StructuredInferenceRequest {
    pub run_id: RunId,
    pub stream_id: StreamId,
    pub state: Value,
    pub model: Option<String>,
    pub questions: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum HarnessError {
    #[error("harness is unavailable: {0}")]
    Unavailable(String),
    #[error("unsupported harness operation: {0}")]
    Unsupported(String),
    #[error("invalid harness request: {0}")]
    InvalidRequest(String),
    /// A resume or fork named a provider conversation this harness cannot
    /// find, for example one stored on another machine. Never answered by
    /// starting a new conversation.
    #[error("provider session not found: {0}")]
    SessionNotFound(String),
    #[error("harness operation failed: {0}")]
    Operation(String),
    #[error("event sink failed: {0}")]
    EventSink(String),
    #[error("control request failed: {0}")]
    Control(String),
}

#[async_trait]
pub trait EventSink: Send + Sync {
    /// Accepts an event for ordered delivery.
    ///
    /// `Ok` means the sink accepted the event; `Err` means it did not. Sinks
    /// must not accept an event and then report failure, because adapters use
    /// this result to preserve exactly-once lifecycle delivery.
    async fn emit(&self, event: HarnessEventV1) -> Result<(), HarnessError>;

    /// Waits until all events accepted by the sink before this call have
    /// reached their durable/live delivery boundary.
    ///
    /// Most live sinks do not have an additional asynchronous boundary, so
    /// the default is intentionally a no-op. Durable sinks may override this
    /// to drain an output queue. Keeping this operation on the neutral sink
    /// contract lets adapters acknowledge terminal lifecycle events without
    /// teaching them about persistence or provider-specific queues.
    async fn flush(&self) -> Result<(), HarnessError> {
        Ok(())
    }
}

#[async_trait]
pub trait ControlSink: Send + Sync {
    async fn request(
        &self,
        request: ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError>;
}

#[async_trait]
pub trait TurnHandle: Send + Sync {
    fn turn_id(&self) -> &TurnId;
    /// Requests interruption while another task may be awaiting the outcome.
    ///
    /// This applies equally to a turn waiting in an adapter queue and one that
    /// is already in flight. A successful request does not itself settle the
    /// handle: the adapter must still emit the turn's single `TurnFinished`
    /// event and make the same terminal outcome available through
    /// [`TurnHandle::await_outcome`]. Repeated calls must be safe and must not
    /// produce additional terminal events.
    async fn interrupt(&self) -> Result<(), HarnessError>;
    /// Waits for the terminal outcome of an accepted interactive turn.
    ///
    /// Before this future becomes ready, the adapter must have delivered
    /// exactly one `TurnFinished` event to the session's event sink. The event
    /// must be correlated with [`TurnHandle::turn_id`] and contain the same
    /// [`crate::session::CompletionStatus`] and outcome data returned here. This guarantee
    /// applies to completed, failed, interrupted, and cancelled turns.
    ///
    /// If the single terminal delivery attempt fails, this method returns that
    /// sink failure instead of making an outcome available.
    async fn await_outcome(&self) -> Result<TurnOutcome, HarnessError>;
}

#[async_trait]
pub trait SessionHandle: Send + Sync {
    fn session_id(&self) -> &SessionId;
    fn provider_resume_id(&self) -> Option<&ProviderResumeId>;
    /// Submits an interactive turn to the provider adapter.
    ///
    /// Returning `Ok` is the provider-neutral acceptance boundary and
    /// transfers responsibility for the complete lifecycle to the adapter. An
    /// accepted turn emits exactly one correlated `TurnStarted` followed by
    /// exactly one correlated `TurnFinished`. `TurnStarted` represents this
    /// adapter acceptance; a later provider request rejection is a `Failed`
    /// terminal outcome, not a rejected `send`. Returning `Err` rejects the
    /// turn and therefore creates no lifecycle events or handle for that
    /// request.
    ///
    /// Because adapters may dispatch asynchronously after returning the
    /// handle, failure to deliver `TurnStarted` is surfaced by
    /// `TurnHandle::await_outcome` as an event-sink error. Provider work and the
    /// matching terminal event must not begin after that start-delivery
    /// failure.
    async fn send(&self, request: SendTurnRequest) -> Result<Arc<dyn TurnHandle>, HarnessError>;
    /// Submit input to the expected active turn and return the turn that received it.
    /// Some providers may consume the input in a continuation after this turn.
    async fn steer(
        &self,
        _expected_turn_id: &TurnId,
        _content: String,
    ) -> Result<TurnId, HarnessError> {
        Err(HarnessError::Unsupported("live steering".into()))
    }

    /// Compact the current conversation without submitting a user prompt.
    /// Resolves only after provider completion; unsupported adapters reject it.
    async fn compact(&self) -> Result<(), HarnessError> {
        Err(HarnessError::Operation(
            "Manual compaction is unsupported".into(),
        ))
    }
    /// Observe termination without keeping the session handle alive or requesting shutdown.
    fn termination(&self) -> Option<Pin<Box<dyn Future<Output = ()> + Send>>> {
        None
    }
    async fn close(&self) -> Result<SessionCloseOutcome, HarnessError>;
}

#[async_trait]
pub trait RunHandle: Send + Sync {
    fn run_id(&self) -> &RunId;
    /// Cancels the run while another task may be awaiting its outcome.
    async fn cancel(&self) -> Result<(), HarnessError>;
    async fn await_outcome(&self) -> Result<RunOutcome, HarnessError>;
}

#[async_trait]
pub trait HarnessRuntime: Send + Sync {
    async fn capabilities(&self) -> Result<HarnessCapabilities, HarnessError>;

    async fn start_session(
        &self,
        request: StartSessionRequest,
        event_sink: Arc<dyn EventSink>,
        control_sink: Arc<dyn ControlSink>,
    ) -> Result<Arc<dyn SessionHandle>, HarnessError>;

    async fn run_once(
        &self,
        request: RunRequest,
        event_sink: Arc<dyn EventSink>,
        control_sink: Arc<dyn ControlSink>,
    ) -> Result<Arc<dyn RunHandle>, HarnessError>;

    async fn run_structured_inference(
        &self,
        _request: StructuredInferenceRequest,
        _event_sink: Arc<dyn EventSink>,
    ) -> Result<Arc<dyn RunHandle>, HarnessError> {
        Err(HarnessError::Unsupported(
            "structured inference is unsupported by this harness".into(),
        ))
    }
}

#[cfg(test)]
mod turn_settings_tests {
    use super::*;

    #[test]
    fn changes_keep_only_requested_values_that_differ() {
        let applied = TurnSettings {
            speed_tier: None,
            model: Some("opus".into()),
            reasoning_effort: Some("high".into()),
            permission_mode: Some(PermissionMode::Default),
        };
        let requested = TurnSettings {
            speed_tier: None,
            model: Some("opus".into()),
            reasoning_effort: None,
            permission_mode: Some(PermissionMode::Plan),
        };

        assert_eq!(
            applied.changes(&requested),
            TurnSettings {
                permission_mode: Some(PermissionMode::Plan),
                ..TurnSettings::default()
            }
        );
        assert!(applied.changes(&applied).is_empty());
    }

    #[test]
    fn merge_keeps_unset_fields() {
        let mut applied = TurnSettings {
            speed_tier: None,
            model: Some("opus".into()),
            reasoning_effort: Some("high".into()),
            permission_mode: None,
        };
        applied.merge(TurnSettings {
            model: Some("haiku".into()),
            ..TurnSettings::default()
        });

        assert_eq!(applied.model.as_deref(), Some("haiku"));
        assert_eq!(applied.reasoning_effort.as_deref(), Some("high"));
    }

    #[test]
    fn empty_settings_are_omitted_from_the_wire() {
        let request = SendTurnRequest {
            turn_id: TurnId::new("turn"),
            content: "hi".into(),
            output_schema: None,
            settings: TurnSettings::default(),
        };

        let json = serde_json::to_value(&request).unwrap();

        assert!(json.get("settings").is_none(), "{json}");
        assert_eq!(
            serde_json::from_value::<SendTurnRequest>(json).unwrap(),
            request
        );
    }
}
