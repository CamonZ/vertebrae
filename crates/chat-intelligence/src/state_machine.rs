//! Pure state machine and trace-recording coordinator for background chat
//! classifier subscribers.
//!
//! Models `verification/chat-intelligence/ClassifierSubscriber.tla` 1-to-1:
//! `Idle -> Debouncing -> Inferring(turn_seq, gen) -> Committed | Superseded | Cancelled`.
//!
//! Guarantees:
//! 1. Stale inference from turn N never overwrites a manual user override or a
//!    newer turn N+1 result.
//! 2. In-flight inference concurrency stays strictly bounded (`<= max_in_flight`).
//! 3. Zero writes occur after session close / tombstone.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::json;

/// Explicit lifecycle phase of a classifier subscriber for one conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClassifierPhase {
    Idle,
    Debouncing,
    Inferring,
    Committed,
    Superseded,
    Cancelled,
}

impl ClassifierPhase {
    pub const fn as_tla_str(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Debouncing => "Debouncing",
            Self::Inferring => "Inferring",
            Self::Committed => "Committed",
            Self::Superseded => "Superseded",
            Self::Cancelled => "Cancelled",
        }
    }
}

/// Provenance of the most recently committed classification/association value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommitSource {
    None,
    Inferred,
    Manual,
}

impl CommitSource {
    pub const fn as_tla_str(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Inferred => "Inferred",
            Self::Manual => "Manual",
        }
    }
}

/// Pure state of a single conversation's classifier subscriber.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassifierState {
    pub phase: ClassifierPhase,
    pub closed: bool,
    pub latest_turn_seq: u64,
    pub generation: u64,
    pub manual_override_gen: u64,
    pub pending_turn_seq: u64,
    pub active_turn_seq: u64,
    pub active_gen: u64,
    pub in_flight: u64,
    pub max_in_flight: u64,
    pub committed_turn_seq: u64,
    pub committed_source: CommitSource,
    pub committed_gen: u64,
    pub writes_after_close: u64,
}

impl ClassifierState {
    pub const fn new(max_in_flight: u64) -> Self {
        Self {
            phase: ClassifierPhase::Idle,
            closed: false,
            latest_turn_seq: 0,
            generation: 0,
            manual_override_gen: 0,
            pending_turn_seq: 0,
            active_turn_seq: 0,
            active_gen: 0,
            in_flight: 0,
            max_in_flight,
            committed_turn_seq: 0,
            committed_source: CommitSource::None,
            committed_gen: 0,
            writes_after_close: 0,
        }
    }
}

/// Input events driving [`step`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClassifierEvent {
    /// A new turn event arrived (user message, tool call, or turn end).
    TurnEvent { turn_seq: u64 },
    /// The debounce timer fired and requests starting background inference.
    DebounceFired,
    /// The user manually selected a ticket/worktree or overrode the result.
    ManualOverride,
    /// Background inference completed for `(turn_seq, generation)`.
    InferenceFinished { turn_seq: u64, generation: u64 },
    /// Background inference failed or timed out for `(turn_seq, generation)`.
    InferenceFailed { turn_seq: u64, generation: u64 },
    /// Resume debouncing a newer pending turn after a stale worker was superseded.
    ResumePendingDebounce,
    /// The conversation was closed or tombstoned.
    SessionClosed,
}

/// Side effects requested by [`step`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClassifierEffect {
    ScheduleDebounce { turn_seq: u64 },
    BackpressureDeferred { turn_seq: u64 },
    StartInference { turn_seq: u64, generation: u64 },
    PersistInferenceResult { turn_seq: u64, generation: u64 },
    PersistManualOverride { generation: u64 },
    DropStaleResult { turn_seq: u64, generation: u64 },
    DropClosedResult { turn_seq: u64, generation: u64 },
    CancelInFlight,
}

