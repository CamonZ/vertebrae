//! Pure state machine for the review-anchor Git-ref lifecycle.
//!
//! Formally verified by `verification/review-engine/ReviewAnchorLifecycle.tla`
//! and checked with `everystate conform` against Rust execution traces.
//!
//! Lifecycle:
//! `Absent -> Staged(blob) -> Active(blob) -> FollowingEdit(from_blob, to_blob)
//!  -> Active(remapped) | ActiveOutdated | Tombstoned -> RefReleased`
//! racing with `worktree_delta` edits and catalog persist rollbacks.

use serde::Serialize;

/// Lifecycle phase of a single review-thread Git anchor (`refs/vertebrae/threads/<id>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub enum AnchorPhase {
    Absent,
    Staged,
    Active,
    FollowingEdit,
    Tombstoned,
    RefReleased,
}

/// Anchor mapping status visible in the catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub enum AnchorStatus {
    None,
    Open,
    Outdated,
}

/// Pure state of one review-thread anchor across Git refs and the catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AnchorLifecycleState {
    pub phase: AnchorPhase,
    pub status: AnchorStatus,
    /// Whether `refs/vertebrae/threads/<id>` currently exists in Git.
    pub git_ref_exists: bool,
    /// Blob generation pinned by `refs/vertebrae/threads/<id>` (`0` when absent).
    pub git_ref_blob: u32,
    /// Whether the thread is registered in the durable catalog.
    pub catalog_persisted: bool,
    /// Blob generation recorded in the catalog (`0` when absent).
    pub catalog_blob: u32,
    /// Whether the thread is tombstoned in the catalog.
    pub catalog_tombstoned: bool,
    /// Pending target blob during `FollowingEdit` (`0` otherwise).
    pub pending_blob: u32,
    /// Next blob generation to allocate on capture / follow-edit.
    pub next_blob: u32,
}

impl Default for AnchorLifecycleState {
    fn default() -> Self {
        Self::new()
    }
}

impl AnchorLifecycleState {
    pub const fn new() -> Self {
        Self {
            phase: AnchorPhase::Absent,
            status: AnchorStatus::None,
            git_ref_exists: false,
            git_ref_blob: 0,
            catalog_persisted: false,
            catalog_blob: 0,
            catalog_tombstoned: false,
            pending_blob: 0,
            next_blob: 1,
        }
    }
}

/// Events driving the review-anchor lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorLifecycleEvent {
    /// Stage blob and create `refs/vertebrae/threads/<id>` before catalog persist.
    StageCapture,
    /// Catalog persist succeeded; thread becomes `Active`.
    PersistCaptureOk,
    /// Catalog persist failed before registration; roll back and delete the Git ref.
    PersistCaptureRollback,
    /// A `worktree_delta` edit touched the anchored lines; begin following it.
    BeginFollowEdit,
    /// Catalog rebase succeeded and anchor remapped onto new lines.
    CommitFollowEditRemapped,
    /// Catalog rebase succeeded but lines could not be mapped onto current head (outdated).
    CommitFollowEditOutdated,
    /// Catalog rebase failed or raced with another update; restore Git ref to cataloged blob.
    RollbackFollowEdit,
    /// Thread deleted / tombstoned in catalog (may happen while `Active` or racing `FollowingEdit`).
    Tombstone,
    /// Cleanup task releases `refs/vertebrae/threads/<id>` after tombstone is acknowledged.
    ReleaseTombstonedRef,
}

/// Side-effect emitted by a pure transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorLifecycleEffect {
    CreateGitRef { blob: u32 },
    UpdateGitRef { blob: u32 },
    RestoreGitRef { blob: u32 },
    DeleteGitRef,
}

