use super::{
    shared::{LocalChatControlSink, LocalChatHarnessEventSink},
    Error, Input, Policy, Provider, Runtime, Settings,
};
use crate::{
    permissions::PermissionBridge, worktree_turns::EditOutcome, LocalChatProviderSelection,
};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, Weak,
    },
};
use tokio::{
    sync::{oneshot, Notify},
    task::JoinHandle,
};
use tracing::Instrument;
use vertebrae_core::{
    session::{
        CompletionStatus, HarnessError, HarnessRuntime, RequestConfig, SendTurnRequest,
        SessionHandle, SessionMode, SpeedTier, StartSessionRequest, TurnHandle, TurnId,
        TurnOutcome, TurnSettings,
    },
    AgentConfig, ProviderId,
};
use vertebrae_harness::{
    runtime::interrupt_close_and_await, HarnessFactoryConfig, HarnessRuntimeFactory,
    HarnessRuntimeOptions,
};

pub(super) trait SessionObserver: Send + Sync {
    fn trace(&self, session_id: &str, id: &TurnId, len: usize) -> tracing::Span;
    fn submitted(&self, span: &tracing::Span, status: &'static str);
    fn settled(&self, span: &tracing::Span, status: &'static str);
    fn finish_trace(&self, id: &TurnId);
    fn observe(&self, backend: &str, event: &vertebrae_core::session::HarnessEventV1);
    fn finish(&self);
}

pub(super) struct Launch {
    runtime: Arc<dyn HarnessRuntime>,
    request: StartSessionRequest,
    pub(super) observer: Option<Box<dyn SessionObserver>>,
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
            observer: None,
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
        config.read_only = input.ask.as_ref().is_some_and(|ask| !ask.edit);
        config.files_only = input.ask.as_ref().is_some_and(|ask| ask.edit);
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

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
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

/// The worker owns submission and outcome delivery. Only the matching
/// session may interrupt it, including during cancellation of its caller.
struct Flight {
    task: JoinHandle<()>,
    _release: Option<oneshot::Sender<()>>,
    handle: Option<Arc<dyn TurnHandle>>,
    /// Gives the turn up while it waits for another to stop changing files.
    stop: Arc<Notify>,
    waiting: Arc<AtomicBool>,
}

/// What a turn passes before it is given to the provider.
struct Gate {
    accepted: Option<oneshot::Sender<Result<(), Error>>>,
    stop: Arc<Notify>,
    waiting: Arc<AtomicBool>,
}

const WAITS_FOR_EDIT: &str =
    "A discussion is changing this branch's files. This message is sent when it is done.";

fn edit_outcome(outcome: TurnOutcome) -> EditOutcome {
    match outcome.status {
        CompletionStatus::Completed => EditOutcome::Done,
        CompletionStatus::Interrupted | CompletionStatus::Cancelled => EditOutcome::Stopped,
        CompletionStatus::Failed => EditOutcome::Failed(
            outcome
                .error
                .or(outcome.result_text)
                .unwrap_or_else(|| "The agent stopped with an error".into()),
        ),
    }
}

pub(crate) struct InteractiveSession {
    registry: Weak<Registry>,
    slot: Mutex<SessionSlot>,
    turn: Mutex<Option<Flight>>,
    pub(crate) events: Arc<LocalChatHarnessEventSink>,
    policy: &'static Policy,
    bridge: PermissionBridge,
    runtime: Runtime,
    observer: std::sync::OnceLock<Box<dyn SessionObserver>>,
    provider: Option<LocalChatProviderSelection>,
    /// No turn may choose a permission mode.
    fixed_permissions: bool,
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
        policy: &'static Policy,
    ) -> Result<Arc<InteractiveSession>, Error> {
        let mut entries = lock(&self.0);
        let id = &input.backend_session_id;
        if entries.contains_key(id) {
            return Err(Error::SessionExists(id.clone()));
        }

        let session = InteractiveSession::new(
            Opening {
                id,
                provider: input.provider.clone(),
                fixed_permissions: input.ask.is_some(),
            },
            runtime,
            policy,
            Arc::downgrade(&self.0),
        );

        entries.insert(id.clone(), session.clone());
        Ok(session)
    }
}

/// What a session is from its start on.
struct Opening<'a> {
    id: &'a str,
    provider: Option<LocalChatProviderSelection>,
    fixed_permissions: bool,
}

impl InteractiveSession {
    fn new(
        Opening {
            id,
            provider,
            fixed_permissions,
        }: Opening<'_>,
        runtime: &Runtime,
        policy: &'static Policy,
        registry: Weak<Registry>,
    ) -> Arc<Self> {
        Arc::new_cyclic(|weak| Self {
            registry,
            policy,
            provider,
            fixed_permissions,
            slot: Mutex::new(SessionSlot::Reserved),
            turn: Mutex::default(),
            events: Arc::new(LocalChatHarnessEventSink::attached(
                id.into(),
                policy,
                runtime,
                weak.clone(),
            )),
            bridge: runtime.permission_bridge(),
            runtime: runtime.clone(),
            observer: Default::default(),
        })
    }

