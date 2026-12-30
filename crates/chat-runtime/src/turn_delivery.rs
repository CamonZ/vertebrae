//! Pure Turn Attempt Ledger, FIFO queue runner, and SQLite-backed coordinator.
//!
//! Enforces one strict invariant: **never auto-retry once prompt bytes have
//! been handed to a provider**. Every send is persisted atomically in SQLite
//! WAL before returning [`Accepted`], deduplicated by client `request_id`,
//! drained in strict FIFO order at most once per turn completion, and paused
//! as [`TurnAttemptState::Uncertain`] if the provider crashes while a turn is
//! in `Dispatched`.

use std::collections::{BTreeMap, VecDeque};

use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::store::{
    AcpTranscriptEntry, LocalChatStore, StoreError, TurnAttemptState as StoreAttemptState,
};
use crate::turn_delivery_core::{
    core_step, CoreAttemptStatus, CoreEvent, CoreLedgerEntry, CoreOutcome, CoreState,
};

/// Terminal outcome of a completed turn attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum TurnCompletionOutcome {
    Succeeded,
    Failed,
    Interrupted,
}

impl From<TurnCompletionOutcome> for CoreOutcome {
    fn from(value: TurnCompletionOutcome) -> Self {
        match value {
            TurnCompletionOutcome::Succeeded => Self::Succeeded,
            TurnCompletionOutcome::Failed => Self::Failed,
            TurnCompletionOutcome::Interrupted => Self::Interrupted,
        }
    }
}

/// Discriminated union representing the exact lifecycle state of a turn attempt.
///
/// Maps 1-to-1 to `TurnDelivery.tla` and the Lean 4 `core_step` proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TurnAttemptState {
    Queued {
        request_id: String,
    },
    Dispatched {
        request_id: String,
        generation: u64,
    },
    Confirmed {
        request_id: String,
        generation: u64,
        provider_turn_id: String,
    },
    Completed {
        request_id: String,
        outcome: TurnCompletionOutcome,
    },
    Uncertain {
        request_id: String,
        generation: u64,
        reason: String,
    },
}

impl TurnAttemptState {
    /// Returns the client `request_id` owning this attempt.
    pub fn request_id(&self) -> &str {
        match self {
            Self::Queued { request_id }
            | Self::Dispatched { request_id, .. }
            | Self::Confirmed { request_id, .. }
            | Self::Completed { request_id, .. }
            | Self::Uncertain { request_id, .. } => request_id,
        }
    }

    /// Maps to the SQLite `turn_attempts.state` column representation.
    pub fn store_state(&self) -> StoreAttemptState {
        match self {
            Self::Queued { .. } => StoreAttemptState::Queued,
            Self::Dispatched { .. } => StoreAttemptState::Dispatched,
            Self::Confirmed { .. } => StoreAttemptState::Confirmed,
            Self::Completed { .. } => StoreAttemptState::Completed,
            Self::Uncertain { .. } => StoreAttemptState::Uncertain,
        }
    }

    fn core_status(&self) -> CoreAttemptStatus {
        match self {
            Self::Queued { .. } => CoreAttemptStatus::Queued,
            Self::Dispatched { .. } => CoreAttemptStatus::Dispatched,
            Self::Confirmed { .. } => CoreAttemptStatus::Confirmed,
            Self::Completed { .. } => CoreAttemptStatus::Completed,
            Self::Uncertain { .. } => CoreAttemptStatus::Uncertain,
        }
    }
}

/// Typed acknowledgement returned after atomic SQLite WAL commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Accepted {
    pub request_id: String,
    pub state: TurnAttemptState,
    pub deduplicated: bool,
}

/// A queued prompt waiting for its turn in strict FIFO order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct QueuedPrompt {
    pub request_id: String,
    pub prompt: String,
}

/// Pure state of a single conversation's turn delivery ledger and queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnDeliveryState {
    pub generation: u64,
    pub queue_paused: bool,
    pub queue: VecDeque<QueuedPrompt>,
    pub active: Option<TurnAttemptState>,
    pub ledger: BTreeMap<String, TurnAttemptState>,
    pub dispatched_order: Vec<String>,
}

impl Default for TurnDeliveryState {
    fn default() -> Self {
        Self::new(1)
    }
}

impl TurnDeliveryState {
    pub fn new(initial_generation: u64) -> Self {
        Self {
            generation: initial_generation.max(1),
            queue_paused: false,
            queue: VecDeque::new(),
            active: None,
            ledger: BTreeMap::new(),
            dispatched_order: Vec::new(),
        }
    }

    /// Returns true if any attempt in the ledger is currently `Uncertain`.
    pub fn has_uncertain_attempt(&self) -> bool {
        self.ledger
            .values()
            .any(|state| matches!(state, TurnAttemptState::Uncertain { .. }))
    }

    /// Returns the currently active `request_id`, if any.
    pub fn active_request_id(&self) -> Option<&str> {
        self.active.as_ref().map(TurnAttemptState::request_id)
    }
}

