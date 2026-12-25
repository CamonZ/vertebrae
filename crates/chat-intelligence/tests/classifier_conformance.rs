//! Integration trace generators for `everystate conform` against
//! `verification/chat-intelligence/ClassifierSubscriber.tla`.

use std::path::PathBuf;

use vertebrae_chat_intelligence::state_machine::{
    ClassifierCoordinator, ClassifierEffect, ClassifierEvent, ClassifierPhase, CommitSource,
};

fn trace_path(name: &str) -> PathBuf {
    let dir = std::env::var_os("VTB_CHAT_INTELLIGENCE_TRACES")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("vtb-chat-intelligence-traces"));
    dir.join(format!("{name}.jsonl"))
}

#[test]
fn stale_turn_superseded_and_newer_commits() {
    let path = trace_path("stale_turn_superseded_and_newer_commits");
    let coordinator = ClassifierCoordinator::with_trace_file(1, &path).expect("create trace file");

    let (s, _) = coordinator.apply(ClassifierEvent::TurnEvent { turn_seq: 1 });
    assert_eq!(s.phase, ClassifierPhase::Debouncing);

    let (s, _) = coordinator.apply(ClassifierEvent::DebounceFired);
    assert_eq!(s.phase, ClassifierPhase::Inferring);
    let gen1 = s.active_gen;

    // Turn 2 arrives while Turn 1 is still inferring.
    let (s, _) = coordinator.apply(ClassifierEvent::TurnEvent { turn_seq: 2 });
    assert_eq!(s.phase, ClassifierPhase::Inferring);
    assert_eq!(s.latest_turn_seq, 2);

    // Slow Turn 1 finishes and is superseded.
    let (s, effects) = coordinator.apply(ClassifierEvent::InferenceFinished {
        turn_seq: 1,
        generation: gen1,
    });
    assert_eq!(s.phase, ClassifierPhase::Superseded);
    assert_eq!(s.committed_turn_seq, 0);
    assert_eq!(
        effects,
        vec![ClassifierEffect::DropStaleResult {
            turn_seq: 1,
            generation: gen1,
        }]
    );

    // Turn 2 debounces, infers, and commits.
    let (s, _) = coordinator.apply(ClassifierEvent::ResumePendingDebounce);
    assert_eq!(s.phase, ClassifierPhase::Debouncing);
    let (s, _) = coordinator.apply(ClassifierEvent::DebounceFired);
    assert_eq!(s.phase, ClassifierPhase::Inferring);
    let gen2 = s.active_gen;
    let (s, effects) = coordinator.apply(ClassifierEvent::InferenceFinished {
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
            generation: gen2,
        }]
    );
}

#[test]
fn manual_override_fences_in_flight_inference() {
    let path = trace_path("manual_override_fences_in_flight_inference");
    let coordinator = ClassifierCoordinator::with_trace_file(1, &path).expect("create trace file");

    let (s, _) = coordinator.apply(ClassifierEvent::TurnEvent { turn_seq: 1 });
    assert_eq!(s.phase, ClassifierPhase::Debouncing);
    let (s, _) = coordinator.apply(ClassifierEvent::DebounceFired);
    let gen1 = s.active_gen;

    // User manually selects a ticket/worktree while Turn 1 is inferring.
    let (s, effects) = coordinator.apply(ClassifierEvent::ManualOverride);
    assert_eq!(s.committed_source, CommitSource::Manual);
    let manual_gen = s.manual_override_gen;
    assert_eq!(
        effects,
        vec![ClassifierEffect::PersistManualOverride {
            generation: manual_gen,
        }]
    );

    // Slow inference from Turn 1 finishes -> must not overwrite manual override.
    let (s, effects) = coordinator.apply(ClassifierEvent::InferenceFinished {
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
            generation: gen1,
        }]
    );
}

#[test]
fn session_close_cancels_with_zero_writes_after_close() {
    let path = trace_path("session_close_cancels_with_zero_writes_after_close");
    let coordinator = ClassifierCoordinator::with_trace_file(1, &path).expect("create trace file");

    let (s, _) = coordinator.apply(ClassifierEvent::TurnEvent { turn_seq: 1 });
    assert_eq!(s.phase, ClassifierPhase::Debouncing);
    let (s, _) = coordinator.apply(ClassifierEvent::DebounceFired);
    let gen1 = s.active_gen;

    // Session closes while inference is in flight.
    let (s, effects) = coordinator.apply(ClassifierEvent::SessionClosed);
    assert!(s.closed);
    assert_eq!(s.phase, ClassifierPhase::Cancelled);
    assert_eq!(effects, vec![ClassifierEffect::CancelInFlight]);

    // Late completion after close produces zero writes.
    let (s, effects) = coordinator.apply(ClassifierEvent::InferenceFinished {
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
            generation: gen1,
        }]
    );
}
