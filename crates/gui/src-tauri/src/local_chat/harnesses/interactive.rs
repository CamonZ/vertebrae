use super::{
    claude::args::resolve_requested_claude_model,
    codex,
    shared::{LocalChatControlSink, LocalChatHarnessEventSink},
    Error, Input, Kind, Provider, Runtime, Settings,
};
use crate::local_chat::{permissions::PermissionBridge, LocalChatProviderSelection};
use crate::telemetry;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, Weak},
};
use tracing::Instrument;
use vertebrae_core::{
    session::{
        HarnessError, HarnessRuntime, RequestConfig, SendTurnRequest, SessionHandle, SessionMode,
        SpeedTier, StartSessionRequest, TurnHandle, TurnId, TurnSettings,
    },
    AgentConfig, ProviderId,
};
use vertebrae_harness::{
    runtime::interrupt_close_and_await, HarnessFactoryConfig, HarnessRuntimeFactory,
    HarnessRuntimeOptions,
};
#[cfg(unix)]
type Socket = crate::local_chat::permissions::PermissionSocketGuard;
pub(super) struct Launch {
    runtime: Arc<dyn HarnessRuntime>,
    request: StartSessionRequest,
    #[cfg(unix)]
    pub(super) socket: Option<Socket>,
}
impl Launch {
    pub(super) fn new(
        runtime: Arc<dyn HarnessRuntime>,
        input: &Input,
        config: RequestConfig,
    ) -> Self {
        let id = input.backend_session_id.as_str();
        Self {
            runtime,
            request: StartSessionRequest {
                session_id: id.into(),
                stream_id: format!("local-chat:{id}").into(),
                mode: input
                    .provider_resume_id
                    .clone()
                    .map_or(SessionMode::New, |id| SessionMode::Resume(id.into())),
                config,
            },
            #[cfg(unix)]
            socket: None,
        }
    }
    pub(super) async fn build(
        mut factory: HarnessFactoryConfig,
        input: &Input,
        provider: ProviderId,
        mut config: RequestConfig,
    ) -> Result<Self, Error> {
        config.speed_tier = input.speed_tier.as_deref().and_then(SpeedTier::parse);
        config.developer_instructions = Some(input.developer_instructions());
        config.working_directory = config
            .working_directory
            .or_else(|| input.working_dir.as_ref().map(Into::into));
        let mut agent_config = AgentConfig {
            provider: Some(provider),
            model: config.model.clone(),
            reasoning_effort: config.reasoning_effort.clone(),
            permission_mode: input.permission_mode.clone(),
            ..Default::default()
        };
        if let Some(provider) = &input.provider {
            provider.apply(&mut factory, &mut agent_config);
        }
        let instance = HarnessRuntimeFactory::new(factory)
            .create_async(HarnessRuntimeOptions {
                agent_config,
                request_config: config,
            })
            .await
            .map_err(|e| failure(e, Error::StartFailed))?;
        Ok(Self::new(instance.runtime, input, instance.request_config))
    }
}
pub(super) fn failure(e: HarnessError, context: fn(String) -> Error) -> Error {
    match e {
        HarnessError::SessionNotFound(id) => Error::SessionNotFound(id),
        HarnessError::Unavailable(msg) => Error::SpawnFailed(msg),
        HarnessError::Operation(_)
        | HarnessError::Unsupported(_)
        | HarnessError::InvalidRequest(_)
        | HarnessError::EventSink(_)
        | HarnessError::Control(_) => context(e.to_string()),
    }
}
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
type Registry = Mutex<HashMap<String, Arc<InteractiveSession>>>;
#[derive(Default)]
pub(super) struct Sessions(Arc<Registry>);
enum SessionSlot {
    Reserved,
    Active(Arc<dyn SessionHandle>),
    Closing,
    Closed,
}
pub(super) struct InteractiveSession {
    registry: Weak<Registry>,
    slot: Mutex<SessionSlot>,
    turn: Mutex<Option<Arc<dyn TurnHandle>>>,
    events: Arc<LocalChatHarnessEventSink>,
    kind: Kind,
    bridge: PermissionBridge,
    traces: Mutex<HashMap<TurnId, telemetry::ClaudeInferenceTrace>>,
    provider: Option<LocalChatProviderSelection>,
    #[cfg(unix)]
    socket: Mutex<Option<Socket>>,
}
impl Sessions {
    pub(super) fn get(&self, id: &str) -> Result<Arc<InteractiveSession>, Error> {
        let session = lock(&self.0)
            .get(id)
            .cloned()
            .ok_or_else(|| Error::SessionNotFound(id.into()))?;
        session.handle()?;
        Ok(session)
    }
    fn reserve(
        &self,
        input: &Input,
        runtime: &Runtime,
        kind: Kind,
    ) -> Result<Arc<InteractiveSession>, Error> {
        let mut entries = lock(&self.0);
        let id = &input.backend_session_id;
        if entries.contains_key(id) {
            return Err(Error::SessionExists(id.clone()));
        }
        let session = Arc::new_cyclic(|weak| InteractiveSession {
            registry: Arc::downgrade(&self.0),
            slot: Mutex::new(SessionSlot::Reserved),
            turn: Mutex::default(),
            events: Arc::new(LocalChatHarnessEventSink::attached(
                id.clone(),
                kind,
                runtime,
                weak.clone(),
            )),
            kind,
            bridge: runtime.permission_bridge(),
            traces: Mutex::default(),
            provider: input.provider.clone(),
            #[cfg(unix)]
            socket: Mutex::default(),
        });
        entries.insert(id.clone(), session.clone());
        Ok(session)
    }
}
// Startup cancellation must release the id even when the factory is still pending.
struct Pending {
    session: Arc<InteractiveSession>,
    armed: bool,
}
impl Drop for Pending {
    fn drop(&mut self) {
        if self.armed {
            let session = self.session.clone();
            if session.handle().is_ok() {
                tokio::spawn(session.close());
            } else {
                session.terminal();
            }
        }
    }
}
pub(super) async fn start<P: Provider>(
    provider: &P,
    input: Input,
    runtime: Runtime,
) -> Result<(), Error> {
    let session = provider
        .sessions()
        .reserve(&input, &runtime, provider.kind())?;
    let mut pending = Pending {
        session: session.clone(),
        armed: true,
    };
    let result = async {
        let launch = provider.prepare(&input, &runtime).await?;
        session.activate(launch, runtime).await?;
        if let Some(prompt) = input.initial_prompt.filter(|p| !p.trim().is_empty()) {
            let settings = if session.kind == Kind::Acp {
                Settings {
                    model_id: input.model_id,
                    reasoning_effort: input.reasoning_effort,
                    speed_tier: input.speed_tier,
                    permission_mode: input.permission_mode.clone(),
                }
            } else {
                Settings::default()
            };
            session.clone().send(prompt, settings).await?;
        }
        Ok::<_, Error>(())
    }
    .await;
    if let Err(error) = &result {
        let _ = session.events.emit_error(error.to_string());
        if session.handle().is_ok() {
            let _ = session.clone().close().await;
        } else {
            session.terminal();
        }
    }
    pending.armed = false;
    result
}
impl InteractiveSession {
    pub(super) fn closed(&self) -> bool {
        matches!(*lock(&self.slot), SessionSlot::Closed)
    }
    pub(super) fn id(&self) -> &str {
        &self.events.backend_session_id
    }
    pub(super) fn handle(&self) -> Result<Arc<dyn SessionHandle>, Error> {
        if let SessionSlot::Active(handle) = &*lock(&self.slot) {
            Ok(handle.clone())
        } else {
            Err(Error::SessionNotFound(self.id().into()))
        }
    }
    async fn activate(self: &Arc<Self>, launch: Launch, runtime: Runtime) -> Result<(), Error> {
        #[cfg(unix)]
        {
            *lock(&self.socket) = launch.socket;
        }
        self.events.set_model(launch.request.config.model.clone());
        let controls = Arc::new(LocalChatControlSink(Arc::downgrade(self), runtime));
        let handle = launch
            .runtime
            .start_session(launch.request, self.events.clone(), controls)
            .await
            .map_err(|e| failure(e, Error::StartFailed))?;
        self.publish(handle).await
    }
    async fn publish(self: &Arc<Self>, handle: Arc<dyn SessionHandle>) -> Result<(), Error> {
        let termination = handle.termination();
        {
            let mut slot = lock(&self.slot);
            if matches!(*slot, SessionSlot::Reserved) {
                *slot = SessionSlot::Active(handle);
                if let Some(done) = termination {
                    let weak = Arc::downgrade(self);
                    tokio::spawn(async move {
                        done.await;
                        if let Some(session) = weak.upgrade() {
                            session.terminal();
                        }
                    });
                }
                return Ok(());
            }
        }
        interrupt_close_and_await(None, Some(handle)).await;
        Err(Error::StartFailed("Session closed during startup".into()))
    }
    pub(super) fn interrupted(&self) {
        let slot = lock(&self.slot);
        if matches!(*slot, SessionSlot::Active(_)) {
            self.deny();
        }
    }
    fn deny(&self) {
        self.bridge.fail_pending_permissions_for_session(
            self.id(),
            "Session or turn ended before permission was resolved",
        );
    }
    pub(super) fn terminal(&self) {
        let mut slot = lock(&self.slot);
        if matches!(*slot, SessionSlot::Active(_) | SessionSlot::Reserved) {
            *slot = SessionSlot::Closing;
            drop(slot);
            self.finish();
        }
    }
    fn finish(&self) {
        for mut trace in std::mem::take(&mut *lock(&self.traces)).into_values() {
            trace.finish();
        }

        self.deny();
        #[cfg(unix)]
        lock(&self.socket).take();
        *lock(&self.slot) = SessionSlot::Closed;
        if let Some(entries) = self.registry.upgrade() {
            lock(&entries).remove(self.id());
        }
    }
    pub(super) async fn close(self: Arc<Self>) -> Result<(), Error> {
        let handle = {
            let mut slot = lock(&self.slot);
            let SessionSlot::Active(handle) = &*slot else {
                return Err(Error::SessionNotFound(self.id().into()));
            };
            let handle = handle.clone();
            *slot = SessionSlot::Closing;
            handle
        };
        tokio::spawn(async move {
            self.deny();
            let turn = lock(&self.turn).take();
            let result = interrupt_close_and_await(turn, Some(handle)).await;
            self.finish();
            if result.close_timed_out {
                return Err(Error::StartFailed("Timed out closing session".into()));
            }
            result
                .close
                .transpose()
                .map(|_| ())
                .map_err(|e| failure(e, Error::StartFailed))
        })
        .await
        .map_err(|e| Error::StartFailed(e.to_string()))?
    }
    pub(super) async fn compact(self: Arc<Self>) -> Result<(), Error> {
        if self.kind != Kind::Codex {
            return Err(Error::SendFailed("Manual compaction is unsupported".into()));
        }
        if self
            .bridge
            .pending_harness_control_count_for_session(self.id())
            > 0
        {
            return Err(Error::SendFailed(
                "Resolve pending controls before compacting".into(),
            ));
        }
        match self.handle()?.compact().await {
            Ok(()) => Ok(()),
            Err(HarnessError::InvalidRequest(msg)) => Err(Error::SendFailed(msg)),
            Err(error) => {
                let cleanup = self.close().await;
                Err(Error::CompactionFailed(match cleanup {
                    Ok(()) => error.to_string(),
                    Err(e) => format!("{error}; session cleanup: {e}"),
                }))
            }
        }
    }
    pub(super) async fn interrupt(&self, expected: Option<&str>) -> Result<(), Error> {
        let turn = lock(&self.turn).clone();
        if self.kind == Kind::Claude && turn.is_none() && expected.is_some() {
            return Err(Error::SendFailed(
                "Claude turn handle is not available".into(),
            ));
        }
        if let Some(turn) = turn.filter(|t| expected.is_none_or(|id| t.turn_id().as_str() == id)) {
            turn.interrupt()
                .await
                .map_err(|e| failure(e, Error::SendFailed))?;
        }
        Ok(())
    }
    fn turn_settings(&self, s: Settings) -> Result<TurnSettings, Error> {
        let speed_tier = s.speed_tier.as_deref().and_then(SpeedTier::parse);
        if self.kind == Kind::Acp && s.speed_tier.is_some() && speed_tier.is_none() {
            return Err(Error::SendFailed("Unsupported ACP speed tier".into()));
        }
        let requested = s
            .model_id
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty());
        let model = match &self.provider {
            Some(p) => requested.and_then(|m| p.profile.resolve_model(&p.id, Some(m)).ok()),
            None => match self.kind {
                Kind::Claude => resolve_requested_claude_model(s.model_id, true).model_id,
                Kind::Codex => codex::explicit(requested).map(str::to_owned),
                Kind::Acp => s.model_id,
            },
        };
        let reasoning_effort = match self.kind {
            Kind::Codex => codex::explicit(s.reasoning_effort.as_deref()).map(str::to_owned),
            Kind::Claude => s
                .reasoning_effort
                .map(|e| e.trim().to_owned())
                .filter(|e| !e.is_empty()),
            Kind::Acp => s.reasoning_effort,
        };
        Ok(TurnSettings {
            model,
            speed_tier,
            reasoning_effort,
            permission_mode: s.permission_mode,
        })
    }
    pub(super) async fn send(
        self: Arc<Self>,
        content: String,
        settings: Settings,
    ) -> Result<(), Error> {
        let settings = self.turn_settings(settings)?;
        if self.kind == Kind::Codex {
            tokio::spawn(async move {
                if let Err(e) = self.submit(content, settings).await {
                    let _ = self.events.emit_error(e.to_string());
                }
            });
            return Ok(());
        }
        self.submit(content, settings).await
    }
    async fn submit(
        self: &Arc<Self>,
        content: String,
        settings: TurnSettings,
    ) -> Result<(), Error> {
        let handle = self.handle()?;
        let n = self.events.record_turn();
        let turn_id = TurnId::new(if self.kind == Kind::Codex {
            format!("{}:{n}", self.id())
        } else {
            uuid::Uuid::new_v4().to_string()
        });
        let span = self.trace(&turn_id, content.len());
        let turn = handle
            .send(SendTurnRequest {
                turn_id: turn_id.clone(),
                content,
                settings,
                output_schema: None,
            })
            .instrument(span.clone())
            .await;
        let status = if turn.is_ok() { "accepted" } else { "rejected" };
        if self.kind == Kind::Claude {
            telemetry::record_message_outcome("live_submission", status);
            span.record("send.outcome", status);
        }
        let turn = turn.map_err(|e| {
            self.finish_trace(&turn_id);
            failure(e, Error::SendFailed)
        })?;
        *lock(&self.turn) = Some(turn.clone());
        let session = self.clone();
        tokio::spawn(async move {
            let status = match turn.await_outcome().await {
                Ok(outcome) => super::shared::completion_status_name(&outcome.status),
                Err(e) => {
                    let _ = session.events.emit_error(e.to_string());
                    "error"
                }
            };
            if session.kind == Kind::Claude {
                telemetry::record_message_outcome("live_turn", status);
                span.record("turn.outcome", status);
                session.finish_trace(&turn_id);
            }
            let mut active = lock(&session.turn);
            if active.as_ref().is_some_and(|t| Arc::ptr_eq(t, &turn)) {
                active.take();
            }
        });
        Ok(())
    }
}