/// Input events to the pure [`turn_delivery_step`] transition function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnDeliveryEvent {
    Submit {
        request_id: String,
        prompt: String,
    },
    ProviderConfirmed {
        request_id: String,
        generation: u64,
        provider_turn_id: String,
    },
    TurnEnded {
        request_id: String,
        generation: u64,
        outcome: TurnCompletionOutcome,
    },
    ProviderCrashed {
        generation: u64,
        reason: String,
    },
    ReconcileUncertain {
        request_id: String,
        confirmed_provider_turn_id: Option<String>,
        outcome: Option<TurnCompletionOutcome>,
    },
    PauseQueue,
    ResumeQueue,
    DiscardQueued {
        request_id: String,
    },
}

/// Side effects emitted by [`turn_delivery_step`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnDeliveryEffect {
    Deduplicated {
        request_id: String,
        state: TurnAttemptState,
    },
    PersistQueued {
        request_id: String,
        prompt: String,
    },
    DispatchToProvider {
        request_id: String,
        generation: u64,
        prompt: String,
    },
    PersistConfirmed {
        request_id: String,
        provider_turn_id: String,
    },
    PersistCompleted {
        request_id: String,
        outcome: TurnCompletionOutcome,
    },
    PersistUncertain {
        request_id: String,
        generation: u64,
        reason: String,
    },
    PersistQueuePaused {
        paused: bool,
    },
    RemoveQueued {
        request_id: String,
    },
}

/// Maps string `request_id`s to compact `u64` IDs for delegating to the
/// Lean-verified [`core_step`] transition function.
struct IdInterner {
    to_id: BTreeMap<String, u64>,
    to_str: Vec<String>,
}

impl IdInterner {
    fn new() -> Self {
        Self {
            to_id: BTreeMap::new(),
            to_str: Vec::new(),
        }
    }

    fn intern(&mut self, s: &str) -> u64 {
        if let Some(&id) = self.to_id.get(s) {
            return id;
        }
        let id = self.to_str.len() as u64;
        self.to_str.push(s.to_string());
        self.to_id.insert(s.to_string(), id);
        id
    }

    fn resolve(&self, id: u64) -> Option<&str> {
        self.to_str.get(id as usize).map(String::as_str)
    }

    fn build_core_state(&mut self, state: &TurnDeliveryState) -> CoreState {
        let active = state.active.as_ref().map(|a| self.intern(a.request_id()));
        let active_confirmed = matches!(state.active, Some(TurnAttemptState::Confirmed { .. }));
        let queue = state
            .queue
            .iter()
            .map(|q| self.intern(&q.request_id))
            .collect();
        let ledger = state
            .ledger
            .iter()
            .map(|(k, v)| CoreLedgerEntry {
                request_id: self.intern(k),
                status: v.core_status(),
            })
            .collect();
        let dispatched_history = state
            .dispatched_order
            .iter()
            .map(|id| self.intern(id))
            .collect();
        CoreState {
            queue_paused: state.queue_paused,
            active,
            active_confirmed,
            queue,
            ledger,
            dispatched_history,
        }
    }
}

/// Pure, zero-I/O state transition function for turn delivery and queue draining.
///
/// Delegates core queue, deduplication, dispatch, and crash decisions to the
/// Lean-verified [`core_step`] function in [`crate::turn_delivery_core`].
#[allow(clippy::too_many_lines)]
pub fn turn_delivery_step(
    state: &mut TurnDeliveryState,
    event: TurnDeliveryEvent,
) -> Vec<TurnDeliveryEffect> {
    let mut effects = Vec::new();
    match event {
        TurnDeliveryEvent::Submit { request_id, prompt } => {
            handle_submit(state, request_id, prompt, &mut effects);
        }
        TurnDeliveryEvent::ProviderConfirmed {
            request_id,
            generation,
            provider_turn_id,
        } => {
            handle_provider_confirmed(
                state,
                request_id,
                generation,
                provider_turn_id,
                &mut effects,
            );
        }
        TurnDeliveryEvent::TurnEnded {
            request_id,
            generation,
            outcome,
        } => {
            handle_turn_ended(state, request_id, generation, outcome, &mut effects);
        }
        TurnDeliveryEvent::ProviderCrashed { generation, reason } => {
            handle_provider_crashed(state, generation, reason, &mut effects);
        }
        TurnDeliveryEvent::ReconcileUncertain {
            request_id,
            confirmed_provider_turn_id,
            outcome,
        } => {
            handle_reconcile_uncertain(
                state,
                request_id,
                confirmed_provider_turn_id,
                outcome,
                &mut effects,
            );
        }
        TurnDeliveryEvent::PauseQueue => {
            let mut interner = IdInterner::new();
            let core_state = interner.build_core_state(state);
            let res = core_step(core_state, CoreEvent::PauseQueue);
            if state.queue_paused != res.next_state.queue_paused {
                state.queue_paused = res.next_state.queue_paused;
                effects.push(TurnDeliveryEffect::PersistQueuePaused { paused: true });
            }
        }
        TurnDeliveryEvent::ResumeQueue => {
            let mut interner = IdInterner::new();
            let core_state = interner.build_core_state(state);
            let res = core_step(core_state, CoreEvent::ResumeQueue);
            if state.queue_paused != res.next_state.queue_paused {
                state.queue_paused = res.next_state.queue_paused;
                effects.push(TurnDeliveryEffect::PersistQueuePaused { paused: false });
            }
            apply_core_dispatch(state, &interner, res.dispatched, &mut effects);
        }
        TurnDeliveryEvent::DiscardQueued { request_id } => {
            let mut interner = IdInterner::new();
            let core_state = interner.build_core_state(state);
            let id = interner.intern(&request_id);
            let res = core_step(core_state, CoreEvent::DiscardQueued(id));
            if res.discarded {
                if let Some(pos) = state.queue.iter().position(|q| q.request_id == request_id) {
                    state.queue.remove(pos);
                }
                let completed = TurnAttemptState::Completed {
                    request_id: request_id.clone(),
                    outcome: TurnCompletionOutcome::Interrupted,
                };
                state.ledger.insert(request_id.clone(), completed);
                effects.push(TurnDeliveryEffect::RemoveQueued { request_id });
            }
        }
    }
    effects
}