/// Pure transition function matching `ClassifierSubscriber.tla`.
pub fn step(
    state: ClassifierState,
    event: ClassifierEvent,
) -> (ClassifierState, Vec<ClassifierEffect>) {
    match event {
        ClassifierEvent::TurnEvent { turn_seq } => step_turn_event(state, turn_seq),
        ClassifierEvent::DebounceFired => step_debounce_fired(state),
        ClassifierEvent::ManualOverride => step_manual_override(state),
        ClassifierEvent::InferenceFinished {
            turn_seq,
            generation,
        } => step_inference_finished(state, turn_seq, generation),
        ClassifierEvent::InferenceFailed {
            turn_seq,
            generation,
        } => step_inference_failed(state, turn_seq, generation),
        ClassifierEvent::ResumePendingDebounce => step_resume_pending(state),
        ClassifierEvent::SessionClosed => step_session_closed(state),
    }
}

fn step_turn_event(
    mut state: ClassifierState,
    turn_seq: u64,
) -> (ClassifierState, Vec<ClassifierEffect>) {
    let mut effects = Vec::new();
    if state.closed || turn_seq <= state.latest_turn_seq {
        return (state, effects);
    }
    state.latest_turn_seq = turn_seq;
    state.pending_turn_seq = turn_seq;
    if state.phase != ClassifierPhase::Inferring {
        state.phase = ClassifierPhase::Debouncing;
        effects.push(ClassifierEffect::ScheduleDebounce { turn_seq });
    }
    (state, effects)
}

fn step_debounce_fired(mut state: ClassifierState) -> (ClassifierState, Vec<ClassifierEffect>) {
    let mut effects = Vec::new();
    if state.closed || state.phase != ClassifierPhase::Debouncing || state.pending_turn_seq == 0 {
        return (state, effects);
    }
    if state.in_flight >= state.max_in_flight {
        effects.push(ClassifierEffect::BackpressureDeferred {
            turn_seq: state.pending_turn_seq,
        });
        return (state, effects);
    }
    state.generation = state.generation.saturating_add(1);
    state.active_turn_seq = state.pending_turn_seq;
    state.active_gen = state.generation;
    state.pending_turn_seq = 0;
    state.in_flight = state.in_flight.saturating_add(1);
    state.phase = ClassifierPhase::Inferring;
    effects.push(ClassifierEffect::StartInference {
        turn_seq: state.active_turn_seq,
        generation: state.active_gen,
    });
    (state, effects)
}

fn step_manual_override(mut state: ClassifierState) -> (ClassifierState, Vec<ClassifierEffect>) {
    let mut effects = Vec::new();
    if state.closed {
        return (state, effects);
    }
    state.generation = state.generation.saturating_add(1);
    state.manual_override_gen = state.generation;
    state.committed_source = CommitSource::Manual;
    state.committed_gen = state.generation;
    state.committed_turn_seq = state.latest_turn_seq;
    if state.phase != ClassifierPhase::Inferring {
        state.pending_turn_seq = 0;
        state.phase = ClassifierPhase::Committed;
    }
    effects.push(ClassifierEffect::PersistManualOverride {
        generation: state.generation,
    });
    (state, effects)
}

fn step_inference_finished(
    mut state: ClassifierState,
    turn_seq: u64,
    generation: u64,
) -> (ClassifierState, Vec<ClassifierEffect>) {
    let mut effects = Vec::new();
    if state.in_flight == 0 || state.active_turn_seq != turn_seq || state.active_gen != generation {
        return (state, effects);
    }
    state.in_flight -= 1;
    state.active_turn_seq = 0;
    state.active_gen = 0;

    if state.closed {
        state.phase = ClassifierPhase::Cancelled;
        effects.push(ClassifierEffect::DropClosedResult {
            turn_seq,
            generation,
        });
    } else if turn_seq < state.latest_turn_seq
        || generation < state.manual_override_gen
        || turn_seq < state.committed_turn_seq
    {
        state.phase = ClassifierPhase::Superseded;
        effects.push(ClassifierEffect::DropStaleResult {
            turn_seq,
            generation,
        });
    } else {
        state.phase = ClassifierPhase::Committed;
        state.committed_turn_seq = turn_seq;
        state.committed_source = CommitSource::Inferred;
        state.committed_gen = generation;
        effects.push(ClassifierEffect::PersistInferenceResult {
            turn_seq,
            generation,
        });
    }
    (state, effects)
}

