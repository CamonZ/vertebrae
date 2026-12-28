use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use vertebrae_core::{AgentConfig, ProviderId, ProviderProfile};
use vertebrae_harness::HarnessFactoryConfig;

use crate::events::LocalChatEventSink;
use crate::gate::LocalChatGateBinding;
use crate::permissions::PermissionBridge;
use crate::review::{ask_developer_instructions, LocalChatReviewContext, ReviewAsk};
use crate::worktree_delta::RecordingTap;
use crate::worktree_turns::TurnHold;
use vertebrae_core::PermissionMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum LocalChatHarnessKind {
    Claude,
    Codex,
    Acp,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatModelOption {
    pub id: String,
    pub label: String,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub supported_reasoning_effort_ids: Option<Vec<String>>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub supported_speed_tier_ids: Option<Vec<String>>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub supports_personality: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatSpeedTierOption {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatReasoningEffortOption {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatPermissionModeOption {
    pub id: PermissionMode,
    pub label: String,
    #[serde(default)]
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatPersonalityOption {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatHarnessInfo {
    pub harness: LocalChatHarnessKind,
    pub label: String,
    pub available: bool,
    pub unavailable_reason: Option<String>,
    pub default_model_id: Option<String>,
    pub models: Vec<LocalChatModelOption>,
    pub default_reasoning_effort: Option<String>,
    pub reasoning_efforts: Vec<LocalChatReasoningEffortOption>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub speed_tiers: Vec<LocalChatSpeedTierOption>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub permission_modes: Option<Vec<LocalChatPermissionModeOption>>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub personality_options: Option<Vec<LocalChatPersonalityOption>>,
    pub supports_resume: bool,
}

/// A provider choice in the local chat picker. Built-in providers reuse their
/// harness's model catalog; custom providers list exactly their configured
/// models.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatProviderInfo {
    pub id: String,
    pub label: String,
    pub harness: LocalChatHarnessKind,
    pub custom: bool,
    pub available: bool,
    pub unavailable_reason: Option<String>,
    /// `None` means "use the harness's model catalog".
    pub models: Option<Vec<LocalChatModelOption>>,
    pub default_model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub discovered: Option<LocalChatHarnessInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub supports_steering: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatHarnessCatalog {
    pub default_harness: LocalChatHarnessKind,
    pub harnesses: Vec<LocalChatHarnessInfo>,
    pub default_provider: String,
    pub providers: Vec<LocalChatProviderInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct CreateLocalChatSessionInput {
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub discussion: bool,
    pub harness: LocalChatHarnessKind,
    pub backend_session_id: String,
    /// Persistent chat session this runtime serves; Vertebrae-owned
    /// records such as tool-call annotations are keyed by it.
    pub chat_session_id: String,
    /// Explicit Sacrum project ID that owns this chat session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub project_id: Option<String>,
    /// Git worktree whose per-tool-call changes are recorded: the project
    /// root or one of its worktrees. Absent leaves recording off.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub recording_worktree: Option<String>,
    /// Intended branch from the persisted association. Missing or detached
    /// associations do not record; this is never inferred again on resume.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub recording_branch: Option<String>,
    pub working_dir: Option<String>,
    pub initial_prompt: Option<String>,
    pub provider_resume_id: Option<String>,
    pub model_id: Option<String>,
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub speed_tier: Option<String>,
    pub permission_mode: Option<PermissionMode>,
    pub personality: Option<String>,
    /// Provider ID selected in the picker. Absent or built-in IDs use the
    /// harness's built-in provider; custom IDs must be configured in
    /// config.toml for `harness`.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub provider_id: Option<String>,
    /// Waiting `human_input` gate this chat resolves. New sessions append
    /// the gate protocol to their developer instructions, and the bound
    /// submission runs without an interactive permission prompt.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub gate: Option<LocalChatGateBinding>,
    /// The review of a branch this chat was opened over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub review: Option<LocalChatReviewContext>,
    /// In a discussion of a review: the first prompt asks for a change of the
    /// branch's files, and is all this session is for.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub edit: bool,
}

/// The composer's settings for one turn of a live session. Each harness
/// applies the ones that changed inside the same conversation; unset fields
/// keep the session's current value.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatTurnSettings {
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub speed_tier: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub model_id: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub permission_mode: Option<PermissionMode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalChatProviderSelection {
    pub(crate) id: ProviderId,
    pub(crate) profile: ProviderProfile,
}

impl LocalChatProviderSelection {
    pub(crate) fn apply(
        &self,
        factory_config: &mut HarnessFactoryConfig,
        agent_config: &mut AgentConfig,
    ) {
        agent_config.provider = Some(self.id.clone());
        factory_config
            .provider_profiles
            .insert(self.id.clone(), self.profile.clone());
    }

    /// Use the requested model when the provider lists it; otherwise fall
    /// back to the provider's default model with a warning.
    pub(crate) fn resolve_model(&self, requested: Option<&str>) -> (String, Option<String>) {
        let fallback = || {
            self.profile
                .resolve_model(&self.id, None)
                .unwrap_or_default()
        };
        match requested.map(str::trim).filter(|model| !model.is_empty()) {
            None => (fallback(), None),
            Some(model) => match self.profile.resolve_model(&self.id, Some(model)) {
                Ok(model) => (model, None),
                Err(_) => {
                    let fallback = fallback();
                    let warning = format!(
                        "Model '{}' is not configured for provider '{}'; using '{}'.",
                        model.escape_default(),
                        self.id,
                        fallback
                    );
                    (fallback, Some(warning))
                }
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessCreateSessionInput {
    pub discussion: bool,
    pub backend_session_id: String,
    pub working_dir: Option<String>,
    pub initial_prompt: Option<String>,
    pub provider_resume_id: Option<String>,
    pub model_id: Option<String>,
    pub reasoning_effort: Option<String>,
    pub speed_tier: Option<String>,
    pub permission_mode: Option<PermissionMode>,
    pub personality: Option<String>,
    pub provider: Option<LocalChatProviderSelection>,
    pub provider_id: Option<String>,
    pub gate: Option<LocalChatGateBinding>,
    pub review: Option<LocalChatReviewContext>,
    /// Set for a discussion a review owns, whose agent only reads unless this
    /// is an edit.
    pub ask: Option<ReviewAsk>,
}

impl CreateLocalChatSessionInput {
    pub(crate) fn into_harness_input(
        self,
        provider: Option<LocalChatProviderSelection>,
        ask: Option<ReviewAsk>,
    ) -> HarnessCreateSessionInput {
        HarnessCreateSessionInput {
            discussion: self.discussion,
            backend_session_id: self.backend_session_id,
            working_dir: self.working_dir,
            initial_prompt: self.initial_prompt,
            provider_resume_id: self.provider_resume_id,
            model_id: self.model_id,
            reasoning_effort: self.reasoning_effort,
            speed_tier: self.speed_tier,
            permission_mode: self.permission_mode,
            personality: self.personality,
            provider,
            provider_id: self.provider_id,
            gate: self.gate,
            review: self.review,
            ask,
        }
    }
}

impl HarnessCreateSessionInput {
    pub(crate) fn developer_instructions(&self) -> String {
        if let Some(ask) = &self.ask {
            ask_developer_instructions(ask)
        } else if self.discussion {
            super::discussion_developer_instructions()
        } else {
            super::session_developer_instructions(self.gate.as_ref(), self.review.as_ref())
        }
    }
}

#[cfg(test)]
pub(crate) fn generated_chat_input(tc: &hegel::TestCase) -> HarnessCreateSessionInput {
    use hegel::generators as gs;

    let optional = |values: &[&str]| {
        tc.draw(gs::optional(gs::sampled_from(values)))
            .map(str::to_owned)
    };

    HarnessCreateSessionInput {
        discussion: false,
        backend_session_id: "backend-launch".into(),
        working_dir: optional(&["/tmp/project", "/tmp/project-worktree"]),
        initial_prompt: optional(&["Why is this here?"]),
        provider_resume_id: optional(&["resume-1"]),
        model_id: optional(&["opus", "sonnet", "gpt-test"]),
        reasoning_effort: optional(&["low", "high"]),
        speed_tier: optional(&["fast"]),
        permission_mode: tc.draw(gs::optional(gs::sampled_from(
            &[
                PermissionMode::Default,
                PermissionMode::AcceptEdits,
                PermissionMode::BypassPermissions,
                PermissionMode::DontAsk,
                PermissionMode::Plan,
                PermissionMode::Auto,
            ][..],
        ))),
        personality: optional(&["pragmatic"]),
        provider: None,
        provider_id: None,
        gate: None,
        review: None,
        ask: None,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, thiserror::Error, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum LocalChatSessionError {
    #[error("Session already exists: {0}")]
    SessionExists(String),
    #[error("Session not found: {0}")]
    SessionNotFound(String),
    #[error("Failed to send message: {0}")]
    SendFailed(String),
    #[error("Compaction failed; the live session was released: {0}")]
    CompactionFailed(String),
    #[error("Failed to spawn local chat session: {0}")]
    SpawnFailed(String),
    #[error("Failed to start local chat session: {0}")]
    StartFailed(String),
    #[error("Local chat harness is unavailable: {harness:?}")]
    UnavailableHarness {
        harness: LocalChatHarnessKind,
        reason: Option<String>,
    },
    #[error("Unsupported local chat harness: {0:?}")]
    UnsupportedHarness(LocalChatHarnessKind),
    #[error("Invalid chat session id: {0}")]
    InvalidChatSessionId(String),
    #[error("Invalid recording worktree: {0}")]
    InvalidRecordingWorktree(String),
    #[error("The model's run failed: {0}")]
    RunFailed(String),
    #[error("The model's run was stopped")]
    RunStopped {},
}

/// One read-only run outside any chat: the model reads the working
/// directory, follows `instructions`, and answers `prompt` with a value of
/// `output_schema`'s shape.
#[derive(Debug, Clone, PartialEq)]
pub struct StructuredRunInput {
    pub working_dir: std::path::PathBuf,
    pub provider: Option<LocalChatProviderSelection>,
    pub model_id: Option<String>,
    pub reasoning_effort: Option<String>,
    pub instructions: String,
    pub prompt: String,
    pub output_schema: serde_json::Value,
    pub timeout: std::time::Duration,
    pub progress: RunProgressSink,
    pub stop: RunStop,
}

/// What a structured run is doing, for whoever waits on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct RunProgress {
    /// Tools the model has called so far.
    pub tools: u32,
    /// What it is doing now: the last tool's summary, thinking or writing.
    pub activity: RunActivity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RunActivity {
    Starting,
    Tool { summary: String },
    Thinking,
    Writing,
}

/// Where a structured run reports its progress; nowhere by default.
#[derive(Clone, Default)]
pub struct RunProgressSink(Option<std::sync::Arc<dyn Fn(RunProgress) + Send + Sync>>);

impl RunProgressSink {
    pub fn new(report: impl Fn(RunProgress) + Send + Sync + 'static) -> Self {
        Self(Some(std::sync::Arc::new(report)))
    }

    pub(crate) fn report(&self, progress: RunProgress) {
        if let Some(report) = &self.0 {
            report(progress);
        }
    }
}

impl std::fmt::Debug for RunProgressSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "RunProgressSink(reported)"
        } else {
            "RunProgressSink(none)"
        })
    }
}

/// Sinks are not compared: two inputs are equal when they ask the same run.
impl PartialEq for RunProgressSink {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

/// Stops a structured run: once stopped, a run not yet started does not
/// start, and a running one is cancelled. Clones stop the same run.
#[derive(Clone, Debug, Default)]
pub struct RunStop(std::sync::Arc<tokio::sync::watch::Sender<bool>>);

impl RunStop {
    pub fn stop(&self) {
        self.0.send_replace(true);
    }

    /// Whether `other` stops the same run.
    pub(crate) fn same(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn is_stopped(&self) -> bool {
        *self.0.borrow()
    }

    /// Resolves once the run is stopped.
    pub async fn stopped(&self) {
        let mut seen = self.0.subscribe();
        let _ = seen.wait_for(|stopped| *stopped).await;
    }
}

/// Stops are not compared, as sinks are not.
impl PartialEq for RunStop {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

pub type PermissionEventEmitter = std::sync::Arc<
    dyn Fn(crate::events::PermissionRequestEvent) -> Result<(), String> + Send + Sync,
>;

type ExitCallback = std::sync::Arc<std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>>;

#[derive(Clone)]
pub struct LocalChatRuntime {
    permission_emitter: Option<PermissionEventEmitter>,
    event_sink: LocalChatEventSink,
    permission_bridge: PermissionBridge,
    recording: RecordingTap,
    /// What its session's turns hold while they run.
    pub(crate) turn_hold: TurnHold,
    pub(crate) delivery_owner:
        std::sync::Arc<std::sync::OnceLock<crate::actor::ConversationHandle>>,
    on_exit: ExitCallback,
}

impl LocalChatRuntime {
    pub fn new(
        event_sink: LocalChatEventSink,
        permission_emitter: PermissionEventEmitter,
        permission_bridge: PermissionBridge,
    ) -> Self {
        Self {
            permission_emitter: Some(permission_emitter),
            event_sink,
            permission_bridge,
            recording: RecordingTap::default(),
            turn_hold: TurnHold::default(),
            delivery_owner: Default::default(),
            on_exit: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }

    /// This runtime, keeping its session's events back until the session
    /// is given a chat and they are released.
    pub(crate) fn holding_events(mut self) -> Self {
        self.event_sink = self.event_sink.holding();
        self
    }

    #[cfg(test)]
    pub(crate) fn for_tests(event_sink: LocalChatEventSink, recording: RecordingTap) -> Self {
        Self {
            permission_emitter: None,
            event_sink,
            permission_bridge: PermissionBridge::new(),
            recording,
            turn_hold: TurnHold::default(),
            delivery_owner: Default::default(),
            on_exit: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }

    #[cfg(test)]
    pub(crate) fn inert_for_tests() -> Self {
        Self {
            permission_emitter: None,
            event_sink: LocalChatEventSink::inert_for_tests(),
            permission_bridge: PermissionBridge::new(),
            recording: RecordingTap::default(),
            turn_hold: TurnHold::default(),
            delivery_owner: Default::default(),
            on_exit: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }

    #[cfg(test)]
    pub(crate) fn inert_with_permission_bridge_for_tests(
        permission_bridge: PermissionBridge,
    ) -> Self {
        Self {
            permission_emitter: None,
            event_sink: LocalChatEventSink::inert_for_tests(),
            permission_bridge,
            recording: RecordingTap::default(),
            turn_hold: TurnHold::default(),
            delivery_owner: Default::default(),
            on_exit: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }

    pub fn permission_emitter(&self) -> Option<PermissionEventEmitter> {
        self.permission_emitter.clone()
    }

    pub fn event_sink(&self) -> LocalChatEventSink {
        self.event_sink.clone()
    }

    #[cfg(test)]
    pub(crate) fn capturing_for_tests() -> (
        Self,
        std::sync::Arc<std::sync::Mutex<Vec<crate::LocalChatEvent>>>,
    ) {
        let (event_sink, events) = LocalChatEventSink::capturing_for_tests();
        (
            Self {
                permission_emitter: None,
                event_sink,
                permission_bridge: PermissionBridge::new(),
                recording: RecordingTap::default(),
                turn_hold: TurnHold::default(),
                delivery_owner: Default::default(),
                on_exit: std::sync::Arc::new(std::sync::Mutex::new(None)),
            },
            events,
        )
    }

    pub(crate) fn permission_bridge(&self) -> PermissionBridge {
        self.permission_bridge.clone()
    }

    /// Tap the shared projection forwards tool boundaries to; the manager
    /// starts and stops the recorder behind it.
    pub(crate) fn recording(&self) -> RecordingTap {
        self.recording.clone()
    }

    pub(crate) fn set_on_exit(&self, callback: impl FnOnce() + Send + 'static) {
        *self
            .on_exit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(callback));
    }

    pub(crate) fn clear_on_exit(&self) {
        *self
            .on_exit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    pub fn notify_exit(&self) {
        let callback = self
            .on_exit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(callback) = callback {
            callback();
        }
    }
}

#[async_trait]
pub trait LocalChatHarness: Send + Sync {
    fn kind(&self) -> LocalChatHarnessKind;

    async fn info(&self) -> LocalChatHarnessInfo;

    /// Gets ready whatever this harness can have ready before the first
    /// session asks for it. The caller owns the task this runs on.
    async fn prewarm(&self) {}

    /// Whether starting a session before its first turn spares that turn a
    /// slow start, and leaves nothing behind when the turn never comes.
    fn starts_sessions_ahead(&self) -> bool {
        false
    }

    async fn catalog_entries(
        &self,
    ) -> Result<(LocalChatHarnessInfo, Vec<LocalChatProviderInfo>), LocalChatSessionError> {
        Ok((self.info().await, Vec::new()))
    }

    async fn create_session(
        &self,
        input: HarnessCreateSessionInput,
        runtime: LocalChatRuntime,
    ) -> Result<(), LocalChatSessionError>;

    async fn send_message(
        &self,
        backend_session_id: &str,
        content: &str,
        settings: LocalChatTurnSettings,
    ) -> Result<(), LocalChatSessionError>;

    async fn steer_turn(
        &self,
        _backend_session_id: &str,
        _expected_turn_id: &str,
        _content: String,
    ) -> Result<String, LocalChatSessionError> {
        Err(LocalChatSessionError::SendFailed(
            "Live steering is unavailable".into(),
        ))
    }

    async fn compact_session(
        &self,
        _backend_session_id: &str,
    ) -> Result<(), LocalChatSessionError> {
        Err(LocalChatSessionError::SendFailed(
            "Manual compaction is unsupported".into(),
        ))
    }

    async fn close_session(&self, backend_session_id: &str) -> Result<(), LocalChatSessionError>;

    /// Interrupt the session's in-flight turn, keeping the session open for
    /// later turns. Succeeds without effect when no turn is running.
    async fn interrupt_turn(
        &self,
        backend_session_id: &str,
        _expected_turn_id: Option<&str>,
    ) -> Result<(), LocalChatSessionError>;

    async fn has_session(&self, backend_session_id: &str) -> bool;

    /// Run once, read-only, and return the answer in the requested shape.
    /// A harness without structured output cannot.
    async fn run_structured(
        &self,
        _input: StructuredRunInput,
    ) -> Result<serde_json::Value, LocalChatSessionError> {
        Err(LocalChatSessionError::UnsupportedHarness(self.kind()))
    }
}

#[cfg(test)]
mod tests {
    use super::RunStop;

    #[tokio::test]
    async fn a_stop_reaches_every_clone_waiting_before_or_after() {
        let stop = RunStop::default();
        let clone = stop.clone();
        assert!(stop.same(&clone));
        assert!(!stop.same(&RunStop::default()));
        let waiting = tokio::spawn(async move { clone.stopped().await });
        tokio::task::yield_now().await;
        stop.stop();
        waiting.await.unwrap();
        // Already stopped: resolves at once.
        stop.stopped().await;
    }
}
