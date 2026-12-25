//! Pure, zero-dependency review-anchor line-range remapping core.
//!
//! Extracted to Lean 4 via `cargo-hax` (`verification/review-anchors/`) to prove
//! unbounded line-range remapping laws:
//! 1. Valid 1-indexed bounds and span-length preservation on every mapped output.
//! 2. Monotone range preservation across non-overlapping edits (identity for
//!    edits after the range, order-preserving shift for edits before the range).
//! 3. Exact outdated marking on overlapping edits (both insertions inside the
//!    range and modifications/deletions intersecting the range).

/// A 1-based inclusive line range `start_line..=line`.
#[derive(Clone, Copy)]
pub struct AnchorRange {
    pub start_line: u32,
    pub line: u32,
}

/// A unified-diff hunk header (zero-context git diff coordinates).
#[derive(Clone, Copy)]
pub struct DiffHunk {
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
}

/// Position of a diff hunk relative to a 1-based inclusive anchor range.
#[derive(Clone, Copy)]
pub enum HunkRelation {
    /// Strictly before the anchored range; shifts line numbers by `new_lines - old_lines`.
    Before,
    /// Touches or inserts inside the anchored range; marks the anchor outdated.
    Overlaps,
    /// Strictly after the anchored range; leaves the anchor unchanged.
    After,
}

/// Result of remapping a 1-based inclusive anchor range across diff hunks.
#[derive(Clone, Copy)]
pub enum RemapOutcome {
    /// The anchored lines are untouched and now sit at `start_line..=line`.
    Mapped { start_line: u32, line: u32 },
    /// An edit touched or inserted inside the anchored lines.
    Outdated,
    /// Input range was invalid or the shifted coordinates overflowed 1..=u32::MAX.
    InvalidRange,
}

/// Whether `range` is a valid 1-based inclusive line range (`1 <= start_line <= line`).
pub fn is_valid_range(range: AnchorRange) -> bool {
    range.start_line >= 1 && range.start_line <= range.line
}

/// Classify `hunk` relative to `range` under git zero-context diff conventions.
///
/// For pure insertions (`old_lines == 0`), git reports `old_start` as the line
/// immediately before the insertion point (or `0` for an insertion at the very
/// top of the file):
/// - `old_start >= range.line` means the insertion is after the range (`After`).
/// - `range.start_line <= old_start < range.line` means the insertion splits
///   the range (`Overlaps`).
/// - `old_start < range.start_line` means the insertion is before the range (`Before`).
///
/// For deletions/modifications (`old_lines > 0`), the hunk covers
/// `old_start..old_start + old_lines`:
/// - `old_start > range.line` is strictly after (`After`).
/// - `old_start + old_lines > range.start_line` intersects the range (`Overlaps`).
/// - Otherwise it is strictly before (`Before`).
pub fn classify_hunk(range: AnchorRange, hunk: DiffHunk) -> HunkRelation {
    if hunk.old_lines == 0 {
        if hunk.old_start >= range.line {
            HunkRelation::After
        } else if hunk.old_start >= range.start_line {
            HunkRelation::Overlaps
        } else {
            HunkRelation::Before
        }
    } else if hunk.old_start > range.line {
        HunkRelation::After
    } else if (hunk.old_start as u64) + (hunk.old_lines as u64) > (range.start_line as u64) {
        HunkRelation::Overlaps
    } else {
        HunkRelation::Before
    }
}

/// Apply a signed line-number `offset` to a valid `range`, rejecting any result
/// outside `1..=u32::MAX`.
pub fn apply_offset(range: AnchorRange, offset: i64) -> RemapOutcome {
    if !is_valid_range(range) {
        return RemapOutcome::InvalidRange;
    }
    let start = (range.start_line as i64).saturating_add(offset);
    let end = (range.line as i64).saturating_add(offset);
    let max_u32 = u32::MAX as i64;
    if start < 1 || end < start || end > max_u32 {
        RemapOutcome::InvalidRange
    } else {
        RemapOutcome::Mapped {
            start_line: start as u32,
            line: end as u32,
        }
    }
}

/// Remap `range` across a single diff `hunk`.
pub fn remap_single_hunk(range: AnchorRange, hunk: DiffHunk) -> RemapOutcome {
    if !is_valid_range(range) {
        return RemapOutcome::InvalidRange;
    }
    match classify_hunk(range, hunk) {
        HunkRelation::After => RemapOutcome::Mapped {
            start_line: range.start_line,
            line: range.line,
        },
        HunkRelation::Overlaps => RemapOutcome::Outdated,
        HunkRelation::Before => {
            let delta = (hunk.new_lines as i64) - (hunk.old_lines as i64);
            apply_offset(range, delta)
        }
    }
}

/// Remap `range` across an ordered slice of zero-context diff `hunks`.
pub fn remap_range(range: AnchorRange, hunks: &[DiffHunk]) -> RemapOutcome {
    if !is_valid_range(range) {
        return RemapOutcome::InvalidRange;
    }
    let mut offset: i64 = 0;
    let mut idx: usize = 0;
    while idx < hunks.len() {
        let hunk = hunks[idx];
        match classify_hunk(range, hunk) {
            HunkRelation::After => break,
            HunkRelation::Overlaps => return RemapOutcome::Outdated,
            HunkRelation::Before => {
                let delta = (hunk.new_lines as i64) - (hunk.old_lines as i64);
                offset = offset.saturating_add(delta);
            }
        }
        idx += 1;
    }
    apply_offset(range, offset)
}