fn step_inference_failed(
    mut state: ClassifierState,
    turn_seq: u64,
    generation: u64,
) -> (ClassifierState, Vec<ClassifierEffect>) {
    if state.in_flight == 0 || state.active_turn_seq != turn_seq || state.active_gen != generation {
        return (state, Vec::new());
    }
    state.in_flight -= 1;
    state.active_turn_seq = 0;
    state.active_gen = 0;
    state.phase = if state.closed {
        ClassifierPhase::Cancelled
    } else {
        ClassifierPhase::Idle
    };
    (state, Vec::new())
}

fn step_resume_pending(mut state: ClassifierState) -> (ClassifierState, Vec<ClassifierEffect>) {
    let mut effects = Vec::new();
    if !state.closed && state.phase == ClassifierPhase::Superseded && state.pending_turn_seq > 0 {
        let turn_seq = state.pending_turn_seq;
        state.phase = ClassifierPhase::Debouncing;
        effects.push(ClassifierEffect::ScheduleDebounce { turn_seq });
    }
    (state, effects)
}

fn step_session_closed(mut state: ClassifierState) -> (ClassifierState, Vec<ClassifierEffect>) {
    if state.closed {
        return (state, Vec::new());
    }
    state.closed = true;
    state.pending_turn_seq = 0;
    state.phase = ClassifierPhase::Cancelled;
    (state, vec![ClassifierEffect::CancelInFlight])
}

/// Encode a [`ClassifierState`] as one JSONL trace record for `everystate conform`.
pub fn trace_record(state: &ClassifierState) -> serde_json::Value {
    json!({
        "state": {
            "phase": state.phase.as_tla_str(),
            "closed": state.closed,
            "latestTurnSeq": state.latest_turn_seq,
            "gen": state.generation,
            "manualOverrideGen": state.manual_override_gen,
            "pendingTurnSeq": state.pending_turn_seq,
            "activeTurnSeq": state.active_turn_seq,
            "activeGen": state.active_gen,
            "inFlight": state.in_flight,
            "committedTurnSeq": state.committed_turn_seq,
            "committedSource": state.committed_source.as_tla_str(),
            "committedGen": state.committed_gen,
            "writesAfterClose": state.writes_after_close,
        }
    })
}

/// Thread-safe coordinator wrapping [`ClassifierState`] with optional JSONL
/// trace recording for `everystate conform`.
pub struct ClassifierCoordinator {
    inner: Mutex<CoordinatorInner>,
}

struct CoordinatorInner {
    state: ClassifierState,
    trace: Option<BufWriter<File>>,
}

impl ClassifierCoordinator {
    pub fn new(max_in_flight: u64) -> Self {
        Self {
            inner: Mutex::new(CoordinatorInner {
                state: ClassifierState::new(max_in_flight),
                trace: None,
            }),
        }
    }