fn apply_core_dispatch(
    state: &mut TurnDeliveryState,
    interner: &IdInterner,
    dispatched: Option<u64>,
    effects: &mut Vec<TurnDeliveryEffect>,
) {
    let Some(dispatched_id) = dispatched else {
        return;
    };
    let Some(req_id) = interner.resolve(dispatched_id) else {
        return;
    };
    let Some(pos) = state.queue.iter().position(|q| q.request_id == req_id) else {
        return;
    };
    let Some(next) = state.queue.remove(pos) else {
        return;
    };
    let dispatched_state = TurnAttemptState::Dispatched {
        request_id: next.request_id.clone(),
        generation: state.generation,
    };
    state
        .ledger
        .insert(next.request_id.clone(), dispatched_state.clone());
    state.active = Some(dispatched_state);
    state.dispatched_order.push(next.request_id.clone());
    effects.push(TurnDeliveryEffect::DispatchToProvider {
        request_id: next.request_id,
        generation: state.generation,
        prompt: next.prompt,
    });
}

fn handle_submit(
    state: &mut TurnDeliveryState,
    request_id: String,
    prompt: String,
    effects: &mut Vec<TurnDeliveryEffect>,
) {
    let mut interner = IdInterner::new();
    let core_state = interner.build_core_state(state);
    let id = interner.intern(&request_id);
    let res = core_step(core_state, CoreEvent::Submit(id));
    if res.deduplicated {
        if let Some(existing) = state.ledger.get(&request_id).cloned() {
            effects.push(TurnDeliveryEffect::Deduplicated {
                request_id,
                state: existing,
            });
        }
        return;
    }
    let queued_state = TurnAttemptState::Queued {
        request_id: request_id.clone(),
    };
    state.ledger.insert(request_id.clone(), queued_state);
    state.queue.push_back(QueuedPrompt {
        request_id: request_id.clone(),
        prompt: prompt.clone(),
    });
    effects.push(TurnDeliveryEffect::PersistQueued { request_id, prompt });
    apply_core_dispatch(state, &interner, res.dispatched, effects);
}

fn handle_provider_confirmed(
    state: &mut TurnDeliveryState,
    request_id: String,
    generation: u64,
    provider_turn_id: String,
    effects: &mut Vec<TurnDeliveryEffect>,
) {
    let generation_matches = matches!(
        &state.active,
        Some(TurnAttemptState::Dispatched {
            generation: active_gen,
            ..
        }) if *active_gen == generation
    );
    if !generation_matches {
        return;
    }
    let mut interner = IdInterner::new();
    let core_state = interner.build_core_state(state);
    let id = interner.intern(&request_id);
    let res = core_step(core_state, CoreEvent::Confirm(id));
    if res.next_state.active_confirmed {
        let confirmed = TurnAttemptState::Confirmed {
            request_id: request_id.clone(),
            generation,
            provider_turn_id: provider_turn_id.clone(),
        };
        state.ledger.insert(request_id.clone(), confirmed.clone());
        state.active = Some(confirmed);
        effects.push(TurnDeliveryEffect::PersistConfirmed {
            request_id,
            provider_turn_id,
        });
    }
}

fn handle_turn_ended(
    state: &mut TurnDeliveryState,
    request_id: String,
    generation: u64,
    outcome: TurnCompletionOutcome,
    effects: &mut Vec<TurnDeliveryEffect>,
) {
    let generation_matches = match &state.active {
        Some(
            TurnAttemptState::Dispatched {
                generation: active_gen,
                ..
            }
            | TurnAttemptState::Confirmed {
                generation: active_gen,
                ..
            },
        ) => *active_gen == generation,
        Some(
            TurnAttemptState::Queued { .. }
            | TurnAttemptState::Completed { .. }
            | TurnAttemptState::Uncertain { .. },
        )
        | None => false,
    };
    if !generation_matches {
        return;
    }
    let mut interner = IdInterner::new();
    let core_state = interner.build_core_state(state);
    let id = interner.intern(&request_id);
    let res = core_step(core_state, CoreEvent::TurnEnded(id, outcome.into()));
    if state.active.as_ref().map(TurnAttemptState::request_id) != Some(request_id.as_str()) {
        return;
    }
    let completed = TurnAttemptState::Completed {
        request_id: request_id.clone(),
        outcome,
    };
    state.ledger.insert(request_id.clone(), completed);
    state.active = None;
    effects.push(TurnDeliveryEffect::PersistCompleted {
        request_id,
        outcome,
    });
    if res.next_state.queue_paused && !state.queue_paused {
        state.queue_paused = true;
        effects.push(TurnDeliveryEffect::PersistQueuePaused { paused: true });
    }
    apply_core_dispatch(state, &interner, res.dispatched, effects);
}