    #[cfg(test)]
    pub(crate) fn for_tests(runtime: &Runtime, id: &str) -> Arc<Self> {
        Self::new(
            Opening {
                id,
                provider: None,
                fixed_permissions: false,
            },
            runtime,
            &super::claude::ClaudeLocalChatHarness::POLICY,
            Weak::new(),
        )
    }

    pub(super) fn observe(&self, event: &vertebrae_core::session::HarnessEventV1) {
        if let Some(observer) = self.observer.get() {
            observer.observe(self.id(), event);
        }
    }
}

// Startup cancellation must release the id even when the factory is still pending.
struct Pending {
    session: Arc<InteractiveSession>,
    armed: bool,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }

        let session = &self.session;
        let Some(handle) = session.begin_close() else {
            session.terminal();
            return;
        };

        // Release the id before retry. Late provider cleanup must never touch
        // permissions or registry entries belonging to the next session.
        let turn = session.active_turn();
        session.finish();

        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(interrupt_close_and_await(turn, Some(handle)));
        }
    }
}

pub(super) async fn start<P: Provider>(
    provider: &P,
    input: Input,
    runtime: Runtime,
) -> Result<(), Error> {
    let session = provider.sessions().reserve(&input, &runtime, &P::POLICY)?;
    let mut pending = Pending {
        session: session.clone(),
        armed: true,
    };

    let result = async {
        let launch = provider.prepare(&input, &runtime).await?;
        session.activate(launch, runtime).await?;

        let settings = provider.initial_settings(&input);
        if let Some(prompt) = input.initial_prompt.filter(|p| !p.trim().is_empty()) {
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
        if let Some(observer) = launch.observer {
            self.observer
                .set(observer)
                .map_err(|_| Error::SessionExists(self.id().into()))?;
        }

        self.events
            .set_model(launch.request.config.model.clone())
            .map_err(|e| failure(e, Error::StartFailed))?;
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

    pub(super) fn terminal(self: &Arc<Self>) {
        let mut slot = lock(&self.slot);
        if matches!(*slot, SessionSlot::Active(_) | SessionSlot::Reserved) {
            *slot = SessionSlot::Closing;
            drop(slot);
            self.finish();
        }
    }

    fn finish(self: &Arc<Self>) {
        if let Some(flight) = lock(&self.turn).take() {
            flight.task.abort();
        }
        self.runtime.turn_hold.end(EditOutcome::Stopped);

        self.deny();
        if let Some(observer) = self.observer.get() {
            observer.finish();
        }

        *lock(&self.slot) = SessionSlot::Closed;
        if let Some(entries) = self.registry.upgrade() {
            let mut entries = lock(&entries);
            if entries.get(self.id()).is_some_and(|s| Arc::ptr_eq(s, self)) {
                entries.remove(self.id());
            }
        }
        self.runtime.notify_exit();
    }

    fn begin_close(&self) -> Option<Arc<dyn SessionHandle>> {
        let mut slot = lock(&self.slot);
        let SessionSlot::Active(handle) = &*slot else {
            return None;
        };
        let handle = handle.clone();
        *slot = SessionSlot::Closing;
        Some(handle)
    }

    pub(super) async fn close(self: Arc<Self>) -> Result<(), Error> {
        let handle = self
            .begin_close()
            .ok_or_else(|| Error::SessionNotFound(self.id().into()))?;
        tokio::spawn(self.shutdown(handle))
            .await
            .map_err(|e| Error::StartFailed(e.to_string()))?
    }

    async fn shutdown(self: Arc<Self>, handle: Arc<dyn SessionHandle>) -> Result<(), Error> {
        self.deny();
        let turn = self.active_turn();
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
    }

    fn active_turn(&self) -> Option<Arc<dyn TurnHandle>> {
        lock(&self.turn)
            .as_ref()
            .and_then(|flight| flight.handle.clone())
    }

    pub(super) async fn compact(self: Arc<Self>) -> Result<(), Error> {
        if !self.policy.compaction {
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
        // Proactively fail closed any pending permissions/questions before
        // interrupting the provider turn so providers blocked on an approval
        // unblock cleanly without deadlocking.
        self.bridge.fail_pending_permissions_for_session_with_cause(
            self.id(),
            crate::permissions::FailClosedCause::Interrupted,
            "Turn interrupted",
        );

        let waiting = lock(&self.turn)
            .as_ref()
            .filter(|flight| flight.waiting.load(Ordering::Acquire))
            .map(|flight| flight.stop.clone());
        if let Some(stop) = waiting {
            stop.notify_one();
            return Ok(());
        }

        let turn = self.active_turn();
        if turn.is_none() && expected.is_some() {
            if let Some(error) = self.policy.missing_turn_error {
                return Err(Error::SendFailed(error.into()));
            }
        }

        if let Some(turn) = turn.filter(|t| expected.is_none_or(|id| t.turn_id().as_str() == id)) {
            turn.interrupt()
                .await
                .map_err(|e| failure(e, Error::SendFailed))?;
        }

        Ok(())
    }

    fn turn_settings(&self, mut settings: Settings) -> Result<TurnSettings, Error> {
        if self.fixed_permissions {
            settings.permission_mode = None;
        }
        let custom = self.provider.as_ref().map(|p| {
            settings
                .model_id
                .take()
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .and_then(|m| p.profile.resolve_model(&p.id, Some(m)).ok())
        });
        let mut normalized = (self.policy.normalize)(settings)?;
        if let Some(model) = custom {
            normalized.model = model;
        }
        Ok(normalized)
    }

    pub(super) async fn send(
        self: Arc<Self>,
        content: String,
        settings: Settings,
    ) -> Result<(), Error> {
        let settings = self.turn_settings(settings)?;
        let (tx, rx) = oneshot::channel();

        // Reserve before polling the adapter, including for background sends.
        {
            let slot = lock(&self.slot);
            let SessionSlot::Active(handle) = &*slot else {
                return Err(Error::SessionNotFound(self.id().into()));
            };
            let mut turn = lock(&self.turn);
            if turn.is_some() {
                return Err(Error::SendFailed("A turn is already in progress".into()));
            }

            let n = self
                .events
                .record_turn()
                .map_err(|e| failure(e, Error::SendFailed))?;
            let request = SendTurnRequest {
                turn_id: (self.policy.turn_id)(self.id(), n),
                content,
                settings,
                output_schema: None,
            };
            let release = self
                .runtime
                .delivery_owner
                .get()
                .filter(|owner| owner.harness_kind() == crate::LocalChatHarnessKind::Claude)
                .and_then(|owner| owner.bind_turn(request.turn_id.as_str()));
            let accepted = (!self.policy.background_send).then_some(tx);
            let (stop, waiting) = (Arc::<Notify>::default(), Arc::<AtomicBool>::default());
            let gate = Gate {
                accepted,
                stop: stop.clone(),
                waiting: waiting.clone(),
            };
            let job = self.clone().submit(handle.clone(), request, gate);
            let task = tokio::spawn(job);
            *turn = Some(Flight {
                task,
                handle: None,
                _release: release,
                stop,
                waiting,
            });
        }

        if self.policy.background_send {
            return Ok(());
        }
        rx.await
            .map_err(|_| Error::SendFailed("Session closed while sending turn".into()))?
    }

    /// Wait until the turn may change files. One that has to is accepted
    /// already, and can be stopped. False when it is not to run.
    async fn may_change_files(&self, id: &TurnId, gate: &mut Gate) -> bool {
        let Gate {
            accepted,
            stop,
            waiting,
        } = gate;
        let hold = &self.runtime.turn_hold;
        let mut waits = || {
            waiting.store(true, Ordering::Release);
            if let Some(tx) = accepted.take() {
                let _ = tx.send(Ok(()));
            }
            // The review shows that an edit waits.
            if !hold.edits() {
                let _ = self.events.emit_warning(WAITS_FOR_EDIT);
            }
        };
        let begun = tokio::select! {
            begun = hold.begin(&mut waits) => Some(begun),
            () = stop.notified() => None,
        };
        waiting.store(false, Ordering::Release);

        match begun {
            Some(Ok(())) => return true,
            Some(Err(reason)) => {
                lock(&self.turn).take();
                hold.end(EditOutcome::Failed(reason.clone()));
                self.refuse(accepted.take(), Error::SendFailed(reason));
            }
            None => {
                lock(&self.turn).take();
                hold.end(EditOutcome::Stopped);
                let _ = self.events.emit_stopped(id);
            }
        }
        false
    }

    fn refuse(&self, accepted: Option<oneshot::Sender<Result<(), Error>>>, error: Error) {
        if let Some(tx) = accepted {
            let _ = tx.send(Err(error));
        } else {
            let _ = self.events.emit_error(error.to_string());
        }
    }

    async fn submit(
        self: Arc<Self>,
        handle: Arc<dyn SessionHandle>,
        request: SendTurnRequest,
        mut gate: Gate,
    ) {
        let id = request.turn_id.clone();
        if !self.may_change_files(&id, &mut gate).await {
            return;
        }
        let accepted = gate.accepted;
        let observer = self.observer.get();
        let span = observer.map_or_else(tracing::Span::none, |o| {
            o.trace(self.id(), &id, request.content.len())
        });

        let result = handle.send(request).instrument(span.clone()).await;
        if let Some(o) = observer {
            o.submitted(
                &span,
                if result.is_ok() {
                    "accepted"
                } else {
                    "rejected"
                },
            );
        }

        let turn = match result {
            Ok(turn) => turn,
            Err(error) => {
                if let Some(o) = observer {
                    o.finish_trace(&id);
                }
                lock(&self.turn).take();
                let error = failure(error, Error::SendFailed);
                let ended = EditOutcome::Failed(error.to_string());
                self.runtime.turn_hold.end(ended);
                self.refuse(accepted, error);
                return;
            }
        };

        if let Some(flight) = lock(&self.turn).as_mut() {
            flight.handle = Some(turn.clone());
        }
        if let Some(tx) = accepted {
            let _ = tx.send(Ok(()));
        }

        let (status, ended) = match turn.await_outcome().await {
            Ok(outcome) => (
                super::shared::completion_status_name(&outcome.status),
                edit_outcome(outcome),
            ),
            Err(error) => {
                let error = error.to_string();
                let _ = self.events.emit_error(error.clone());
                ("error", EditOutcome::Failed(error))
            }
        };
        self.runtime.turn_hold.end(ended);

        if let Some(o) = observer {
            o.settled(&span, status);
            o.finish_trace(&id);
        }

        lock(&self.turn).take();
    }
}

#[cfg(test)]
mod tests;
