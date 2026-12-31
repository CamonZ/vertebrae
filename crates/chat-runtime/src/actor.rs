//! Per-conversation Tokio actor and pure functional state-transition core.
//!
//! Each active conversation runs as a single Tokio task (`ConversationActor`)
//! owning its `ConversationState`, harness handle, gate binding, worktree
//! recording state, and pending permission IDs. All lifecycle transitions go
//! through the pure, zero-I/O `conversation_step(state, event) -> Vec<Effect>`
//! function, matching `daemon_step` in `crates/daemon`.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

use crate::gate::LocalChatGateBinding;
use crate::harness::{
    LocalChatHarness, LocalChatHarnessKind, LocalChatSessionError, LocalChatTurnSettings,
};
use crate::permissions::PermissionBridge;
use crate::store::LocalChatStore;
use crate::turn_delivery::{
    turn_delivery_step, Accepted, TurnAttemptState, TurnCompletionOutcome, TurnDeliveryCoordinator,
    TurnDeliveryEffect, TurnDeliveryEvent, TurnDeliveryState,
};

// ---------------------------------------------------------------------------
// Pure, zero-I/O conversation state machine core
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum ConversationPhase {
    Starting,
    Active,
    Closing,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationState {
    pub session_id: String,
    pub harness_kind: LocalChatHarnessKind,
    pub phase: ConversationPhase,
    pub generation: u64,
    pub turn_in_flight: bool,
    pub gate: Option<LocalChatGateBinding>,
    pub recording_worktree: Option<PathBuf>,
    pub pending_permissions: BTreeSet<String>,
}

impl ConversationState {
    pub fn new(
        session_id: String,
        harness_kind: LocalChatHarnessKind,
        gate: Option<LocalChatGateBinding>,
        recording_worktree: Option<PathBuf>,
    ) -> Self {
        Self {
            session_id,
            harness_kind,
            phase: ConversationPhase::Starting,
            generation: 1,
            turn_in_flight: false,
            gate,
            recording_worktree,
            pending_permissions: BTreeSet::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversationEvent {
    Started,
    StartFailed,
    SendTurn,
    TurnSettled,
    InterruptTurn,
    SteerTurn,
    CompactSession,
    RefreshGate { gate: Box<LocalChatGateBinding> },
    SetRecordingWorktree { worktree: Option<PathBuf> },
    PermissionRequested { request_id: String },
    PermissionResolved { request_id: String },
    CloseRequested,
    RuntimeExited,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversationEffect {
    SendTurn,
    InterruptTurn,
    SteerTurn,
    CompactSession,
    RefreshGate,
    UpdateRecordingWorktree { worktree: Option<PathBuf> },
    CancelPendingPermissions { request_ids: Vec<String> },
    CloseHarness,
    CleanupSession,
}

/// Pure, zero-I/O transition function for a single conversation actor.
///
/// Designed for direct Lean 4 extraction (`cargo-hax`) and `everystate conform`
/// trace verification in Phase 2.
pub fn conversation_step(
    state: &mut ConversationState,
    event: ConversationEvent,
) -> Vec<ConversationEffect> {
    let mut effects = Vec::new();
    match event {
        ConversationEvent::Started if state.phase == ConversationPhase::Starting => {
            state.phase = ConversationPhase::Active;
        }
        ConversationEvent::StartFailed | ConversationEvent::RuntimeExited => {
            terminate_conversation(state, false, &mut effects);
        }
        ConversationEvent::CloseRequested => {
            if state.phase != ConversationPhase::Closing {
                terminate_conversation(state, true, &mut effects);
            }
        }
        ConversationEvent::SendTurn if state.phase == ConversationPhase::Active => {
            state.turn_in_flight = true;
            effects.push(ConversationEffect::SendTurn);
        }
        ConversationEvent::TurnSettled => state.turn_in_flight = false,
        ConversationEvent::InterruptTurn if state.phase == ConversationPhase::Active => {
            drain_permissions(state, &mut effects);
            effects.push(ConversationEffect::InterruptTurn);
        }
        ConversationEvent::SteerTurn if state.phase == ConversationPhase::Active => {
            effects.push(ConversationEffect::SteerTurn);
        }
        ConversationEvent::CompactSession if state.phase == ConversationPhase::Active => {
            effects.push(ConversationEffect::CompactSession);
        }
        ConversationEvent::RefreshGate { gate } if state.phase == ConversationPhase::Active => {
            state.gate = Some(*gate);
            effects.push(ConversationEffect::RefreshGate);
        }
        ConversationEvent::SetRecordingWorktree { worktree }
            if state.phase != ConversationPhase::Closed =>
        {
            state.recording_worktree = worktree.clone();
            effects.push(ConversationEffect::UpdateRecordingWorktree { worktree });
        }
        ConversationEvent::PermissionRequested { request_id }
            if state.phase == ConversationPhase::Active =>
        {
            state.pending_permissions.insert(request_id);
        }
        ConversationEvent::PermissionResolved { request_id } => {
            state.pending_permissions.remove(&request_id);
        }
        ConversationEvent::Started
        | ConversationEvent::SendTurn
        | ConversationEvent::InterruptTurn
        | ConversationEvent::SteerTurn
        | ConversationEvent::CompactSession
        | ConversationEvent::RefreshGate { .. }
        | ConversationEvent::SetRecordingWorktree { .. }
        | ConversationEvent::PermissionRequested { .. } => {}
    }
    effects
}

fn terminate_conversation(
    state: &mut ConversationState,
    close_harness: bool,
    effects: &mut Vec<ConversationEffect>,
) {
    if state.phase == ConversationPhase::Closed {
        return;
    }
    state.phase = ConversationPhase::Closing;
    state.turn_in_flight = false;
    drain_permissions(state, effects);
    if close_harness {
        effects.push(ConversationEffect::CloseHarness);
    }
    effects.push(ConversationEffect::CleanupSession);
    state.phase = ConversationPhase::Closed;
}

fn drain_permissions(state: &mut ConversationState, effects: &mut Vec<ConversationEffect>) {
    if !state.pending_permissions.is_empty() {
        let request_ids: Vec<String> = state.pending_permissions.iter().cloned().collect();
        state.pending_permissions.clear();
        effects.push(ConversationEffect::CancelPendingPermissions { request_ids });
    }
}

// ---------------------------------------------------------------------------
// Per-conversation Tokio actor shell
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ConversationSnapshot {
    pub conversation_id: String,
    pub session_id: String,
    pub harness_kind: LocalChatHarnessKind,
    pub phase: ConversationPhase,
    pub generation: u64,
    pub turn_in_flight: bool,
    pub gate: Option<LocalChatGateBinding>,
    pub recording_worktree: Option<PathBuf>,
    pub pending_permission_count: usize,
}

impl ConversationSnapshot {
    fn capture(state: &ConversationState, conversation_id: &str) -> Self {
        Self {
            conversation_id: conversation_id.to_owned(),
            session_id: state.session_id.clone(),
            harness_kind: state.harness_kind,
            phase: state.phase,
            generation: state.generation,
            turn_in_flight: state.turn_in_flight,
            gate: state.gate.clone(),
            recording_worktree: state.recording_worktree.clone(),
            pending_permission_count: state.pending_permissions.len(),
        }
    }
}

pub(crate) enum ConversationActorMessage {
    MarkStarted,
    MarkStartFailed {
        reply: oneshot::Sender<()>,
    },
    SendMessage {
        content: String,
        settings: LocalChatTurnSettings,
        reply: oneshot::Sender<Result<(), LocalChatSessionError>>,
    },
    SubmitTurn {
        request_id: String,
        content: String,
        settings: LocalChatTurnSettings,
        reply: oneshot::Sender<Result<Accepted, LocalChatSessionError>>,
    },
    ProviderTurnEnded {
        outcome: TurnCompletionOutcome,
    },
    ProviderConfirmed {
        provider_turn_id: String,
    },
    ProviderCrashed {
        reason: String,
    },
    Queue {
        action: crate::turn_delivery::QueueAction,
        reply: oneshot::Sender<Result<crate::turn_delivery::QueueView, LocalChatSessionError>>,
    },
    DiscardQueued {
        request_id: String,
        reply: oneshot::Sender<Result<(), LocalChatSessionError>>,
    },
    Compact {
        reply: oneshot::Sender<Result<(), LocalChatSessionError>>,
    },
    Interrupt {
        expected_turn_id: Option<String>,
        reply: oneshot::Sender<Result<(), LocalChatSessionError>>,
    },
    Steer {
        expected_turn_id: String,
        content: String,
        reply: oneshot::Sender<Result<String, LocalChatSessionError>>,
    },
    RefreshGate {
        gate: Box<LocalChatGateBinding>,
        reply: oneshot::Sender<Result<bool, LocalChatSessionError>>,
    },
    SetRecordingWorktree {
        worktree: Option<PathBuf>,
        reply: oneshot::Sender<Result<(), LocalChatSessionError>>,
    },
    PermissionRequested {
        request_id: String,
    },
    PermissionResolved {
        request_id: String,
    },
    Snapshot {
        reply: oneshot::Sender<ConversationSnapshot>,
    },
    Close {
        replacement: bool,
        reply: oneshot::Sender<Result<(), LocalChatSessionError>>,
    },
    RuntimeExited,
}

/// The message of the turn being handed to the provider.
pub(crate) struct DispatchedInput {
    pub(crate) request_id: String,
    pub(crate) content: String,
    pub(crate) queued: bool,
}

pub(crate) enum Lifecycle {
    Started,
    Ended(TurnCompletionOutcome),
    Crashed(String),
}

// One dispatch can produce at most one start and one terminal notification.
// Reserve a separate FIFO for these and exit so synchronous provider callbacks
// never block behind commands while the actor awaits a harness write.
#[derive(Default)]
struct Routing {
    #[cfg(test)]
    observations: Vec<&'static str>,
    active: bool,
    pending_commit: bool,
    expected: Option<String>,
    released: Option<oneshot::Receiver<()>>,
    started: Option<String>,
    retired: std::collections::HashSet<String>,
    exited: bool,
    /// Until its turn starts or ends.
    input: Option<DispatchedInput>,
    ended: std::collections::HashSet<String>,
    /// A steer that came too late for its turn became this one.
    follow_up: Option<String>,
    follow_up_ended: Arc<tokio::sync::Notify>,
}

impl Routing {
    /// Whether the actor must wait for turn `id`, which a steer started, before
    /// it hands over the next message. Its end may already have been seen.
    fn follow(&mut self, id: String) {
        if !self.ended.contains(&id) {
            self.follow_up = Some(id);
        }
    }

    fn note_end(&mut self, id: Option<&str>) {
        self.ended.extend(id.map(str::to_owned));
        if id.is_none() || self.follow_up.as_deref() == id {
            self.follow_up = None;
            self.follow_up_ended.notify_waiters();
        }
    }

    fn accept(&mut self, id: Option<&str>, event: Lifecycle) -> Option<ConversationActorMessage> {
        if !self.active || self.exited || id.is_some_and(|id| self.retired.contains(id)) {
            return None;
        }
        if let (Some(expected), Some(actual)) =
            (self.expected.as_ref().or(self.started.as_ref()), id)
        {
            if expected != actual {
                return None;
            }
        }
        let message = match event {
            Lifecycle::Started => {
                if self.started.is_some() {
                    return None;
                }
                let provider_turn_id = id?.to_owned();
                self.started = Some(provider_turn_id.clone());
                return Some(ConversationActorMessage::ProviderConfirmed { provider_turn_id });
            }
            Lifecycle::Ended(outcome) => ConversationActorMessage::ProviderTurnEnded { outcome },
            Lifecycle::Crashed(reason) => ConversationActorMessage::ProviderCrashed { reason },
        };
        self.active = false;
        self.pending_commit = true;
        self.expected = None;
        if let Some(turn) = self.started.take().or_else(|| id.map(str::to_owned)) {
            self.retired.insert(turn);
        }
        Some(message)
    }
}

#[derive(Clone)]
pub(crate) struct ConversationHandle {
    pub(crate) epoch: u64,
    pub(crate) conversation_id: String,
    routing: Arc<std::sync::Mutex<Routing>>,
    /// Set by the first request to close, which may come while the provider
    /// session is still starting and there is nothing to close yet.
    closing: Arc<std::sync::atomic::AtomicBool>,
    lifecycle: mpsc::Sender<ConversationActorMessage>,
    harness_kind: LocalChatHarnessKind,
    tx: mpsc::Sender<ConversationActorMessage>,
}

impl ConversationHandle {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn spawn(
        session_id: String,
        conversation_id: String,
        lease: Arc<std::sync::atomic::AtomicU64>,
        harness: Arc<dyn LocalChatHarness>,
        gate: Option<LocalChatGateBinding>,
        recording_worktree: Option<PathBuf>,
        permission_bridge: PermissionBridge,
        store: Option<LocalChatStore>,
        on_cleanup: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let harness_kind = harness.kind();
        let state = ConversationState::new(session_id, harness_kind, gate, recording_worktree);
        let (tx, rx) = mpsc::channel(64);
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let epoch = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let routing = Arc::new(std::sync::Mutex::new(Routing::default()));
        let (lifecycle, events) = mpsc::channel(3);
        lease.store(epoch, std::sync::atomic::Ordering::Release);
        tokio::spawn(run_conversation_actor(
            epoch,
            lease,
            routing.clone(),
            events,
            state,
            conversation_id.clone(),
            harness,
            permission_bridge,
            store,
            on_cleanup,
            rx,
        ));
        Self {
            conversation_id,
            harness_kind,
            tx,
            epoch,
            routing,
            closing: Arc::default(),
            lifecycle,
        }
    }

    /// Also counts requests to close `previous`, which this actor replaces
    /// while the same session starts.
    pub(crate) fn replacing(mut self, previous: &Self) -> Self {
        self.closing = previous.closing.clone();
        self
    }

    pub(crate) fn close_requested(&self) -> bool {
        self.closing.load(std::sync::atomic::Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn observations(&self) -> Vec<&'static str> {
        std::mem::take(&mut self.routing.lock().unwrap().observations)
    }

    #[cfg(test)]
    pub(crate) fn saturate(&self) {
        while self.tx.capacity() > 0 {
            self.notify_permission_resolved("finished".into());
        }
    }

    pub(crate) fn harness_kind(&self) -> LocalChatHarnessKind {
        self.harness_kind
    }

    pub(crate) fn same_actor(&self, other: &Self) -> bool {
        self.tx.same_channel(&other.tx)
    }

    pub(crate) async fn mark_started(&self) {
        let _ = self.tx.send(ConversationActorMessage::MarkStarted).await;
    }

    pub(crate) async fn mark_start_failed(&self) {
        let (reply, rx) = oneshot::channel();
        if self
            .tx
            .send(ConversationActorMessage::MarkStartFailed { reply })
            .await
            .is_ok()
        {
            let _ = rx.await;
        }
    }

    pub(crate) fn notify_permission_requested(&self, request_id: String) {
        let _ = self
            .tx
            .try_send(ConversationActorMessage::PermissionRequested { request_id });
    }

    pub(crate) fn notify_permission_resolved(&self, request_id: String) {
        let _ = self
            .tx
            .try_send(ConversationActorMessage::PermissionResolved { request_id });
    }

    pub(crate) fn notify_runtime_exited(&self) {
        let mut routing = self
            .routing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !routing.exited {
            routing.exited = true;
            self.enqueue_lifecycle(ConversationActorMessage::RuntimeExited);
        }
    }

    fn enqueue_lifecycle(&self, message: ConversationActorMessage) {
        if let Err(mpsc::error::TrySendError::Full(_)) = self.lifecycle.try_send(message) {
            unreachable!("one start, one terminal, one exit per dispatch");
        }
    }

    // Claude allocates the turn ID before writing, so even an End that
    // overtakes TurnStarted must identify the dispatched turn.
    pub(crate) fn bind_turn(&self, id: &str) -> Option<oneshot::Sender<()>> {
        let mut routing = self
            .routing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !routing.active {
            return None;
        }
        let (release, released) = oneshot::channel();
        routing.expected = Some(id.to_owned());
        routing.released = Some(released);
        Some(release)
    }

    /// Returns the message this event shows to have been taken up.
    pub(crate) fn route(
        &self,
        epoch: u64,
        id: Option<&str>,
        event: Lifecycle,
    ) -> Option<DispatchedInput> {
        if !crate::turn_delivery_core::owns_delivery(Some(self.epoch), epoch) {
            return None;
        }
        let mut routing = self
            .routing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !matches!(event, Lifecycle::Started) {
            routing.note_end(id);
        }
        let taken_up = !matches!(event, Lifecycle::Crashed(_));
        let message = routing.accept(id, event)?;
        #[cfg(test)]
        routing.observations.push("Route");
        self.enqueue_lifecycle(message);
        #[cfg(test)]
        routing.observations.push("Mailbox");
        routing.input.take().filter(|_| taken_up)
    }

    pub(crate) async fn submit_turn(
        &self,
        request_id: String,
        content: String,
        settings: LocalChatTurnSettings,
    ) -> Result<Accepted, LocalChatSessionError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ConversationActorMessage::SubmitTurn {
                request_id,
                content,
                settings,
                reply,
            })
            .await
            .map_err(|_| {
                LocalChatSessionError::SessionNotFound("conversation actor closed".into())
            })?;
        rx.await.map_err(|_| {
            LocalChatSessionError::SessionNotFound("conversation actor dropped".into())
        })?
    }

    pub(crate) async fn queue(
        &self,
        action: crate::turn_delivery::QueueAction,
    ) -> Result<crate::turn_delivery::QueueView, LocalChatSessionError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ConversationActorMessage::Queue { action, reply })
            .await
            .map_err(|_| {
                LocalChatSessionError::SessionNotFound("conversation actor closed".into())
            })?;
        rx.await.map_err(|_| {
            LocalChatSessionError::SessionNotFound("conversation actor dropped".into())
        })?
    }

    pub(crate) async fn discard_queued(
        &self,
        request_id: String,
    ) -> Result<(), LocalChatSessionError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ConversationActorMessage::DiscardQueued { request_id, reply })
            .await
            .map_err(|_| {
                LocalChatSessionError::SessionNotFound("conversation actor closed".into())
            })?;
        rx.await.map_err(|_| {
            LocalChatSessionError::SessionNotFound("conversation actor dropped".into())
        })?
    }

    pub(crate) async fn send_message(
        &self,
        content: String,
        settings: LocalChatTurnSettings,
    ) -> Result<(), LocalChatSessionError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ConversationActorMessage::SendMessage {
                content,
                settings,
                reply,
            })
            .await
            .map_err(|_| {
                LocalChatSessionError::SessionNotFound("conversation actor closed".into())
            })?;
        rx.await.map_err(|_| {
            LocalChatSessionError::SessionNotFound("conversation actor dropped".into())
        })?
    }

    pub(crate) async fn compact(&self) -> Result<(), LocalChatSessionError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ConversationActorMessage::Compact { reply })
            .await
            .map_err(|_| {
                LocalChatSessionError::SessionNotFound("conversation actor closed".into())
            })?;
        rx.await.map_err(|_| {
            LocalChatSessionError::SessionNotFound("conversation actor dropped".into())
        })?
    }

    pub(crate) async fn interrupt(
        &self,
        expected_turn_id: Option<String>,
    ) -> Result<(), LocalChatSessionError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ConversationActorMessage::Interrupt {
                expected_turn_id,
                reply,
            })
            .await
            .map_err(|_| {
                LocalChatSessionError::SessionNotFound("conversation actor closed".into())
            })?;
        rx.await.map_err(|_| {
            LocalChatSessionError::SessionNotFound("conversation actor dropped".into())
        })?
    }

    pub(crate) async fn steer(
        &self,
        expected_turn_id: String,
        content: String,
    ) -> Result<String, LocalChatSessionError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ConversationActorMessage::Steer {
                expected_turn_id,
                content,
                reply,
            })
            .await
            .map_err(|_| {
                LocalChatSessionError::SessionNotFound("conversation actor closed".into())
            })?;
        rx.await.map_err(|_| {
            LocalChatSessionError::SessionNotFound("conversation actor dropped".into())
        })?
    }

    pub(crate) async fn refresh_gate(
        &self,
        gate: LocalChatGateBinding,
    ) -> Result<bool, LocalChatSessionError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ConversationActorMessage::RefreshGate {
                gate: Box::new(gate),
                reply,
            })
            .await
            .map_err(|_| {
                LocalChatSessionError::SessionNotFound("conversation actor closed".into())
            })?;
        rx.await.map_err(|_| {
            LocalChatSessionError::SessionNotFound("conversation actor dropped".into())
        })?
    }

    pub(crate) async fn set_recording_worktree(
        &self,
        worktree: Option<PathBuf>,
    ) -> Result<(), LocalChatSessionError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ConversationActorMessage::SetRecordingWorktree { worktree, reply })
            .await
            .map_err(|_| {
                LocalChatSessionError::SessionNotFound("conversation actor closed".into())
            })?;
        rx.await.map_err(|_| {
            LocalChatSessionError::SessionNotFound("conversation actor dropped".into())
        })?
    }

    pub(crate) async fn snapshot(&self) -> Option<ConversationSnapshot> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ConversationActorMessage::Snapshot { reply })
            .await
            .ok()?;
        rx.await.ok()
    }

    pub(crate) async fn close(&self) -> Result<(), LocalChatSessionError> {
        self.closing
            .store(true, std::sync::atomic::Ordering::Release);
        self.close_for_replacement(false).await
    }

    pub(crate) async fn close_for_replacement(
        &self,
        replacement: bool,
    ) -> Result<(), LocalChatSessionError> {
        if replacement {
            let routing = self
                .routing
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if routing.active || routing.pending_commit {
                return Err(LocalChatSessionError::SessionExists(
                    self.conversation_id.clone(),
                ));
            }
        }
        let (reply, rx) = oneshot::channel();
        if self
            .tx
            .send(ConversationActorMessage::Close { reply, replacement })
            .await
            .is_err()
        {
            return Ok(());
        }
        rx.await.unwrap_or(Ok(()))
    }
}

