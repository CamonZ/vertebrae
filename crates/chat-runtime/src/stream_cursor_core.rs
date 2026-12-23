//! Pure, zero-dependency stream-cursor reconciliation core.
//!
//! Extracted to Lean 4 via `cargo-hax` (`verification/stream-cursor/`) to prove:
//! 1. Unbounded stream-cursor reconciliation produces zero gaps and zero duplicates.
//! 2. Every buffer overflow, epoch mismatch, and sequence gap is detected and
//!    triggers `ResnapshotRequired`.

/// Client-side cursor state for a single conversation event stream.
#[derive(Clone, Copy)]
pub struct CursorState {
    pub epoch: u64,
    pub seq: u64,
    pub snapshot_applied: bool,
}

impl CursorState {
    /// Initial cursor before any snapshot has been applied.
    pub const fn new() -> Self {
        Self {
            epoch: 0,
            seq: 0,
            snapshot_applied: false,
        }
    }

    /// Cursor positioned at a concrete `(epoch, seq)` snapshot.
    pub const fn at_snapshot(epoch: u64, seq: u64) -> Self {
        Self {
            epoch,
            seq,
            snapshot_applied: true,
        }
    }
}

impl Default for CursorState {
    fn default() -> Self {
        Self::new()
    }
}

/// Reason a subscriber must discard its local projection and request a fresh snapshot.
pub enum ResnapshotReasonCore {
    BufferOverflow,
    EpochChanged,
    CursorExpired,
}

/// Minimal frame header consumed by the pure reconciliation function.
pub enum IncomingFrame {
    Snapshot { epoch: u64, seq: u64 },
    Delta { epoch: u64, seq: u64 },
    Overflow,
}

/// Result of reconciling a single incoming frame against the current cursor.
pub enum ReconcileOutcome {
    /// Frame was applied and the cursor advanced (or was initialized by snapshot).
    Applied { next: CursorState },
    /// Delta was already covered by the current cursor (`seq <= state.seq` in same epoch).
    Duplicate { next: CursorState },
    /// Delta arrived before the initial snapshot; buffer it until the snapshot arrives.
    Buffered { next: CursorState },
    /// Stream continuity was broken; client must resnapshot.
    Resnapshot { reason: ResnapshotReasonCore },
}

/// Pure transition function for `(epoch, seq)` stream-cursor reconciliation.
pub fn reconcile_frame(state: CursorState, frame: IncomingFrame) -> ReconcileOutcome {
    match frame {
        IncomingFrame::Overflow => ReconcileOutcome::Resnapshot {
            reason: ResnapshotReasonCore::BufferOverflow,
        },
        IncomingFrame::Snapshot { epoch, seq } => ReconcileOutcome::Applied {
            next: CursorState {
                epoch,
                seq,
                snapshot_applied: true,
            },
        },
        IncomingFrame::Delta { epoch, seq } => {
            if !state.snapshot_applied {
                ReconcileOutcome::Buffered { next: state }
            } else if epoch != state.epoch {
                ReconcileOutcome::Resnapshot {
                    reason: ResnapshotReasonCore::EpochChanged,
                }
            } else if seq <= state.seq {
                ReconcileOutcome::Duplicate { next: state }
            } else if seq == state.seq.saturating_add(1) && state.seq < u64::MAX {
                ReconcileOutcome::Applied {
                    next: CursorState {
                        epoch,
                        seq,
                        snapshot_applied: true,
                    },
                }
            } else {
                ReconcileOutcome::Resnapshot {
                    reason: ResnapshotReasonCore::CursorExpired,
                }
            }
        }
    }
}

/// Convenience wrapper for reconciling a buffered delta after a snapshot is applied.
pub fn apply_buffered_delta(
    state: CursorState,
    delta_epoch: u64,
    delta_seq: u64,
) -> ReconcileOutcome {
    reconcile_frame(
        state,
        IncomingFrame::Delta {
            epoch: delta_epoch,
            seq: delta_seq,
        },
    )
}