    /// Create a coordinator that writes the initial state and every subsequent
    /// transition to `path` as JSONL for `everystate conform`.
    pub fn with_trace_file(max_in_flight: u64, path: &Path) -> std::io::Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(path)?;
        let mut writer = BufWriter::new(file);
        let state = ClassifierState::new(max_in_flight);
        writeln!(writer, "{}", trace_record(&state))?;
        writer.flush()?;
        Ok(Self {
            inner: Mutex::new(CoordinatorInner {
                state,
                trace: Some(writer),
            }),
        })
    }

    pub fn state(&self) -> ClassifierState {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .state
            .clone()
    }

    pub fn apply(&self, event: ClassifierEvent) -> (ClassifierState, Vec<ClassifierEffect>) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (next, effects) = step(guard.state.clone(), event);
        if let Some(writer) = guard.trace.as_mut() {
            let _ = writeln!(writer, "{}", trace_record(&next));
            let _ = writer.flush();
        }
        guard.state = next.clone();
        (next, effects)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_turn_result_is_superseded_and_never_overwrites_newer_turn() {
        let coord = ClassifierCoordinator::new(1);
        let (s, _) = coord.apply(ClassifierEvent::TurnEvent { turn_seq: 1 });
        assert_eq!(s.phase, ClassifierPhase::Debouncing);

        let (s, effects) = coord.apply(ClassifierEvent::DebounceFired);
        assert_eq!(s.phase, ClassifierPhase::Inferring);
        assert_eq!(s.in_flight, 1);
        let gen1 = s.active_gen;
        assert!(effects.contains(&ClassifierEffect::StartInference {
            turn_seq: 1,
            generation: gen1
        }));

        // Turn 2 arrives while Turn 1 is still inferring.
        let (s, _) = coord.apply(ClassifierEvent::TurnEvent { turn_seq: 2 });
        assert_eq!(s.phase, ClassifierPhase::Inferring);
        assert_eq!(s.latest_turn_seq, 2);
        assert_eq!(s.pending_turn_seq, 2);

        // Slow Turn 1 finishes -> must be Superseded, not Committed!
        let (s, effects) = coord.apply(ClassifierEvent::InferenceFinished {
            turn_seq: 1,
            generation: gen1,
        });
        assert_eq!(s.phase, ClassifierPhase::Superseded);
        assert_eq!(s.in_flight, 0);
        assert_eq!(s.committed_turn_seq, 0);
        assert_eq!(s.committed_source, CommitSource::None);
        assert_eq!(
            effects,
            vec![ClassifierEffect::DropStaleResult {
                turn_seq: 1,
                generation: gen1
            }]
        );

        // Now resume pending Turn 2 and commit it.
        let (s, _) = coord.apply(ClassifierEvent::ResumePendingDebounce);
        assert_eq!(s.phase, ClassifierPhase::Debouncing);
        let (s, _) = coord.apply(ClassifierEvent::DebounceFired);
        let gen2 = s.active_gen;
        let (s, effects) = coord.apply(ClassifierEvent::InferenceFinished {
            turn_seq: 2,
            generation: gen2,
        });
        assert_eq!(s.phase, ClassifierPhase::Committed);
        assert_eq!(s.committed_turn_seq, 2);
        assert_eq!(s.committed_source, CommitSource::Inferred);
        assert_eq!(
            effects,
            vec![ClassifierEffect::PersistInferenceResult {
                turn_seq: 2,
                generation: gen2
            }]
        );
    }

    #[test]
    fn manual_override_fences_in_flight_inference() {
        let coord = ClassifierCoordinator::new(1);
        coord.apply(ClassifierEvent::TurnEvent { turn_seq: 1 });
        let (s, _) = coord.apply(ClassifierEvent::DebounceFired);
        let gen1 = s.active_gen;

        let (s, effects) = coord.apply(ClassifierEvent::ManualOverride);
        assert_eq!(s.committed_source, CommitSource::Manual);
        let manual_gen = s.manual_override_gen;
        assert!(effects.contains(&ClassifierEffect::PersistManualOverride {
            generation: manual_gen
        }));

        // Slow in-flight inference finishes after manual override -> Superseded.
        let (s, effects) = coord.apply(ClassifierEvent::InferenceFinished {
            turn_seq: 1,
            generation: gen1,
        });
        assert_eq!(s.phase, ClassifierPhase::Superseded);
        assert_eq!(s.committed_source, CommitSource::Manual);
        assert_eq!(s.committed_gen, manual_gen);
        assert_eq!(
            effects,
            vec![ClassifierEffect::DropStaleResult {
                turn_seq: 1,
                generation: gen1
            }]
        );
    }

    #[test]
    fn session_close_cancels_and_prevents_all_writes() {
        let coord = ClassifierCoordinator::new(1);
        coord.apply(ClassifierEvent::TurnEvent { turn_seq: 1 });
        let (s, _) = coord.apply(ClassifierEvent::DebounceFired);
        let gen1 = s.active_gen;

        let (s, effects) = coord.apply(ClassifierEvent::SessionClosed);
        assert!(s.closed);
        assert_eq!(s.phase, ClassifierPhase::Cancelled);
        assert_eq!(effects, vec![ClassifierEffect::CancelInFlight]);

        let (s, effects) = coord.apply(ClassifierEvent::InferenceFinished {
            turn_seq: 1,
            generation: gen1,
        });
        assert_eq!(s.phase, ClassifierPhase::Cancelled);
        assert_eq!(s.writes_after_close, 0);
        assert_eq!(s.committed_source, CommitSource::None);
        assert_eq!(
            effects,
            vec![ClassifierEffect::DropClosedResult {
                turn_seq: 1,
                generation: gen1
            }]
        );
    }
}
