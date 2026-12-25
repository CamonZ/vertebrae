//! Pure state machine for PR review-story generation across concurrent pushes.
//!
//! Formally verified by `verification/review-engine/ReviewStoryGeneration.tla`
//! and checked with `everystate conform` against Rust execution traces.
//!
//! Lifecycle:
//! `Idle -> Partitioned(head_sha) -> WritingParts(1..K) -> Composing -> Cached`
//! racing with a new push changing `head_sha` mid-generation.
//!
//! Safety invariant: parts written for `head_sha_1` NEVER compose into a story
//! cached for `head_sha_2`.

use serde::Serialize;

/// Phase of a review-story generation run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub enum StoryGenPhase {
    Idle,
    Partitioned,
    WritingParts,
    Composing,
    Cached,
    Cancelled,
}

/// Pure state of review-story generation for one PR.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StoryGenerationState {
    pub phase: StoryGenPhase,
    /// Current head SHA of the PR (monotonically advances on each push: 1, 2, ...).
    pub current_head: u32,
    /// Head SHA bound when the active generation partitioned the PR's hunks (`0` when idle).
    pub gen_head: u32,
    /// Total number of parts in the active generation (`0` when idle).
    pub total_parts: u32,
    /// Number of parts completed for `gen_head`.
    pub parts_done: u32,
    /// Head SHA that all completed parts belong to (`0` when none completed).
    pub parts_head: u32,
    /// Head SHA of the cached story (`0` when no story is cached).
    pub cached_head: u32,
    /// Head SHA of the parts that produced the cached story (`0` when no story is cached).
    pub cached_parts_head: u32,
}

impl StoryGenerationState {
    pub const fn new(initial_head: u32) -> Self {
        Self {
            phase: StoryGenPhase::Idle,
            current_head: initial_head,
            gen_head: 0,
            total_parts: 0,
            parts_done: 0,
            parts_head: 0,
            cached_head: 0,
            cached_parts_head: 0,
        }
    }
}

/// Events driving PR review-story generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoryGenEvent {
    /// Start a new generation for the PR's current `head_sha`, partitioned into `parts` parts.
    Partition { parts: u32 },
    /// Begin writing parts `1..=K`.
    StartWriting,
    /// One part finished for `part_head`. Stale parts (`part_head != gen_head`) are ignored.
    CompletePart { part_head: u32 },
    /// All parts are done; begin composing into a single story if `gen_head == current_head`.
    StartComposing,
    /// Composition finished; cache the story only if `gen_head == current_head` and all parts
    /// belong to `gen_head`.
    FinishComposing,
    /// A new push advanced the PR's `head_sha` to `new_head`.
    PushNewHead { new_head: u32 },
    /// Cancel/discard a stale or interrupted generation so a fresh run can start.
    AbortStale,
}

/// Apply one transition to `state`, returning `Some(next_state)` if enabled.
pub fn step(state: &StoryGenerationState, event: StoryGenEvent) -> Option<StoryGenerationState> {
    let mut next = state.clone();
    match (state.phase, event) {
        (
            StoryGenPhase::Idle | StoryGenPhase::Cached | StoryGenPhase::Cancelled,
            StoryGenEvent::Partition { parts },
        ) if parts >= 1 => {
            next.phase = StoryGenPhase::Partitioned;
            next.gen_head = state.current_head;
            next.total_parts = parts;
            next.parts_done = 0;
            next.parts_head = 0;
            Some(next)
        }
        (StoryGenPhase::Partitioned, StoryGenEvent::StartWriting) => {
            next.phase = StoryGenPhase::WritingParts;
            Some(next)
        }
        (StoryGenPhase::WritingParts, StoryGenEvent::CompletePart { part_head }) => {
            if part_head != state.gen_head || state.parts_done >= state.total_parts {
                return None;
            }
            next.parts_done = state.parts_done + 1;
            next.parts_head = part_head;
            Some(next)
        }
        (StoryGenPhase::WritingParts, StoryGenEvent::StartComposing)
            if state.parts_done == state.total_parts
                && state.parts_head == state.gen_head
                && state.gen_head == state.current_head =>
        {
            next.phase = StoryGenPhase::Composing;
            Some(next)
        }
        (StoryGenPhase::Composing, StoryGenEvent::FinishComposing)
            if state.gen_head == state.current_head && state.parts_head == state.gen_head =>
        {
            next.phase = StoryGenPhase::Cached;
            next.cached_head = state.gen_head;
            next.cached_parts_head = state.parts_head;
            Some(next)
        }
        (_, StoryGenEvent::PushNewHead { new_head }) if new_head > state.current_head => {
            next.current_head = new_head;
            Some(next)
        }
        (
            StoryGenPhase::Partitioned | StoryGenPhase::WritingParts | StoryGenPhase::Composing,
            StoryGenEvent::AbortStale,
        ) if state.gen_head != state.current_head => {
            next.phase = StoryGenPhase::Cancelled;
            next.gen_head = 0;
            next.total_parts = 0;
            next.parts_done = 0;
            next.parts_head = 0;
            Some(next)
        }
        _ => None,
    }
}
