//! Following a line range from one version of a file to another: a range
//! maps only while every line of it is unchanged and contiguous.

use git2::{DiffOptions, Patch};
use serde::{Deserialize, Serialize};

use super::AnchorError;

/// Lines `start_line..=line`, 1-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewLineRange {
    pub(crate) start_line: u32,
    pub(crate) line: u32,
}

impl ReviewLineRange {
    /// The bytes of the range, line endings included.
    pub(crate) fn slice(self, bytes: &[u8]) -> Result<&[u8], AnchorError> {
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

#[derive(Clone, Copy, Debug)]
struct Hunk {
    old_start: u32,
    old_lines: u32,
    new_start: u32,
    new_lines: u32,
}

impl Hunk {
    /// The hunk's old and new lines as half-open line spans. An empty span
    /// sits before the line after the one git reports.
    fn spans(self) -> ((i64, i64), (i64, i64)) {
        let span = |start: u32, lines: u32| {
            let start = i64::from(start) + i64::from(lines == 0);
            (start, start + i64::from(lines))
        };
        (
            span(self.old_start, self.old_lines),
            span(self.new_start, self.new_lines),
        )
    }
}

/// The changes from `original` to `current`, computed once to map many
/// ranges.
pub(crate) struct LineMap<'a> {
    original: &'a [u8],
    current: &'a [u8],
    hunks: Vec<Hunk>,
}

impl<'a> LineMap<'a> {
    pub(crate) fn new(original: &'a [u8], current: &'a [u8]) -> Result<Self, AnchorError> {
        let mut options = DiffOptions::new();
        options.context_lines(0).force_text(true);
        let patch = Patch::from_buffers(original, None, current, None, Some(&mut options))?;
        let hunks = (0..patch.num_hunks())
            .map(|index| {
                let (hunk, _) = patch.hunk(index)?;
                Ok(Hunk {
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

    /// Where `range` of `original` sits in `current`; `None` once an edit
    /// touches it.
    pub(crate) fn map(
        &self,
        range: ReviewLineRange,
    ) -> Result<Option<ReviewLineRange>, AnchorError> {
        let anchored = range.slice(self.original)?;
        let mut offset = 0_i64;
        for hunk in &self.hunks {
            let start = hunk.old_start;
            let removed = hunk.old_lines;
            if removed == 0 {
                if start >= range.line {
                    break;
                }
                if start >= range.start_line {
                    return Ok(None);
                }
            } else {
                if start > range.line {
                    break;
                }
                if start + removed > range.start_line {
                    return Ok(None);
                }
            }
            offset += i64::from(hunk.new_lines) - i64::from(removed);
        }

        let mapped = ReviewLineRange {
            start_line: u32::try_from(i64::from(range.start_line) + offset)
                .map_err(|_| AnchorError::InvalidRange)?,
            line: u32::try_from(i64::from(range.line) + offset)
                .map_err(|_| AnchorError::InvalidRange)?,
        };
        Ok((mapped.slice(self.current).ok() == Some(anchored)).then_some(mapped))
    }

    /// The lines of `current` that `range` became: the range widened over
    /// every edit that changed, removed or inserted lines within it. `None`
    /// when the edits removed all of its lines.
    pub(crate) fn follow(
        &self,
        range: ReviewLineRange,
    ) -> Result<Option<ReviewLineRange>, AnchorError> {
        range.slice(self.original)?;
        let (start, end) = (i64::from(range.start_line), i64::from(range.line) + 1);
        let mut offset = 0;
        let mut followed: Option<(i64, i64)> = None;

        for hunk in &self.hunks {
            let ((old_start, old_end), (_, new_end)) = hunk.spans();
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
    pub(crate) fn edited_lines(&self, range: ReviewLineRange) -> Result<Vec<u32>, AnchorError> {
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
pub(crate) fn map_range(
    original: &[u8],
    current: &[u8],
    range: ReviewLineRange,
) -> Result<Option<ReviewLineRange>, AnchorError> {
    range.slice(original)?;
    LineMap::new(original, current)?.map(range)
}

/// Lines `from..=to` (1-based, clamped to the text) with their numbers,
/// without line endings (`\n` or `\r\n`).
pub(crate) fn numbered_lines(text: &str, from: u32, to: u32) -> Vec<(u32, String)> {
    text.lines()
        .zip(1_u32..)
        .skip_while(|(_, number)| *number < from.max(1))
        .take_while(|(_, number)| *number <= to)
        .map(|(line, number)| (number, line.strip_suffix('\r').unwrap_or(line).to_owned()))
        .collect()
}

#[cfg(test)]
mod tests;
