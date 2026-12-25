//! Conformance trace generators for `ReviewAnchorLifecycle.tla` and
//! `ReviewStoryGeneration.tla`.
//!
//! When `VTB_REVIEW_ENGINE_TRACES` is set, writes JSONL state traces checked
//! against the TLA+ specs by `everystate conform`.

use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;

use serde::Serialize;
use vertebrae_review_engine::anchor_lifecycle::{
    step as anchor_step, AnchorLifecycleEvent, AnchorLifecycleState, AnchorPhase, AnchorStatus,
};
use vertebrae_review_engine::story_lifecycle::{
    step as story_step, StoryGenEvent, StoryGenPhase, StoryGenerationState,
};

fn emit_trace<T: Serialize>(name: &str, states: &[T]) {
    let Ok(dir) = std::env::var("VTB_REVIEW_ENGINE_TRACES") else {
        return;
    };
    let dir = PathBuf::from(dir);
    fs::create_dir_all(&dir).expect("create traces directory");
    let mut file = File::create(dir.join(format!("{name}.jsonl"))).expect("create trace file");
    for state in states {
        let line =
            serde_json::to_string(&serde_json::json!({ "state": state })).expect("serialize state");
        writeln!(file, "{line}").expect("write trace line");
    }
}

fn run_anchor_scenario(name: &str, events: &[AnchorLifecycleEvent]) -> AnchorLifecycleState {
    let mut state = AnchorLifecycleState::new();
    let mut trace = vec![state.clone()];
    for &event in events {
        let (next, _effect) = anchor_step(&state, event)
            .unwrap_or_else(|| panic!("event {event:?} disabled in {state:?}"));
        state = next;
        trace.push(state.clone());
    }
    emit_trace(name, &trace);
    state
}

fn run_story_scenario(name: &str, events: &[StoryGenEvent]) -> StoryGenerationState {
    let mut state = StoryGenerationState::new(1);
    let mut trace = vec![state.clone()];
    for &event in events {
        let next = story_step(&state, event)
            .unwrap_or_else(|| panic!("event {event:?} disabled in {state:?}"));
        state = next;
        trace.push(state.clone());
    }
    emit_trace(name, &trace);
    state
}

#[test]
fn anchor_capture_follow_edit_tombstone_and_release() {
    let final_state = run_anchor_scenario(
        "anchor_capture_follow_edit_tombstone_release",
        &[
            AnchorLifecycleEvent::StageCapture,
            AnchorLifecycleEvent::PersistCaptureOk,
            AnchorLifecycleEvent::BeginFollowEdit,
            AnchorLifecycleEvent::CommitFollowEditRemapped,
            AnchorLifecycleEvent::BeginFollowEdit,
            AnchorLifecycleEvent::RollbackFollowEdit,
            AnchorLifecycleEvent::BeginFollowEdit,
            AnchorLifecycleEvent::CommitFollowEditOutdated,
            AnchorLifecycleEvent::Tombstone,
            AnchorLifecycleEvent::ReleaseTombstonedRef,
        ],
    );
    assert_eq!(final_state.phase, AnchorPhase::RefReleased);
    assert!(!final_state.git_ref_exists);
    assert_eq!(final_state.git_ref_blob, 0);
}

#[test]
fn anchor_capture_rollback_cleans_up_git_ref() {
    let final_state = run_anchor_scenario(
        "anchor_capture_rollback",
        &[
            AnchorLifecycleEvent::StageCapture,
            AnchorLifecycleEvent::PersistCaptureRollback,
        ],
    );
    assert_eq!(final_state.phase, AnchorPhase::RefReleased);
    assert!(!final_state.git_ref_exists);
    assert!(!final_state.catalog_persisted);
    assert_eq!(final_state.status, AnchorStatus::None);
}

#[test]
fn anchor_tombstone_racing_follow_edit_restores_and_releases_ref() {
    let final_state = run_anchor_scenario(
        "anchor_tombstone_racing_follow_edit",
        &[
            AnchorLifecycleEvent::StageCapture,
            AnchorLifecycleEvent::PersistCaptureOk,
            AnchorLifecycleEvent::BeginFollowEdit,
            AnchorLifecycleEvent::Tombstone,
            AnchorLifecycleEvent::ReleaseTombstonedRef,
        ],
    );
    assert_eq!(final_state.phase, AnchorPhase::RefReleased);
    assert!(!final_state.git_ref_exists);
    assert!(final_state.catalog_tombstoned);
}

#[test]
fn story_generation_happy_path_caches_matching_head() {
    let final_state = run_story_scenario(
        "story_happy_path",
        &[
            StoryGenEvent::Partition { parts: 2 },
            StoryGenEvent::StartWriting,
            StoryGenEvent::CompletePart { part_head: 1 },
            StoryGenEvent::CompletePart { part_head: 1 },
            StoryGenEvent::StartComposing,
            StoryGenEvent::FinishComposing,
        ],
    );
    assert_eq!(final_state.phase, StoryGenPhase::Cached);
    assert_eq!(final_state.cached_head, 1);
    assert_eq!(final_state.cached_parts_head, 1);
}

#[test]
fn story_generation_new_push_mid_flight_aborts_stale_and_regenerates_for_new_head() {
    let final_state = run_story_scenario(
        "story_push_mid_generation_aborts_and_regenerates",
        &[
            StoryGenEvent::Partition { parts: 2 },
            StoryGenEvent::StartWriting,
            StoryGenEvent::CompletePart { part_head: 1 },
            StoryGenEvent::PushNewHead { new_head: 2 },
            StoryGenEvent::CompletePart { part_head: 1 },
            // Composing for head 1 while current_head is 2 must be blocked!
            StoryGenEvent::AbortStale,
            StoryGenEvent::Partition { parts: 2 },
            StoryGenEvent::StartWriting,
            StoryGenEvent::CompletePart { part_head: 2 },
            StoryGenEvent::CompletePart { part_head: 2 },
            StoryGenEvent::StartComposing,
            StoryGenEvent::FinishComposing,
        ],
    );
    assert_eq!(final_state.phase, StoryGenPhase::Cached);
    assert_eq!(final_state.cached_head, 2);
    assert_eq!(final_state.cached_parts_head, 2);
}

#[test]
fn story_generation_refuses_cross_head_composition_after_push() {
    let mut state = StoryGenerationState::new(1);
    for event in [
        StoryGenEvent::Partition { parts: 1 },
        StoryGenEvent::StartWriting,
        StoryGenEvent::CompletePart { part_head: 1 },
        StoryGenEvent::PushNewHead { new_head: 2 },
    ] {
        state = story_step(&state, event).expect("enabled");
    }
    assert!(
        story_step(&state, StoryGenEvent::StartComposing).is_none(),
        "parts from head 1 must not compose into a story for head 2"
    );
}