enum ActorDelivery {
    Persistent(TurnDeliveryCoordinator),
    InMemory(TurnDeliveryState),
}

impl ActorDelivery {
    fn new(
        conversation_id: String,
        store: Option<LocalChatStore>,
        now: &str,
    ) -> Result<Self, crate::store::StoreError> {
        match store {
            Some(store) => {
                TurnDeliveryCoordinator::open(conversation_id, store, 1, now).map(Self::Persistent)
            }
            None => Ok(Self::InMemory(TurnDeliveryState::new(1))),
        }
    }

    fn state(&self) -> &TurnDeliveryState {
        match self {
            Self::Persistent(coord) => coord.state(),
            Self::InMemory(state) => state,
        }
    }

    fn submit(
        &mut self,
        request_id: String,
        prompt: String,
        now: &str,
    ) -> Result<(Accepted, Vec<TurnDeliveryEffect>), LocalChatSessionError> {
        match self {
            Self::Persistent(coord) => coord
                .submit(request_id, prompt, now)
                .map_err(|e| LocalChatSessionError::SendFailed(e.to_string())),
            Self::InMemory(state) => {
                let effects = turn_delivery_step(
                    state,
                    TurnDeliveryEvent::Submit {
                        request_id: request_id.clone(),
                        prompt,
                    },
                );
                let deduplicated = effects
                    .iter()
                    .any(|e| matches!(e, TurnDeliveryEffect::Deduplicated { .. }));
                let current_state = state.ledger.get(&request_id).cloned().unwrap_or_else(|| {
                    TurnAttemptState::Queued {
                        request_id: request_id.clone(),
                    }
                });
                Ok((
                    Accepted {
                        request_id,
                        state: current_state,
                        deduplicated,
                    },
                    effects,
                ))
            }
        }
    }

