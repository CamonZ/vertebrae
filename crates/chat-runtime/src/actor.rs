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
pub struct ConversationSnapshot {
    pub session_id: String,
    pub harness_kind: LocalChatHarnessKind,
    pub phase: ConversationPhase,
    pub generation: u64,
    pub turn_in_flight: bool,
    pub gate: Option<LocalChatGateBinding>,
    pub recording_worktree: Option<PathBuf>,
    pub pending_permission_count: usize,
}

impl From<&ConversationState> for ConversationSnapshot {
    fn from(state: &ConversationState) -> Self {
        Self {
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
        reply: oneshot::Sender<Result<(), LocalChatSessionError>>,
    },
    RuntimeExited,
}

#[derive(Clone)]
pub(crate) struct ConversationHandle {
    harness_kind: LocalChatHarnessKind,
    tx: mpsc::Sender<ConversationActorMessage>,
}

impl ConversationHandle {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn spawn(
        session_id: String,
        conversation_id: String,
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
        tokio::spawn(run_conversation_actor(
            state,
            conversation_id,
            harness,
            permission_bridge,
            store,
            on_cleanup,
            rx,
        ));
        Self { harness_kind, tx }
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
        let _ = self.tx.try_send(ConversationActorMessage::RuntimeExited);
    }

    pub(crate) fn notify_turn_ended(&self, outcome: TurnCompletionOutcome) {
        let _ = self
            .tx
            .try_send(ConversationActorMessage::ProviderTurnEnded { outcome });
    }

    pub(crate) fn notify_provider_confirmed(&self, provider_turn_id: String) {
        let _ = self
            .tx
            .try_send(ConversationActorMessage::ProviderConfirmed { provider_turn_id });
    }

    pub(crate) fn notify_provider_crashed(&self, reason: String) {
        let _ = self
            .tx
            .try_send(ConversationActorMessage::ProviderCrashed { reason });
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
        let (reply, rx) = oneshot::channel();
        if self
            .tx
            .send(ConversationActorMessage::Close { reply })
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
    fn new(conversation_id: String, store: Option<LocalChatStore>, now: &str) -> Self {
        match store {
            Some(store) => {
                match TurnDeliveryCoordinator::open(conversation_id.clone(), store.clone(), 1, now)
                {
                    Ok(coord) => Self::Persistent(coord),
                    Err(_) => {
                        Self::Persistent(TurnDeliveryCoordinator::new(conversation_id, store, 1))
                    }
                }
            }
            None => Self::InMemory(TurnDeliveryState::new(1)),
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

#[allow(
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    clippy::too_many_arguments
)]
async fn run_conversation_actor(
    mut state: ConversationState,
    conversation_id: String,
    harness: Arc<dyn LocalChatHarness>,
    permission_bridge: PermissionBridge,
    store: Option<LocalChatStore>,
    on_cleanup: Arc<dyn Fn() + Send + Sync>,
    mut rx: mpsc::Receiver<ConversationActorMessage>,
) {
    let mut delivery = ActorDelivery::new(conversation_id.clone(), store.clone(), &actor_now_iso());
    while let Some(msg) = rx.recv().await {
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
                    Ok((accepted, effects)) => {
                        for effect in effects {
                            if let TurnDeliveryEffect::DispatchToProvider { prompt, .. } = effect {
                                let _ = conversation_step(&mut state, ConversationEvent::SendTurn);
                                if state.harness_kind == LocalChatHarnessKind::Acp {
                                    if let Some(store) = &store {
                                        let now = actor_now_iso();
                                        let _ = crate::acp_transcript::append_user_message(
                                            store,
                                            &conversation_id,
                                            &prompt,
                                            &now,
                                        );
                                    }
                                }
                                if let Err(error) = harness
                                    .send_message(&state.session_id, &prompt, settings.clone())
                                    .await
                                {
                                    let gen = delivery.state().generation;
                                    let _ = delivery.handle_event(
                                        TurnDeliveryEvent::ProviderCrashed {
                                            generation: gen,
                                            reason: error.to_string(),
                                        },
                                        &actor_now_iso(),
                                    );
                                    let _ = conversation_step(
                                        &mut state,
                                        ConversationEvent::TurnSettled,
                                    );
                                }
                            }
                        }
                        let _ = reply.send(Ok(accepted));
                    }
                    Err(error) => {
                        let _ = reply.send(Err(error));
                    }
                }
            }
            ConversationActorMessage::ProviderTurnEnded { outcome } => {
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
                        for effect in effects {
                            if let TurnDeliveryEffect::DispatchToProvider { prompt, .. } = effect {
                                let _ = conversation_step(&mut state, ConversationEvent::SendTurn);
                                if state.harness_kind == LocalChatHarnessKind::Acp {
                                    if let Some(store) = &store {
                                        let now = actor_now_iso();
                                        let _ = crate::acp_transcript::append_user_message(
                                            store,
                                            &conversation_id,
                                            &prompt,
                                            &now,
                                        );
                                    }
                                }
                                if let Err(error) = harness
                                    .send_message(
                                        &state.session_id,
                                        &prompt,
                                        LocalChatTurnSettings::default(),
                                    )
                                    .await
                                {
                                    let gen = delivery.state().generation;
                                    let _ = delivery.handle_event(
                                        TurnDeliveryEvent::ProviderCrashed {
                                            generation: gen,
                                            reason: error.to_string(),
                                        },
                                        &actor_now_iso(),
                                    );
                                    let _ = conversation_step(
                                        &mut state,
                                        ConversationEvent::TurnSettled,
                                    );
                                }
                            }
                        }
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
                let _ = delivery.handle_event(
                    TurnDeliveryEvent::ProviderCrashed {
                        generation: gen,
                        reason,
                    },
                    &actor_now_iso(),
                );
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
                let result = if effects.contains(&ConversationEffect::SteerTurn) {
                    harness
                        .steer_turn(&state.session_id, &expected_turn_id, content)
                        .await
                } else {
                    Err(LocalChatSessionError::SessionNotFound(
                        state.session_id.clone(),
                    ))
                };
                let _ = reply.send(result);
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
                let _ = reply.send(ConversationSnapshot::from(&state));
            }
            ConversationActorMessage::Close { reply } => {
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