fn handle_provider_crashed(
    state: &mut TurnDeliveryState,
    generation: u64,
    reason: String,
    effects: &mut Vec<TurnDeliveryEffect>,
) {
    if generation != state.generation {
        return;
    }
    let mut interner = IdInterner::new();
    let core_state = interner.build_core_state(state);
    let res = core_step(core_state, CoreEvent::ProviderCrashed);
    match state.active.take() {
        Some(TurnAttemptState::Dispatched {
            request_id,
            generation: active_gen,
        }) if active_gen == generation && res.paused_uncertain => {
            let uncertain = TurnAttemptState::Uncertain {
                request_id: request_id.clone(),
                generation,
                reason: reason.clone(),
            };
            state.ledger.insert(request_id.clone(), uncertain);
            effects.push(TurnDeliveryEffect::PersistUncertain {
                request_id,
                generation,
                reason,
            });
            if res.next_state.queue_paused && !state.queue_paused {
                state.queue_paused = true;
                effects.push(TurnDeliveryEffect::PersistQueuePaused { paused: true });
            }
        }
        Some(TurnAttemptState::Confirmed {
            request_id,
            generation: active_gen,
            ..
        }) if active_gen == generation => {
            let completed = TurnAttemptState::Completed {
                request_id: request_id.clone(),
                outcome: TurnCompletionOutcome::Failed,
            };
            state.ledger.insert(request_id.clone(), completed);
            effects.push(TurnDeliveryEffect::PersistCompleted {
                request_id,
                outcome: TurnCompletionOutcome::Failed,
            });
            if res.next_state.queue_paused && !state.queue_paused {
                state.queue_paused = true;
                effects.push(TurnDeliveryEffect::PersistQueuePaused { paused: true });
            }
        }
        Some(other) => {
            state.active = Some(other);
        }
        None => {}
    }
    state.generation = state.generation.saturating_add(1);
}

fn handle_reconcile_uncertain(
    state: &mut TurnDeliveryState,
    request_id: String,
    confirmed_provider_turn_id: Option<String>,
    outcome: Option<TurnCompletionOutcome>,
    effects: &mut Vec<TurnDeliveryEffect>,
) {
    let is_uncertain = matches!(
        state.ledger.get(&request_id),
        Some(TurnAttemptState::Uncertain { .. })
    );
    if !is_uncertain {
        return;
    }
    if let Some(outcome) = outcome {
        let completed = TurnAttemptState::Completed {
            request_id: request_id.clone(),
            outcome,
        };
        state.ledger.insert(request_id.clone(), completed);
        effects.push(TurnDeliveryEffect::PersistCompleted {
            request_id,
            outcome,
        });
    } else if let Some(provider_turn_id) = confirmed_provider_turn_id {
        if state.active.is_none() {
            let confirmed = TurnAttemptState::Confirmed {
                request_id: request_id.clone(),
                generation: state.generation,
                provider_turn_id: provider_turn_id.clone(),
            };
            state.ledger.insert(request_id.clone(), confirmed.clone());
            state.active = Some(confirmed);
            effects.push(TurnDeliveryEffect::PersistConfirmed {
                request_id,
                provider_turn_id,
            });
        }
    }
}

/// SQLite-backed coordinator that persists [`turn_delivery_step`] transitions
/// atomically in `local-chat.db` (WAL) and manages incremental ACP transcripts.
pub struct TurnDeliveryCoordinator {
    conversation_id: String,
    store: LocalChatStore,
    state: TurnDeliveryState,
}

impl TurnDeliveryCoordinator {
    /// Create a fresh coordinator backed by `store` for `conversation_id`.
    ///
    /// Prefer [`Self::open`] when attaching to an existing conversation so
    /// persisted attempts, queued messages, and crash-recovery state are
    /// hydrated from SQLite.
    pub fn new(
        conversation_id: impl Into<String>,
        store: LocalChatStore,
        initial_generation: u64,
    ) -> Self {
        Self {
            conversation_id: conversation_id.into(),
            store,
            state: TurnDeliveryState::new(initial_generation),
        }
    }