    fn handle_event(
        &mut self,
        event: TurnDeliveryEvent,
        now: &str,
    ) -> Result<Vec<TurnDeliveryEffect>, LocalChatSessionError> {
        match self {
            Self::Persistent(coord) => coord
                .handle_event(event, now)
                .map_err(|e| LocalChatSessionError::SendFailed(e.to_string())),
            Self::InMemory(state) => Ok(turn_delivery_step(state, event)),
        }
    }
}

fn actor_now_iso() -> String {
    chrono::Utc::now().to_rfc3339()
}

// A provider may emit End before its send worker vacates the flight slot.
// Wait for that worker before writing the already-ledgered successor.
async fn begin_dispatch(routing: &std::sync::Mutex<Routing>, input: DispatchedInput) {
    let previous = routing
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .released
        .take();
    if let Some(released) = previous {
        let _ = released.await;
    }
    let mut routing = routing
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    routing.active = true;
    routing.input = Some(input);
}

/// Resolves once no turn that a steer started is still running.
async fn follow_up_ended(routing: &std::sync::Mutex<Routing>) {
    let lock = || {
        routing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    let signal = lock().follow_up_ended.clone();
    loop {
        let ended = signal.notified();
        tokio::pin!(ended);
        ended.as_mut().enable();
        if lock().follow_up.is_none() {
            return;
        }
        ended.await;
    }
}

/// Resolves once the provider answered the steer in flight.
async fn steer_settled(steer: &mut Option<oneshot::Receiver<()>>) {
    match steer {
        Some(settled) => {
            let _ = settled.await;
        }
        None => std::future::pending().await,
    }
}

/// The provider may only confirm a steer when the agent next pauses, which can
/// take minutes. What acts on the running turn waits for that; the queue, the
/// permissions and closing the chat do not.
fn waits_for_steer(message: &ConversationActorMessage) -> bool {
    use ConversationActorMessage as Message;
    match message {
        Message::SendMessage { .. }
        | Message::Compact { .. }
        | Message::Interrupt { .. }
        | Message::Steer { .. }
        | Message::RefreshGate { .. } => true,
        Message::MarkStarted
        | Message::MarkStartFailed { .. }
        | Message::SubmitTurn { .. }
        | Message::ProviderTurnEnded { .. }
        | Message::ProviderConfirmed { .. }
        | Message::ProviderCrashed { .. }
        | Message::Queue { .. }
        | Message::DiscardQueued { .. }
        | Message::SetRecordingWorktree { .. }
        | Message::PermissionRequested { .. }
        | Message::PermissionResolved { .. }
        | Message::Snapshot { .. }
        | Message::Close { .. }
        | Message::RuntimeExited => false,
    }
}

#[allow(
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    clippy::too_many_arguments
)]
async fn run_conversation_actor(
    epoch: u64,
    lease: Arc<std::sync::atomic::AtomicU64>,
    routing: Arc<std::sync::Mutex<Routing>>,
    mut events: mpsc::Receiver<ConversationActorMessage>,
    mut state: ConversationState,
    conversation_id: String,
    harness: Arc<dyn LocalChatHarness>,
    permission_bridge: PermissionBridge,
    store: Option<LocalChatStore>,
    on_cleanup: Arc<dyn Fn() + Send + Sync>,
    mut rx: mpsc::Receiver<ConversationActorMessage>,
) {
    // Never replace an unreadable durable ledger with a fresh one.
    let Ok(mut delivery) =
        ActorDelivery::new(conversation_id.clone(), store.clone(), &actor_now_iso())
    else {
        return;
    };

    // At most one turn end can be waiting: no turn is handed over before it.
    let mut turn_end: Option<ConversationActorMessage> = None;
    let mut deferred = std::collections::VecDeque::new();
    let mut steer: Option<oneshot::Receiver<()>> = None;

    loop {
        let following = routing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .follow_up
            .is_some();
        let ready = if steer.is_some() {
            None
        } else if following {
            deferred.pop_front()
        } else {
            turn_end.take().or_else(|| deferred.pop_front())
        };
        let msg = match ready {
            Some(msg) => msg,
            None => tokio::select! {
                biased;
                () = steer_settled(&mut steer), if steer.is_some() => {
                    steer = None;
                    continue;
                }
                Some(event) = events.recv() => event,
                () = follow_up_ended(&routing), if following && steer.is_none() => continue,
                command = rx.recv() => match command {
                    Some(command) => command,
                    None => break,
                }
            },
        };
        if steer.is_some() && waits_for_steer(&msg) {
            deferred.push_back(msg);
            continue;
        }
        // The steer may have become a turn of its own, which the next message
        // must not run into.
        if (steer.is_some() || following)
            && matches!(
                msg,
                ConversationActorMessage::ProviderTurnEnded { .. }
                    | ConversationActorMessage::ProviderCrashed { .. }
            )
        {
            turn_end = Some(msg);
            continue;
        }
        // The manager can transfer this reservation only after terminal
        // cleanup. Fence every command and provider mutation on that epoch.
        if !crate::turn_delivery_core::owns_delivery(
            Some(lease.load(std::sync::atomic::Ordering::Acquire)),
            epoch,
        ) {
            break;
        }
        match msg {
            ConversationActorMessage::MarkStarted => {
                let _ = conversation_step(&mut state, ConversationEvent::Started);
            }
            ConversationActorMessage::MarkStartFailed { reply } => {
                let effects = conversation_step(&mut state, ConversationEvent::StartFailed);
                let _ = execute_terminal_effects(
                    &state.session_id,
                    &effects,
                    &harness,
                    &permission_bridge,
                    &on_cleanup,
                    "Local chat session failed to start",
                )
                .await;
                let _ = reply.send(());
                break;
            }
            ConversationActorMessage::SendMessage {
                content,
                settings,
                reply,
            } => {
                let effects = conversation_step(&mut state, ConversationEvent::SendTurn);
                let result = if effects.contains(&ConversationEffect::SendTurn) {
                    if state.harness_kind == LocalChatHarnessKind::Acp {
                        if let Some(store) = &store {
                            let now = actor_now_iso();
                            let _ = crate::acp_transcript::append_user_message(
                                store,
                                &conversation_id,
                                &content,
                                &now,
                            );
                        }
                    }
                    let res = harness
                        .send_message(&state.session_id, &content, settings)
                        .await;
                    let _ = conversation_step(&mut state, ConversationEvent::TurnSettled);
                    res
                } else {
                    Err(LocalChatSessionError::SessionNotFound(format!(
                        "session '{}' is not active",
                        state.session_id
                    )))
                };
                let _ = reply.send(result);
            }
            ConversationActorMessage::SubmitTurn {
                request_id,
                content,
                settings,
                reply,
            } => {
                if state.phase != ConversationPhase::Active {
                    let _ = reply.send(Err(LocalChatSessionError::SessionNotFound(format!(
                        "session '{}' is not active",
                        state.session_id
                    ))));
                    continue;
                }
                let now = actor_now_iso();
                let submitted = delivery.submit(request_id, content, &now);
                match submitted {
                    Ok((mut accepted, effects)) => {
                        dispatch_turn(
                            effects,
                            Some(&accepted.request_id),
                            settings,
                            &mut state,
                            store.as_ref(),
                            &conversation_id,
                            &routing,
                            &harness,
                            &mut delivery,
                        )
                        .await;
                        if let Some(recorded) = delivery.state().ledger.get(&accepted.request_id) {
                            accepted.state = recorded.clone();
                        }
                        let _ = reply.send(Ok(accepted));
                    }
                    Err(error) => {
                        let _ = reply.send(Err(error));
                    }
                }
            }
            ConversationActorMessage::ProviderTurnEnded { outcome } => {
                #[cfg(test)]
                routing.lock().unwrap().observations.push("Process");
                let _ = conversation_step(&mut state, ConversationEvent::TurnSettled);
                if let Some(req_id) = delivery.state().active_request_id().map(str::to_string) {
                    let gen = delivery.state().generation;
                    if let Ok(effects) = delivery.handle_event(
                        TurnDeliveryEvent::TurnEnded {
                            request_id: req_id,
                            generation: gen,
                            outcome,
                        },
                        &actor_now_iso(),
                    ) {
                        routing
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .pending_commit = false;
                        dispatch_turn(
                            effects,
                            None,
                            LocalChatTurnSettings::default(),
                            &mut state,
                            store.as_ref(),
                            &conversation_id,
                            &routing,
                            &harness,
                            &mut delivery,
                        )
                        .await;
                    }
                }
            }
            ConversationActorMessage::ProviderConfirmed { provider_turn_id } => {
                if let Some(req_id) = delivery.state().active_request_id().map(str::to_string) {
                    let gen = delivery.state().generation;
                    let _ = delivery.handle_event(
                        TurnDeliveryEvent::ProviderConfirmed {
                            request_id: req_id,
                            generation: gen,
                            provider_turn_id,
                        },
                        &actor_now_iso(),
                    );
                }
            }
            ConversationActorMessage::ProviderCrashed { reason } => {
                let _ = conversation_step(&mut state, ConversationEvent::TurnSettled);
                let gen = delivery.state().generation;
                if delivery
                    .handle_event(
                        TurnDeliveryEvent::ProviderCrashed {
                            generation: gen,
                            reason,
                        },
                        &actor_now_iso(),
                    )
                    .is_ok()
                {
                    routing
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .pending_commit = false;
                }
            }
            ConversationActorMessage::Queue { action, reply } => {
                let result = match &mut delivery {
                    ActorDelivery::Persistent(coord) => coord
                        .recover(action, &actor_now_iso())
                        .await
                        .map_err(|e| LocalChatSessionError::SendFailed(e.to_string())),
                    ActorDelivery::InMemory(_) => Err(LocalChatSessionError::SendFailed(
                        "Queue requires durable storage".into(),
                    )),
                };
                match result {
                    Ok((view, effects)) => {
                        dispatch_turn(
                            effects,
                            None,
                            LocalChatTurnSettings::default(),
                            &mut state,
                            store.as_ref(),
                            &conversation_id,
                            &routing,
                            &harness,
                            &mut delivery,
                        )
                        .await;
                        let _ = reply.send(Ok(view));
                    }
                    Err(e) => {
                        let _ = reply.send(Err(e));
                    }
                }
            }
            ConversationActorMessage::DiscardQueued { request_id, reply } => {
                let res = delivery
                    .handle_event(
                        TurnDeliveryEvent::DiscardQueued { request_id },
                        &actor_now_iso(),
                    )
                    .map(|_| ());
                let _ = reply.send(res);
            }
            ConversationActorMessage::Compact { reply } => {
                let effects = conversation_step(&mut state, ConversationEvent::CompactSession);
                let result = if effects.contains(&ConversationEffect::CompactSession) {
                    harness.compact_session(&state.session_id).await
                } else {
                    Err(LocalChatSessionError::SessionNotFound(format!(
                        "session '{}' is not active",
                        state.session_id
                    )))
                };
                let _ = reply.send(result);
            }
            ConversationActorMessage::Interrupt {
                expected_turn_id,
                reply,
            } => {
                let effects = conversation_step(&mut state, ConversationEvent::InterruptTurn);
                for effect in &effects {
                    if matches!(effect, ConversationEffect::CancelPendingPermissions { .. }) {
                        permission_bridge.fail_pending_permissions_for_session_with_cause(
                            &state.session_id,
                            crate::permissions::FailClosedCause::Interrupted,
                            "Turn interrupted",
                        );
                    }
                }
                let result = if effects.contains(&ConversationEffect::InterruptTurn) {
                    harness
                        .interrupt_turn(&state.session_id, expected_turn_id.as_deref())
                        .await
                } else {
                    Err(LocalChatSessionError::SessionNotFound(
                        state.session_id.clone(),
                    ))
                };
                let _ = reply.send(result);
            }
            ConversationActorMessage::Steer {
                expected_turn_id,
                content,
                reply,
            } => {
                let effects = conversation_step(&mut state, ConversationEvent::SteerTurn);
                if !effects.contains(&ConversationEffect::SteerTurn) {
                    let _ = reply.send(Err(LocalChatSessionError::SessionNotFound(
                        state.session_id.clone(),
                    )));
                    continue;
                }
                let (settled, pending) = oneshot::channel();
                steer = Some(pending);
                let session_id = state.session_id.clone();
                let (harness, routing) = (harness.clone(), routing.clone());
                tokio::spawn(async move {
                    let result = harness
                        .steer_turn(&session_id, &expected_turn_id, content)
                        .await;
                    if let Some(turn) = result.as_ref().ok().filter(|id| **id != expected_turn_id) {
                        routing
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .follow(turn.clone());
                    }
                    let _ = settled.send(());
                    let _ = reply.send(result);
                });
            }
            ConversationActorMessage::RefreshGate { gate, reply } => {
                let effects = conversation_step(
                    &mut state,
                    ConversationEvent::RefreshGate { gate: gate.clone() },
                );
                let result = if effects.contains(&ConversationEffect::RefreshGate) {
                    harness
                        .send_message(
                            &state.session_id,
                            &crate::gate::gate_refresh_turn(&gate),
                            LocalChatTurnSettings::default(),
                        )
                        .await
                        .map(|()| true)
                } else {
                    Err(LocalChatSessionError::SessionNotFound(format!(
                        "session '{}' is not active",
                        state.session_id
                    )))
                };
                let _ = reply.send(result);
            }
            ConversationActorMessage::SetRecordingWorktree { worktree, reply } => {
                let _ = conversation_step(
                    &mut state,
                    ConversationEvent::SetRecordingWorktree { worktree },
                );
                let _ = reply.send(Ok(()));
            }
            ConversationActorMessage::PermissionRequested { request_id } => {
                let _ = conversation_step(
                    &mut state,
                    ConversationEvent::PermissionRequested { request_id },
                );
            }
            ConversationActorMessage::PermissionResolved { request_id } => {
                let _ = conversation_step(
                    &mut state,
                    ConversationEvent::PermissionResolved { request_id },
                );
            }
            ConversationActorMessage::Snapshot { reply } => {
                let _ = reply.send(ConversationSnapshot::capture(&state, &conversation_id));
            }
            ConversationActorMessage::Close { reply, replacement } => {
                if replacement {
                    if state.phase != ConversationPhase::Active
                        || delivery.state().active_request_id().is_some()
                    {
                        let _ = reply.send(Err(LocalChatSessionError::SessionExists(
                            conversation_id.clone(),
                        )));
                        continue;
                    }
                    permission_bridge.fail_pending_permissions_for_session_with_cause(
                        &state.session_id,
                        crate::permissions::FailClosedCause::SessionReplaced,
                        "Session generation was replaced",
                    );
                }
                let effects = conversation_step(&mut state, ConversationEvent::CloseRequested);
                let result = execute_terminal_effects(
                    &state.session_id,
                    &effects,
                    &harness,
                    &permission_bridge,
                    &on_cleanup,
                    "Local chat session closed",
                )
                .await;
                drop(lease);
                let _ = reply.send(result);
                break;
            }
            ConversationActorMessage::RuntimeExited => {
                let effects = conversation_step(&mut state, ConversationEvent::RuntimeExited);
                let _ = execute_terminal_effects(
                    &state.session_id,
                    &effects,
                    &harness,
                    &permission_bridge,
                    &on_cleanup,
                    "Local chat session exited",
                )
                .await;
                break;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_terminal_effects(
    session_id: &str,
    effects: &[ConversationEffect],
    harness: &Arc<dyn LocalChatHarness>,
    permission_bridge: &PermissionBridge,
    on_cleanup: &Arc<dyn Fn() + Send + Sync>,
    cancel_reason: &str,
) -> Result<(), LocalChatSessionError> {
    let mut result = Ok(());
    for effect in effects {
        match effect {
            ConversationEffect::CancelPendingPermissions { .. } => {
                permission_bridge.fail_pending_permissions_for_session(session_id, cancel_reason);
            }
            ConversationEffect::CloseHarness => {
                result = harness.close_session(session_id).await;
            }
            ConversationEffect::CleanupSession => {
                on_cleanup();
            }
            ConversationEffect::SendTurn
            | ConversationEffect::InterruptTurn
            | ConversationEffect::SteerTurn
            | ConversationEffect::CompactSession
            | ConversationEffect::RefreshGate
            | ConversationEffect::UpdateRecordingWorktree { .. } => {}
        }
    }
    result
}

#[allow(clippy::too_many_arguments)] // Borrow the actor resources without cloning ownership.
async fn dispatch_turn(
    effects: Vec<TurnDeliveryEffect>,
    // The message being submitted now. Any other one waited in the queue.
    submitted: Option<&str>,
    settings: LocalChatTurnSettings,
    state: &mut ConversationState,
    store: Option<&LocalChatStore>,
    conversation_id: &str,
    routing: &std::sync::Mutex<Routing>,
    harness: &Arc<dyn LocalChatHarness>,
    delivery: &mut ActorDelivery,
) {
    for effect in effects {
        if let TurnDeliveryEffect::DispatchToProvider {
            prompt, request_id, ..
        } = effect
        {
            let _ = conversation_step(state, ConversationEvent::SendTurn);
            if state.harness_kind == LocalChatHarnessKind::Acp {
                if let Some(store) = store {
                    let now = actor_now_iso();
                    let _ = crate::acp_transcript::append_user_message(
                        store,
                        conversation_id,
                        &prompt,
                        &now,
                    );
                }
            }
            let input = DispatchedInput {
                queued: submitted != Some(request_id.as_str()),
                request_id,
                content: prompt.clone(),
            };
            begin_dispatch(routing, input).await;
            if let Err(error) = harness
                .send_message(&state.session_id, &prompt, settings.clone())
                .await
            {
                routing
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .active = false;
                let gen = delivery.state().generation;
                let _ = delivery.handle_event(
                    TurnDeliveryEvent::ProviderCrashed {
                        generation: gen,
                        reason: error.to_string(),
                    },
                    &actor_now_iso(),
                );
                let _ = conversation_step(state, ConversationEvent::TurnSettled);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_step_transitions_through_lifecycle_and_cancels_permissions_on_close() {
        let mut state =
            ConversationState::new("session-1".into(), LocalChatHarnessKind::Claude, None, None);
        assert_eq!(state.phase, ConversationPhase::Starting);

        let effects = conversation_step(&mut state, ConversationEvent::Started);
        assert!(effects.is_empty());
        assert_eq!(state.phase, ConversationPhase::Active);

        let effects = conversation_step(&mut state, ConversationEvent::SendTurn);
        assert_eq!(effects, vec![ConversationEffect::SendTurn]);
        assert!(state.turn_in_flight);

        let effects = conversation_step(
            &mut state,
            ConversationEvent::PermissionRequested {
                request_id: "perm-1".into(),
            },
        );
        assert!(effects.is_empty());
        assert!(state.pending_permissions.contains("perm-1"));

        let effects = conversation_step(&mut state, ConversationEvent::CloseRequested);
        assert_eq!(state.phase, ConversationPhase::Closed);
        assert!(!state.turn_in_flight);
        assert!(state.pending_permissions.is_empty());
        assert_eq!(
            effects,
            vec![
                ConversationEffect::CancelPendingPermissions {
                    request_ids: vec!["perm-1".into()],
                },
                ConversationEffect::CloseHarness,
                ConversationEffect::CleanupSession,
            ]
        );

        // Closed sessions ignore further sends
        let effects = conversation_step(&mut state, ConversationEvent::SendTurn);
        assert!(effects.is_empty());
    }
}