impl InteractiveSession {
    fn trace(&self, id: &TurnId, len: usize) -> tracing::Span {
        if self.kind != Kind::Claude
            || !telemetry::traces_enabled(
                vertebrae_sacrum_client::ObservabilitySubsystem::ClaudeCode,
            )
        {
            return tracing::Span::none();
        }
        let span = tracing::info_span!(target:"vertebrae.claude_code.local_chat","local_chat.send_message",session.id=self.id(),turn.id=%id,message.content_len=len,send.outcome=tracing::field::Empty,turn.outcome=tracing::field::Empty,inference.delta_count=tracing::field::Empty,inference.delta_events_dropped=tracing::field::Empty);
        lock(&self.traces).insert(
            id.clone(),
            telemetry::ClaudeInferenceTrace::new(span.clone()),
        );
        span
    }
    fn finish_trace(&self, id: &TurnId) {
        if let Some(mut trace) = lock(&self.traces).remove(id) {
            trace.finish()
        }
    }
    pub(super) fn observe(&self, e: &vertebrae_core::session::HarnessEventV1) {
        use vertebrae_core::session::{
            HarnessEventPayloadV1 as P, TurnInputProvenance, UpdateSemantics,
        };
        if self.kind != Kind::Claude {
            return;
        }
        let c = &e.correlation;
        let session_id = c.session_id.as_ref().map_or(self.id(), |id| id.as_str());
        let timestamp = &e.timestamp.to_rfc3339();
        if let P::TurnInput(input) = &e.payload {
            if input.provenance == TurnInputProvenance::Human {
                telemetry::record_message_received(
                    "live_connection",
                    session_id,
                    input.thread_id.as_str(),
                    c.turn_id.as_ref().map(TurnId::as_str),
                    e.provider_sequence.or(Some(e.sequence)),
                    Some(timestamp),
                    &input.content,
                );
            }
        }
        if let (UpdateSemantics::Delta, P::Text(text), Some(id)) =
            (e.semantics, &e.payload, &c.turn_id)
        {
            if let Some(trace) = lock(&self.traces).get_mut(id) {
                trace.record_text_delta(
                    telemetry::InferenceDelta {
                        event_id: e.event_id.as_str(),
                        stream_id: e.stream_id.as_str(),
                        sequence: e.sequence,
                        provider_sequence: e.provider_sequence,
                        timestamp,
                        session_id,
                        turn_id: id.as_str(),
                        thread_id: c.thread_id.as_ref().map(|i| i.as_str()),
                        run_id: c.run_id.as_ref().map(|i| i.as_str()),
                        item_id: c.item_id.as_ref().map(|i| i.as_str()),
                        tool_call_id: c.tool_call_id.as_ref().map(|i| i.as_str()),
                        parent_tool_call_id: c.parent_tool_call_id.as_ref().map(|i| i.as_str()),
                        provider_resume_id: c.provider_resume_id.as_ref().map(|i| i.as_str()),
                    },
                    &text.text,
                );
            }
        }
    }
}
#[cfg(test)]
mod tests;