    /// Open a coordinator for `conversation_id` and hydrate `turn_attempts`,
    /// `queued_messages`, and `queue_paused` from `store`.
    ///
    /// Any attempt found in `Dispatched` state is atomically marked `Uncertain`
    /// and the queue is paused so a restart never silently re-dispatches a
    /// prompt whose bytes may already have been written to a provider.
    #[allow(clippy::too_many_lines)]
    pub fn open(
        conversation_id: impl Into<String>,
        store: LocalChatStore,
        initial_generation: u64,
        now: &str,
    ) -> Result<Self, StoreError> {
        let conversation_id = conversation_id.into();
        let mut state = TurnDeliveryState::new(initial_generation);

        if let Some(conv) = store.get_conversation(&conversation_id)? {
            state.queue_paused = conv.queue_paused;
        }

        let attempts = store.list_turn_attempts(&conversation_id)?;
        let mut crash_recovered = false;
        let mut max_gen = state.generation;

        for attempt in attempts {
            let attempt_gen = attempt.generation.max(1);
            max_gen = max_gen.max(attempt_gen);
            let status = match attempt.state {
                StoreAttemptState::Queued => CoreAttemptStatus::Queued,
                StoreAttemptState::Dispatched => CoreAttemptStatus::Dispatched,
                StoreAttemptState::Confirmed => CoreAttemptStatus::Confirmed,
                StoreAttemptState::Completed => CoreAttemptStatus::Completed,
                StoreAttemptState::Uncertain => CoreAttemptStatus::Uncertain,
            };
            let mapped = match crate::turn_delivery_core::recover_status(status) {
                CoreAttemptStatus::Queued => TurnAttemptState::Queued {
                    request_id: attempt.request_id.clone(),
                },
                CoreAttemptStatus::Uncertain if matches!(status, CoreAttemptStatus::Dispatched) => {
                    crash_recovered = true;
                    state.dispatched_order.push(attempt.request_id.clone());
                    TurnAttemptState::Uncertain {
                        request_id: attempt.request_id.clone(),
                        generation: attempt_gen,
                        reason: "process restarted while turn was dispatched".to_string(),
                    }
                }
                CoreAttemptStatus::Confirmed => {
                    state.dispatched_order.push(attempt.request_id.clone());
                    let confirmed = TurnAttemptState::Confirmed {
                        request_id: attempt.request_id.clone(),
                        generation: attempt_gen,
                        provider_turn_id: attempt.provider_turn_id.unwrap_or_default(),
                    };
                    state.active = Some(confirmed.clone());
                    confirmed
                }
                CoreAttemptStatus::Completed => {
                    if attempt.generation > 0 {
                        state.dispatched_order.push(attempt.request_id.clone());
                    }
                    let outcome = match attempt.error_message.as_deref() {
                        None => TurnCompletionOutcome::Succeeded,
                        Some("turn interrupted") => TurnCompletionOutcome::Interrupted,
                        Some(_) => TurnCompletionOutcome::Failed,
                    };
                    TurnAttemptState::Completed {
                        request_id: attempt.request_id.clone(),
                        outcome,
                    }
                }
                CoreAttemptStatus::Dispatched | CoreAttemptStatus::Uncertain => {
                    state.dispatched_order.push(attempt.request_id.clone());
                    TurnAttemptState::Uncertain {
                        request_id: attempt.request_id.clone(),
                        generation: attempt_gen,
                        reason: attempt
                            .error_message
                            .unwrap_or_else(|| "uncertain turn attempt".to_string()),
                    }
                }
            };
            state.ledger.insert(attempt.request_id, mapped);
        }

        if crash_recovered {
            state.queue_paused = true;
            state.generation = max_gen.saturating_add(1);
            let uncertain_ids: Vec<String> = state
                .ledger
                .values()
                .filter_map(|s| match s {
                    TurnAttemptState::Uncertain { request_id, .. } => Some(request_id.clone()),
                    TurnAttemptState::Queued { .. }
                    | TurnAttemptState::Dispatched { .. }
                    | TurnAttemptState::Confirmed { .. }
                    | TurnAttemptState::Completed { .. } => None,
                })
                .collect();
            store.with_conn(|conn| {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                for req_id in &uncertain_ids {
                    tx.execute(
                        "UPDATE turn_attempts
                         SET state = ?1, error_message = ?2, updated_at = ?3
                         WHERE request_id = ?4 AND state = 'dispatched'",
                        params![
                            StoreAttemptState::Uncertain.as_str(),
                            "process restarted while turn was dispatched",
                            now,
                            req_id,
                        ],
                    )?;
                }
                tx.execute(
                    "UPDATE conversations SET queue_paused = 1, updated_at = ?1 WHERE id = ?2",
                    params![now, conversation_id],
                )?;
                tx.commit()?;
                Ok(())
            })?;
        } else {
            state.generation = max_gen;
        }

        let queued = store.list_queued_messages(&conversation_id)?;
        for msg in queued {
            state.queue.push_back(QueuedPrompt {
                request_id: msg.request_id.clone(),
                prompt: msg.content,
            });
            state
                .ledger
                .entry(msg.request_id.clone())
                .or_insert(TurnAttemptState::Queued {
                    request_id: msg.request_id,
                });
        }

        let mut coordinator = Self {
            conversation_id,
            store,
            state,
        };
        if let Some(TurnAttemptState::Confirmed { request_id, .. }) =
            coordinator.state.active.clone()
        {
            coordinator.handle_event(
                TurnDeliveryEvent::TurnEnded {
                    request_id,
                    generation: coordinator.state.generation,
                    outcome: TurnCompletionOutcome::Interrupted,
                },
                now,
            )?;
        }
        if coordinator.state.has_uncertain_attempt() && !coordinator.state.queue_paused {
            coordinator.handle_event(TurnDeliveryEvent::PauseQueue, now)?;
        }
        Ok(coordinator)
    }

