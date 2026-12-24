//! Pure, zero-dependency turn delivery step core for Lean 4 extraction via `cargo-hax`.
//!
//! Models unbounded FIFO queues and single-dispatch semantics so Lean 4 can
//! prove `DispatchedAtMostOnce`, `NoSilentDrop`, strict FIFO queue order, and
//! no-auto-retry crash handling over arbitrary queue lengths.
//!
//! [`crate::turn_delivery::turn_delivery_step`] delegates its transition
//! decisions to [`core_step`].

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CoreOutcome {
    Succeeded,
    Failed,
    Interrupted,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CoreAttemptStatus {
    Queued,
    Dispatched,
    Confirmed,
    Completed,
    Uncertain,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CoreLedgerEntry {
    pub request_id: u64,
    pub status: CoreAttemptStatus,
}

#[derive(Clone, PartialEq, Eq)]
pub struct CoreState {
    pub queue_paused: bool,
    pub active: Option<u64>,
    pub active_confirmed: bool,
    pub queue: Vec<u64>,
    pub ledger: Vec<CoreLedgerEntry>,
    pub dispatched_history: Vec<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CoreEvent {
    Submit(u64),
    Confirm(u64),
    TurnEnded(u64, CoreOutcome),
    ProviderCrashed,
    PauseQueue,
    ResumeQueue,
    DiscardQueued(u64),
}

#[derive(Clone, PartialEq, Eq)]
pub struct CoreStepResult {
    pub next_state: CoreState,
    pub dispatched: Option<u64>,
    pub enqueued: Option<u64>,
    pub deduplicated: bool,
    pub paused_uncertain: bool,
    pub discarded: bool,
}

pub fn ledger_contains(ledger: &[CoreLedgerEntry], id: u64) -> bool {
    let mut i = 0usize;
    while i < ledger.len() {
        if ledger[i].request_id == id {
            return true;
        }
        i += 1;
    }
    false
}

pub fn has_uncertain(ledger: &[CoreLedgerEntry]) -> bool {
    let mut i = 0usize;
    while i < ledger.len() {
        if matches!(ledger[i].status, CoreAttemptStatus::Uncertain) {
            return true;
        }
        i += 1;
    }
    false
}

fn upsert_ledger(
    mut ledger: Vec<CoreLedgerEntry>,
    id: u64,
    status: CoreAttemptStatus,
) -> Vec<CoreLedgerEntry> {
    let mut i = 0usize;
    while i < ledger.len() {
        if ledger[i].request_id == id {
            ledger[i].status = status;
            return ledger;
        }
        i += 1;
    }
    ledger.push(CoreLedgerEntry {
        request_id: id,
        status,
    });
    ledger
}

fn pop_queue_head(queue: Vec<u64>) -> (Option<u64>, Vec<u64>) {
    if queue.is_empty() {
        (None, queue)
    } else {
        let head = queue[0];
        let mut tail = Vec::new();
        let mut i = 1usize;
        while i < queue.len() {
            tail.push(queue[i]);
            i += 1;
        }
        (Some(head), tail)
    }
}

fn remove_from_queue(queue: Vec<u64>, target: u64) -> (Vec<u64>, bool) {
    let mut next = Vec::new();
    let mut removed = false;
    let mut i = 0usize;
    while i < queue.len() {
        if !removed && queue[i] == target {
            removed = true;
        } else {
            next.push(queue[i]);
        }
        i += 1;
    }
    (next, removed)
}

fn try_drain_core(mut state: CoreState) -> (CoreState, Option<u64>) {
    if state.active.is_some() || state.queue_paused || has_uncertain(&state.ledger) {
        return (state, None);
    }
    let (head_opt, tail) = pop_queue_head(state.queue);
    state.queue = tail;
    match head_opt {
        Some(next_id) => {
            state.active = Some(next_id);
            state.active_confirmed = false;
            state.ledger = upsert_ledger(state.ledger, next_id, CoreAttemptStatus::Dispatched);
            state.dispatched_history.push(next_id);
            (state, Some(next_id))
        }
        None => (state, None),
    }
}

/// Pure, zero-I/O transition function over unbounded queue and ledger state.
#[allow(clippy::too_many_lines)]
pub fn core_step(mut state: CoreState, event: CoreEvent) -> CoreStepResult {
    match event {
        CoreEvent::Submit(id) => {
            if ledger_contains(&state.ledger, id) {
                return CoreStepResult {
                    next_state: state,
                    dispatched: None,
                    enqueued: None,
                    deduplicated: true,
                    paused_uncertain: false,
                    discarded: false,
                };
            }
            state.ledger = upsert_ledger(state.ledger, id, CoreAttemptStatus::Queued);
            state.queue.push(id);
            let (next_state, dispatched) = try_drain_core(state);
            CoreStepResult {
                next_state,
                dispatched,
                enqueued: Some(id),
                deduplicated: false,
                paused_uncertain: false,
                discarded: false,
            }
        }
        CoreEvent::Confirm(id) => {
            if matches!(state.active, Some(active_id) if active_id == id && !state.active_confirmed)
            {
                state.active_confirmed = true;
                state.ledger = upsert_ledger(state.ledger, id, CoreAttemptStatus::Confirmed);
            }
            CoreStepResult {
                next_state: state,
                dispatched: None,
                enqueued: None,
                deduplicated: false,
                paused_uncertain: false,
                discarded: false,
            }
        }
        CoreEvent::TurnEnded(id, outcome) => {
            let matches_active = matches!(state.active, Some(active_id) if active_id == id);
            if !matches_active {
                return CoreStepResult {
                    next_state: state,
                    dispatched: None,
                    enqueued: None,
                    deduplicated: false,
                    paused_uncertain: false,
                    discarded: false,
                };
            }
            state.active = None;
            state.active_confirmed = false;
            state.ledger = upsert_ledger(state.ledger, id, CoreAttemptStatus::Completed);
            let (next_state, dispatched) = if matches!(outcome, CoreOutcome::Succeeded) {
                try_drain_core(state)
            } else {
                state.queue_paused = !state.queue.is_empty();
                (state, None)
            };
            CoreStepResult {
                next_state,
                dispatched,
                enqueued: None,
                deduplicated: false,
                paused_uncertain: false,
                discarded: false,
            }
        }
        CoreEvent::ProviderCrashed => match state.active {
            Some(active_id) if !state.active_confirmed => {
                state.active = None;
                state.active_confirmed = false;
                state.queue_paused = true;
                state.ledger = upsert_ledger(state.ledger, active_id, CoreAttemptStatus::Uncertain);
                CoreStepResult {
                    next_state: state,
                    dispatched: None,
                    enqueued: None,
                    deduplicated: false,
                    paused_uncertain: true,
                    discarded: false,
                }
            }
            Some(active_id) => {
                state.active = None;
                state.active_confirmed = false;
                state.queue_paused = !state.queue.is_empty();
                state.ledger = upsert_ledger(state.ledger, active_id, CoreAttemptStatus::Completed);
                CoreStepResult {
                    next_state: state,
                    dispatched: None,
                    enqueued: None,
                    deduplicated: false,
                    paused_uncertain: false,
                    discarded: false,
                }
            }
            None => CoreStepResult {
                next_state: state,
                dispatched: None,
                enqueued: None,
                deduplicated: false,
                paused_uncertain: false,
                discarded: false,
            },
        },
        CoreEvent::PauseQueue => {
            state.queue_paused = true;
            CoreStepResult {
                next_state: state,
                dispatched: None,
                enqueued: None,
                deduplicated: false,
                paused_uncertain: false,
                discarded: false,
            }
        }
        CoreEvent::ResumeQueue => {
            state.queue_paused = false;
            let (next_state, dispatched) = try_drain_core(state);
            CoreStepResult {
                next_state,
                dispatched,
                enqueued: None,
                deduplicated: false,
                paused_uncertain: false,
                discarded: false,
            }
        }
        CoreEvent::DiscardQueued(id) => {
            let (next_queue, removed) = remove_from_queue(state.queue, id);
            state.queue = next_queue;
            if removed {
                state.ledger = upsert_ledger(state.ledger, id, CoreAttemptStatus::Completed);
            }
            CoreStepResult {
                next_state: state,
                dispatched: None,
                enqueued: None,
                deduplicated: false,
                paused_uncertain: false,
                discarded: removed,
            }
        }
    }
}

/// Only the registered actor epoch can accept a provider mutation.
pub fn owns_delivery(current: Option<u64>, candidate: u64) -> bool {
    match current {
        Some(owner) => owner == candidate,
        None => false,
    }
}

/// Recovery can only rewrite an ambiguous dispatch.
pub fn recover_status(status: CoreAttemptStatus) -> CoreAttemptStatus {
    match status {
        CoreAttemptStatus::Dispatched => CoreAttemptStatus::Uncertain,
        CoreAttemptStatus::Queued
        | CoreAttemptStatus::Confirmed
        | CoreAttemptStatus::Completed
        | CoreAttemptStatus::Uncertain => status,
    }
}

/// Consulted under the manager's registry lock before opening recovery.
pub fn can_open_delivery(current: Option<u64>) -> bool {
    current.is_none()
}