fn step_capture(
    state: &AnchorLifecycleState,
    event: AnchorLifecycleEvent,
) -> Option<(AnchorLifecycleState, Option<AnchorLifecycleEffect>)> {
    let mut next = state.clone();
    match (state.phase, event) {
        (AnchorPhase::Absent, AnchorLifecycleEvent::StageCapture) => {
            let blob = state.next_blob;
            next.phase = AnchorPhase::Staged;
            next.git_ref_exists = true;
            next.git_ref_blob = blob;
            next.next_blob = blob.saturating_add(1);
            Some((next, Some(AnchorLifecycleEffect::CreateGitRef { blob })))
        }
        (AnchorPhase::Staged, AnchorLifecycleEvent::PersistCaptureOk) => {
            next.phase = AnchorPhase::Active;
            next.status = AnchorStatus::Open;
            next.catalog_persisted = true;
            next.catalog_blob = state.git_ref_blob;
            Some((next, None))
        }
        (AnchorPhase::Staged, AnchorLifecycleEvent::PersistCaptureRollback) => {
            next.phase = AnchorPhase::RefReleased;
            next.status = AnchorStatus::None;
            next.git_ref_exists = false;
            next.git_ref_blob = 0;
            next.catalog_persisted = false;
            next.catalog_blob = 0;
            Some((next, Some(AnchorLifecycleEffect::DeleteGitRef)))
        }
        _ => None,
    }
}

fn step_active_or_follow(
    state: &AnchorLifecycleState,
    event: AnchorLifecycleEvent,
) -> Option<(AnchorLifecycleState, Option<AnchorLifecycleEffect>)> {
    let mut next = state.clone();
    match (state.phase, event) {
        (AnchorPhase::Active, AnchorLifecycleEvent::BeginFollowEdit) => {
            let blob = state.next_blob;
            next.phase = AnchorPhase::FollowingEdit;
            next.git_ref_blob = blob;
            next.pending_blob = blob;
            next.next_blob = blob.saturating_add(1);
            Some((next, Some(AnchorLifecycleEffect::UpdateGitRef { blob })))
        }
        (AnchorPhase::FollowingEdit, AnchorLifecycleEvent::CommitFollowEditRemapped) => {
            next.phase = AnchorPhase::Active;
            next.status = AnchorStatus::Open;
            next.catalog_blob = state.pending_blob;
            next.pending_blob = 0;
            Some((next, None))
        }
        (AnchorPhase::FollowingEdit, AnchorLifecycleEvent::CommitFollowEditOutdated) => {
            next.phase = AnchorPhase::Active;
            next.status = AnchorStatus::Outdated;
            next.catalog_blob = state.pending_blob;
            next.pending_blob = 0;
            Some((next, None))
        }
        (AnchorPhase::FollowingEdit, AnchorLifecycleEvent::RollbackFollowEdit) => {
            let kept = state.catalog_blob;
            next.phase = AnchorPhase::Active;
            next.git_ref_blob = kept;
            next.pending_blob = 0;
            Some((
                next,
                Some(AnchorLifecycleEffect::RestoreGitRef { blob: kept }),
            ))
        }
        _ => None,
    }
}

/// Apply one transition to `state`, returning `(next_state, optional_effect)`.
/// Returns `None` if the event is not enabled in `state`.
pub fn step(
    state: &AnchorLifecycleState,
    event: AnchorLifecycleEvent,
) -> Option<(AnchorLifecycleState, Option<AnchorLifecycleEffect>)> {
    if let Some(transition) = step_capture(state, event) {
        return Some(transition);
    }
    if let Some(transition) = step_active_or_follow(state, event) {
        return Some(transition);
    }
    let mut next = state.clone();
    match (state.phase, event) {
        (AnchorPhase::Active, AnchorLifecycleEvent::Tombstone) => {
            next.phase = AnchorPhase::Tombstoned;
            next.catalog_tombstoned = true;
            Some((next, None))
        }
        (AnchorPhase::FollowingEdit, AnchorLifecycleEvent::Tombstone) => {
            // Tombstone arrives while follow-edit is in flight: catalog marks tombstoned,
            // pending edit is abandoned and ref is restored before tombstone cleanup.
            let kept = state.catalog_blob;
            next.phase = AnchorPhase::Tombstoned;
            next.catalog_tombstoned = true;
            next.git_ref_blob = kept;
            next.pending_blob = 0;
            Some((
                next,
                Some(AnchorLifecycleEffect::RestoreGitRef { blob: kept }),
            ))
        }
        (AnchorPhase::Tombstoned, AnchorLifecycleEvent::ReleaseTombstonedRef) => {
            next.phase = AnchorPhase::RefReleased;
            next.git_ref_exists = false;
            next.git_ref_blob = 0;
            Some((next, Some(AnchorLifecycleEffect::DeleteGitRef)))
        }
        _ => None,
    }
}