    pub fn state(&self) -> &TurnDeliveryState {
        &self.state
    }

    /// Submit a turn request. Commits all resulting effects atomically in one
    /// SQLite WAL `IMMEDIATE` transaction before mutating in-memory state or
    /// returning [`Accepted`]. Retrying with the same `request_id` returns the
    /// recorded outcome without re-dispatching.
    pub fn submit(
        &mut self,
        request_id: impl Into<String>,
        prompt: impl Into<String>,
        now: &str,
    ) -> Result<(Accepted, Vec<TurnDeliveryEffect>), StoreError> {
        let request_id = request_id.into();
        let prompt = prompt.into();
        let mut next_state = self.state.clone();
        let effects = turn_delivery_step(
            &mut next_state,
            TurnDeliveryEvent::Submit {
                request_id: request_id.clone(),
                prompt,
            },
        );
        self.apply_effects_atomically(&effects, now)?;
        self.state = next_state;
        let deduplicated = effects
            .iter()
            .any(|e| matches!(e, TurnDeliveryEffect::Deduplicated { .. }));
        let current_state = self
            .state
            .ledger
            .get(&request_id)
            .cloned()
            .unwrap_or_else(|| TurnAttemptState::Queued {
                request_id: request_id.clone(),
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

    /// Apply any non-submit [`TurnDeliveryEvent`] and persist all of its effects
    /// in a single SQLite `IMMEDIATE` transaction before committing in-memory state.
    pub fn handle_event(
        &mut self,
        event: TurnDeliveryEvent,
        now: &str,
    ) -> Result<Vec<TurnDeliveryEffect>, StoreError> {
        let mut next_state = self.state.clone();
        let effects = turn_delivery_step(&mut next_state, event);
        self.apply_effects_atomically(&effects, now)?;
        self.state = next_state;
        Ok(effects)
    }

    /// Persist a streaming ACP transcript entry incrementally in SQLite WAL.
    /// Unsent queued prompts are never written here.
    pub fn append_acp_transcript_entry(
        &self,
        payload: &Value,
        now: &str,
    ) -> Result<AcpTranscriptEntry, StoreError> {
        self.store
            .append_acp_transcript_entry(&self.conversation_id, payload, now)
    }

    /// Load the incremental ACP transcript entries for this conversation in `seq` order.
    pub fn load_acp_transcript(&self) -> Result<Vec<AcpTranscriptEntry>, StoreError> {
        self.store.list_acp_transcript(&self.conversation_id)
    }

    fn apply_effects_atomically(
        &self,
        effects: &[TurnDeliveryEffect],
        now: &str,
    ) -> Result<(), StoreError> {
        if effects.is_empty()
            || effects
                .iter()
                .all(|e| matches!(e, TurnDeliveryEffect::Deduplicated { .. }))
        {
            return Ok(());
        }
        let conversation_id = &self.conversation_id;
        self.store.with_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for effect in effects {
                apply_single_effect_in_tx(&tx, conversation_id, effect, now)?;
            }
            tx.commit()?;
            Ok(())
        })
    }
}

#[allow(clippy::too_many_lines)]
fn apply_single_effect_in_tx(
    tx: &Transaction<'_>,
    conversation_id: &str,
    effect: &TurnDeliveryEffect,
    now: &str,
) -> Result<(), StoreError> {
    match effect {
        TurnDeliveryEffect::Deduplicated { .. } => Ok(()),
        TurnDeliveryEffect::PersistQueued { request_id, prompt } => {
            let exists: bool = tx
                .query_row(
                    "SELECT 1 FROM queued_messages WHERE request_id = ?1",
                    params![request_id],
                    |_| Ok(true),
                )
                .optional()?
                .unwrap_or(false);
            if !exists {
                let next_pos: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(position), -1) + 1
                     FROM queued_messages WHERE conversation_id = ?1",
                    params![conversation_id],
                    |row| row.get(0),
                )?;
                tx.execute(
                    "INSERT INTO queued_messages
                     (conversation_id, position, request_id, content, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![conversation_id, next_pos, request_id, prompt, now],
                )?;
            }
            Ok(())
        }
        TurnDeliveryEffect::DispatchToProvider {
            request_id,
            generation,
            prompt,
        } => {
            tx.execute(
                "DELETE FROM queued_messages WHERE conversation_id = ?1 AND request_id = ?2",
                params![conversation_id, request_id],
            )?;
            let gen_i64 = i64::try_from(*generation).unwrap_or(i64::MAX);
            tx.execute(
                "INSERT INTO turn_attempts (
                    request_id, conversation_id, generation, provider_turn_id,
                    prompt_text, state, error_message, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, NULL, ?4, ?5, NULL, ?6, ?6)",
                params![
                    request_id,
                    conversation_id,
                    gen_i64,
                    prompt,
                    StoreAttemptState::Dispatched.as_str(),
                    now,
                ],
            )?;
            Ok(())
        }
        TurnDeliveryEffect::PersistConfirmed {
            request_id,
            provider_turn_id,
        } => {
            tx.execute(
                "UPDATE turn_attempts
                 SET state = ?1, provider_turn_id = ?2, updated_at = ?3
                 WHERE request_id = ?4",
                params![
                    StoreAttemptState::Confirmed.as_str(),
                    provider_turn_id,
                    now,
                    request_id,
                ],
            )?;
            Ok(())
        }
        TurnDeliveryEffect::PersistCompleted {
            request_id,
            outcome,
        } => {
            tx.execute(
                "UPDATE turn_attempts
                 SET state = ?1, error_message = ?2, updated_at = ?3
                 WHERE request_id = ?4",
                params![
                    StoreAttemptState::Completed.as_str(),
                    outcome_error(*outcome),
                    now,
                    request_id,
                ],
            )?;
            Ok(())
        }
        TurnDeliveryEffect::PersistUncertain {
            request_id, reason, ..
        } => {
            tx.execute(
                "UPDATE turn_attempts
                 SET state = ?1, error_message = ?2, updated_at = ?3
                 WHERE request_id = ?4",
                params![
                    StoreAttemptState::Uncertain.as_str(),
                    reason,
                    now,
                    request_id,
                ],
            )?;
            Ok(())
        }
        TurnDeliveryEffect::PersistQueuePaused { paused } => {
            tx.execute(
                "UPDATE conversations SET queue_paused = ?1, updated_at = ?2 WHERE id = ?3",
                params![i64::from(*paused), now, conversation_id],
            )?;
            Ok(())
        }
        TurnDeliveryEffect::RemoveQueued { request_id } => {
            let prompt: String = tx
                .query_row(
                    "SELECT content FROM queued_messages WHERE request_id = ?1",
                    params![request_id],
                    |row| row.get(0),
                )
                .optional()?
                .unwrap_or_default();
            tx.execute(
                "DELETE FROM queued_messages WHERE request_id = ?1",
                params![request_id],
            )?;
            tx.execute(
                "INSERT INTO turn_attempts (
                    request_id, conversation_id, generation, provider_turn_id,
                    prompt_text, state, error_message, created_at, updated_at
                 ) VALUES (?1, ?2, 0, NULL, ?3, ?4, ?5, ?6, ?6)
                 ON CONFLICT(request_id) DO UPDATE SET
                    state = excluded.state,
                    error_message = excluded.error_message,
                    updated_at = excluded.updated_at",
                params![
                    request_id,
                    conversation_id,
                    prompt,
                    StoreAttemptState::Completed.as_str(),
                    outcome_error(TurnCompletionOutcome::Interrupted),
                    now,
                ],
            )?;
            Ok(())
        }
    }
}

