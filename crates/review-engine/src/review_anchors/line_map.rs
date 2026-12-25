//! Following a line range from one version of a file to another: a range
//! maps only while every line of it is unchanged and contiguous.

use git2::{DiffOptions, Patch};
use serde::{Deserialize, Serialize};

use super::AnchorError;
use crate::anchor_math::{remap_range, AnchorRange, DiffHunk, RemapOutcome};

/// Lines `start_line..=line`, 1-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ReviewLineRange {
    pub start_line: u32,
    pub line: u32,
}

impl From<ReviewLineRange> for AnchorRange {
    fn from(range: ReviewLineRange) -> Self {
        Self {
            start_line: range.start_line,
            line: range.line,
        }
    }
}

impl ReviewLineRange {
    /// The bytes of the range, line endings included.
    pub fn slice(self, bytes: &[u8]) -> Result<&[u8], AnchorError> {
        if self.start_line == 0 || self.line < self.start_line {
            return Err(AnchorError::InvalidRange);
        }
        let mut lines = bytes.split_inclusive(|byte| *byte == b'\n');
        let start = lines
            .by_ref()
            .take((self.start_line - 1) as usize)
            .map(<[u8]>::len)
            .sum();
        let mut end = start;
        for _ in self.start_line..=self.line {
            end += lines.next().ok_or(AnchorError::InvalidRange)?.len();
        }
        Ok(&bytes[start..end])
    }
}

fn hunk_spans(hunk: DiffHunk) -> ((i64, i64), (i64, i64)) {
    let span = |start: u32, lines: u32| {
        let start = i64::from(start) + i64::from(lines == 0);
        (start, start + i64::from(lines))
    };
    (
        span(hunk.old_start, hunk.old_lines),
        span(hunk.new_start, hunk.new_lines),
    )
}

/// The changes from `original` to `current`, computed once to map many
/// ranges.
pub struct LineMap<'a> {
    original: &'a [u8],
    current: &'a [u8],
    hunks: Vec<DiffHunk>,
}

impl<'a> LineMap<'a> {
    pub fn new(original: &'a [u8], current: &'a [u8]) -> Result<Self, AnchorError> {
        let mut options = DiffOptions::new();
        options.context_lines(0).force_text(true);
        let patch = Patch::from_buffers(original, None, current, None, Some(&mut options))?;
        let hunks = (0..patch.num_hunks())
            .map(|index| {
                let (hunk, _) = patch.hunk(index)?;
                Ok(DiffHunk {
                    old_start: hunk.old_start(),
                    old_lines: hunk.old_lines(),
                    new_start: hunk.new_start(),
                    new_lines: hunk.new_lines(),
                })
            })
            .collect::<Result<_, git2::Error>>()?;
        Ok(Self {
            original,
            current,
            hunks,
        })
    }

    /// The zero-context diff hunks computed between `original` and `current`.
    pub fn hunks(&self) -> &[DiffHunk] {
        &self.hunks
    }

    /// Where `range` of `original` sits in `current`; `None` once an edit
    /// touches it.
    pub fn map(&self, range: ReviewLineRange) -> Result<Option<ReviewLineRange>, AnchorError> {
        let anchored = range.slice(self.original)?;
        let mapped = match remap_range(range.into(), &self.hunks) {
            RemapOutcome::Mapped { start_line, line } => ReviewLineRange { start_line, line },
            RemapOutcome::Outdated => return Ok(None),
            RemapOutcome::InvalidRange => return Err(AnchorError::InvalidRange),
        };
        Ok((mapped.slice(self.current).ok() == Some(anchored)).then_some(mapped))
    }

    /// The lines of `current` that `range` became: the range widened over
    /// every edit that changed, removed or inserted lines within it. `None`
    /// when the edits removed all of its lines.
    pub fn follow(&self, range: ReviewLineRange) -> Result<Option<ReviewLineRange>, AnchorError> {
        range.slice(self.original)?;
        let (start, end) = (i64::from(range.start_line), i64::from(range.line) + 1);
        let mut offset = 0;
        let mut followed: Option<(i64, i64)> = None;

        for &hunk in &self.hunks {
            let ((old_start, old_end), (_, new_end)) = hunk_spans(hunk);
            let inside = if old_start == old_end {
                start < old_start && old_start < end
            } else {
                old_start < end && old_end > start
            };
            if inside {
                let from = followed.map_or(start.min(old_start) + offset, |(from, _)| from);
                followed = Some((from, end.max(old_end) + new_end - old_end));
            } else if old_start >= end {
                break;
            }
            offset = new_end - old_end;
        }

        let (from, to) = followed.unwrap_or((start + offset, end + offset));
        if to <= from {
            return Ok(None);
        }
        let line = |line: i64| u32::try_from(line).map_err(|_| AnchorError::InvalidRange);
        Ok(Some(ReviewLineRange {
            start_line: line(from)?,
            line: line(to - 1)?,
        }))
    }

    /// The lines of `range` that an edit changed or removed: those that do
    /// not map on their own. Empty when the edit only inserted lines inside
    /// the range.
    pub fn edited_lines(&self, range: ReviewLineRange) -> Result<Vec<u32>, AnchorError> {
        let mut edited = Vec::new();
        for line in range.start_line..=range.line {
            if self
                .map(ReviewLineRange {
                    start_line: line,
                    line,
                })?
                .is_none()
            {
                edited.push(line);
            }
        }
        Ok(edited)
    }
}

/// Where `range` of `original` sits in `current`.
pub fn map_range(
    original: &[u8],
    current: &[u8],
    range: ReviewLineRange,
) -> Result<Option<ReviewLineRange>, AnchorError> {
    range.slice(original)?;
    LineMap::new(original, current)?.map(range)
}

/// Lines `from..=to` (1-based, clamped to the text) with their numbers,
/// without line endings (`\n` or `\r\n`).
pub fn numbered_lines(text: &str, from: u32, to: u32) -> Vec<(u32, String)> {
    text.lines()
        .zip(1_u32..)
        .skip_while(|(_, number)| *number < from.max(1))
        .take_while(|(_, number)| *number <= to)
        .map(|(line, number)| (number, line.strip_suffix('\r').unwrap_or(line).to_owned()))
        .collect()
}

#[cfg(test)]
mod tests;