fn outcome_error(outcome: TurnCompletionOutcome) -> Option<&'static str> {
    match outcome {
        TurnCompletionOutcome::Succeeded => None,
        TurnCompletionOutcome::Failed => Some("turn failed"),
        TurnCompletionOutcome::Interrupted => Some("turn interrupted"),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum QueueAction {
    Inspect,
    Resume,
    Discard(Vec<String>),
    /// Takes back one waiting prompt. The others keep their places, and it is
    /// too late for one already handed over: the view then still names it.
    Cancel(String),
    Handled(String),
    Retry(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct QueueView {
    pub reason: Option<String>,
    pub waiting: Vec<QueuedPrompt>,
    pub uncertain: Option<QueuedPrompt>,
    /// Handed to the provider, which has not started its turn yet.
    #[serde(default)]
    pub dispatched: Option<QueuedPrompt>,
    /// Taken back before they were handed over, so they are never sent.
    #[serde(default)]
    pub cancelled: Vec<String>,
    pub paused: bool,
    pub active: bool,
}

impl TurnDeliveryCoordinator {
    async fn has_response(&self, turn: &str) -> Result<bool, StoreError> {
        let Some(conversation) = self.store.get_conversation(&self.conversation_id)? else {
            return Ok(false);
        };
        if conversation.harness == "acp" {
            let entries = crate::acp_transcript::load_entries(&self.store, &self.conversation_id)?;
            return Ok(entries.iter().any(|e| {
                e["kind"] == "assistant" && e["turnId"] == turn && e["parentToolUseId"].is_null()
            }));
        }
        Ok(crate::replay::completed_turn(conversation, turn.to_owned()).await)
    }

    async fn reconcile(
        &self,
        action: &QueueAction,
        next: &mut TurnDeliveryState,
        effects: &mut Vec<TurnDeliveryEffect>,
    ) -> Result<Option<QueuedPrompt>, StoreError> {
        let mut uncertain = None;
        if next.has_uncertain_attempt() {
            let attempts = self.store.list_turn_attempts(&self.conversation_id)?;

            for attempt in &attempts {
                let id = &attempt.request_id;
                if !matches!(
                    next.ledger.get(id),
                    Some(TurnAttemptState::Uncertain { .. })
                ) {
                    continue;
                }
                let linked = match attempt.provider_turn_id.as_deref() {
                    Some(turn)
                        if !turn.trim().is_empty()
                            && attempts
                                .iter()
                                .filter(|a| a.provider_turn_id.as_deref() == Some(turn))
                                .count()
                                == 1 =>
                    {
                        self.has_response(turn).await?
                    }
                    Some(_) | None => false,
                };
                let retry = matches!(action, QueueAction::Retry(key) if key == id);
                if linked || retry || matches!(action, QueueAction::Handled(key) if key == id) {
                    effects.extend(turn_delivery_step(
                        next,
                        TurnDeliveryEvent::ReconcileUncertain {
                            request_id: id.clone(),
                            confirmed_provider_turn_id: None,
                            outcome: Some(if retry && !linked {
                                TurnCompletionOutcome::Interrupted
                            } else {
                                TurnCompletionOutcome::Succeeded
                            }),
                        },
                    ));
                    if retry && !linked {
                        effects.extend(turn_delivery_step(
                            next,
                            TurnDeliveryEvent::Submit {
                                request_id: uuid::Uuid::new_v4().to_string(),
                                prompt: attempt.prompt_text.clone(),
                            },
                        ));
                    }
                } else {
                    uncertain = Some(QueuedPrompt {
                        request_id: id.clone(),
                        prompt: attempt.prompt_text.clone(),
                    });
                }
            }
        }
        Ok(uncertain)
    }

    fn dispatched_prompt(&self) -> Result<Option<QueuedPrompt>, StoreError> {
        let Some(TurnAttemptState::Dispatched { request_id, .. }) = &self.state.active else {
            return Ok(None);
        };
        let attempts = self.store.list_turn_attempts(&self.conversation_id)?;
        Ok(attempts
            .into_iter()
            .find(|attempt| attempt.request_id == *request_id)
            .map(|attempt| QueuedPrompt {
                request_id: attempt.request_id,
                prompt: attempt.prompt_text,
            }))
    }

    fn queue_view(&self, uncertain: Option<QueuedPrompt>) -> Result<QueueView, StoreError> {
        let state = &self.state;
        let reason = if !state.queue_paused {
            None
        } else if uncertain.is_some() {
            Some("Delivery uncertain")
        } else {
            Some(
                match state
                    .dispatched_order
                    .last()
                    .and_then(|id| state.ledger.get(id))
                {
                    Some(TurnAttemptState::Completed {
                        outcome: TurnCompletionOutcome::Failed,
                        ..
                    }) => "The previous turn failed",
                    Some(TurnAttemptState::Completed {
                        outcome: TurnCompletionOutcome::Interrupted,
                        ..
                    }) => "The previous turn was interrupted",
                    _ => "Review the queue before continuing",
                },
            )
        };
        Ok(QueueView {
            waiting: state.queue.iter().cloned().collect(),
            uncertain,
            dispatched: self.dispatched_prompt()?,
            cancelled: state
                .ledger
                .values()
                .filter(|attempt| matches!(attempt, TurnAttemptState::Completed { .. }))
                .map(TurnAttemptState::request_id)
                .filter(|id| !state.dispatched_order.iter().any(|sent| sent == id))
                .map(str::to_owned)
                .collect(),
            paused: state.queue_paused,
            active: state.active.is_some(),
            reason: reason.map(str::to_owned),
        })
    }

    pub(crate) async fn recover(
        &mut self,
        action: QueueAction,
        now: &str,
    ) -> Result<(QueueView, Vec<TurnDeliveryEffect>), StoreError> {
        if matches!(action, QueueAction::Inspect) && !self.state.has_uncertain_attempt() {
            return Ok((self.queue_view(None)?, Vec::new()));
        }
        let mut next = self.state.clone();
        let mut effects = Vec::new();
        let uncertain = self.reconcile(&action, &mut next, &mut effects).await?;
        // Nothing was handed over yet, so an unsettled turn does not matter.
        if let QueueAction::Cancel(request_id) = &action {
            effects.extend(turn_delivery_step(
                &mut next,
                TurnDeliveryEvent::DiscardQueued {
                    request_id: request_id.clone(),
                },
            ));
        }
        if !next.has_uncertain_attempt() {
            let resume = match action {
                QueueAction::Resume => true,
                QueueAction::Discard(ids)
                    if next.queue.iter().map(|q| &q.request_id).eq(ids.iter()) =>
                {
                    for request_id in ids {
                        effects.extend(turn_delivery_step(
                            &mut next,
                            TurnDeliveryEvent::DiscardQueued { request_id },
                        ));
                    }
                    true
                }
                // With nothing left to review, the next message must not wait.
                QueueAction::Cancel(_) => next.queue.is_empty(),
                QueueAction::Handled(_)
                | QueueAction::Retry(_)
                | QueueAction::Inspect
                | QueueAction::Discard(_) => false,
            };
            if resume && next.queue_paused {
                effects.extend(turn_delivery_step(
                    &mut next,
                    TurnDeliveryEvent::ResumeQueue,
                ));
            }
        }
        if !effects.is_empty() {
            self.apply_effects_atomically(&effects, now)?;
        }
        self.state = next;
        Ok((self.queue_view(uncertain)?, effects))
    }
}
