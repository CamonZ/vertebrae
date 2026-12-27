//! The hunk walk over one changed file: its steps, their identities, and
//! the pieces a new file is cut into.
//!
//! A modified file walks hunk by hunk. A new file (one hunk adding it from
//! its first line onto nothing) walks code block by code block: each piece
//! starts at its block and runs to the line before the next, so every line
//! belongs to exactly one piece and blank lines between blocks go to the
//! block above. A file without text hunks is one whole-file step.
//!
//! A step's identity is `path#newStart:oldStart`, one-based even on an
//! empty side; review stories and score artifacts key hunks by it. Its
//! fingerprint hashes what it changes, as `walkSteps.ts` does, so a
//! reviewed mark or story reference holds while that content is equal.

use crate::comparison::WorktreeChange;
use crate::fingerprint::fnv1a64;
use vertebrae_syntax::{code_blocks::code_blocks, semantic::LineSpan};

/// One step of the walk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// `path#newStart:oldStart`, or the path for a whole-file step.
    pub id: String,
    /// The path and changed lines (`+`/`-` and their text) hashed, or a
    /// whole-file step's path, status, patch and (when known) content.
    pub fingerprint: String,
    pub kind: StepKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepKind {
    /// A file without text hunks: a marker, binary or mode-only change.
    WholeFile,
    /// One `@@` hunk as written, from its header through its rows, with
    /// the lines it shows on each side.
    Hunk {
        old: Option<LineSpan>,
        new: Option<LineSpan>,
        hunk: String,
    },
    /// Piece `index` (from 1) of `count` of a new file: its `lines`, its
    /// one-hunk `patch`, and that patch's `hunk`.
    Piece {
        index: usize,
        count: usize,
        lines: LineSpan,
        hunk: String,
        patch: String,
    },
}

impl Step {
    /// The lines the step shows on the new side.
    pub fn new_lines(&self) -> Option<LineSpan> {
        match &self.kind {
            StepKind::WholeFile => None,
            StepKind::Hunk { new, .. } => *new,
            StepKind::Piece { lines, .. } => Some(*lines),
        }
    }

    /// The lines the step adds or deletes, top to bottom, each on the side
    /// it exists on.
    pub(crate) fn changed_lines(&self) -> Vec<ChangedLine> {
        let (StepKind::Hunk { hunk, .. } | StepKind::Piece { hunk, .. }) = &self.kind else {
            return Vec::new();
        };
        let mut lines = Vec::new();

        for hunk in hunks(hunk) {
            let (mut old, mut new) = (hunk.old_start, hunk.new_start);

            for row in &hunk.rows {
                match row.kind {
                    Kind::Add => lines.push(ChangedLine::New(new)),
                    Kind::Del => lines.push(ChangedLine::Old(old)),
                    Kind::Context => {}
                }
                old += u32::from(row.kind != Kind::Add);
                new += u32::from(row.kind != Kind::Del);
            }
        }

        lines
    }
}

/// A changed line's number on the side it exists on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChangedLine {
    Old(u32),
    New(u32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Context,
    Add,
    Del,
}

struct Row<'a> {
    kind: Kind,
    text: &'a str,
    no_newline: bool,
}

/// The fingerprint of a step changing `rows` of `path`.
fn fingerprint_of(path: &str, rows: &[Row<'_>]) -> String {
    let mut text = path.to_owned();

    for row in rows {
        let sign = match row.kind {
            Kind::Add => '+',
            Kind::Del => '-',
            Kind::Context => continue,
        };

        text.push('\n');
        text.push(sign);
        text.push_str(row.text);
    }

    fnv1a64(&text)
}

/// One `@@` hunk of a file patch, as written.
struct Hunk<'a> {
    old_start: u32,
    old_count: u32,
    new_start: u32,
    new_count: u32,
    rows: Vec<Row<'a>>,
    /// The header through the line before the next header.
    raw: &'a str,
}

impl Hunk<'_> {
    /// The line a side's rows start at: an empty side names the line before it.
    fn first(start: u32, count: u32) -> u32 {
        start + u32::from(count == 0)
    }

    fn id(&self, path: &str) -> String {
        format!(
            "{path}#{}:{}",
            Self::first(self.new_start, self.new_count),
            Self::first(self.old_start, self.old_count)
        )
    }

    /// A new file's only hunk: one hunk adding the file from its first line.
    fn creates(&self) -> bool {
        self.old_count == 0 && self.new_start == 1
    }
}

fn span(start: u32, count: u32) -> Option<LineSpan> {
    count.checked_sub(1).map(|offset| LineSpan {
        start,
        end: start + offset,
    })
}

/// `-12,3` or `+12` as (start, count); a missing count is one.
fn range(token: &str, sign: char) -> Option<(u32, u32)> {
    let range = token.strip_prefix(sign)?;
    let (start, count) = range.split_once(',').unwrap_or((range, "1"));
    Some((start.parse().ok()?, count.parse().ok()?))
}

fn header(line: &str) -> Option<((u32, u32), (u32, u32))> {
    let mut fields = line.strip_prefix("@@ ")?.split(' ');
    let old = range(fields.next()?, '-')?;
    let new = range(fields.next()?, '+')?;
    (fields.next()? == "@@").then_some((old, new))
}

/// A file patch's hunks. Rows are read while the header's counts last; a
/// `\` line marks the row before it as lacking a final newline.
fn hunks(patch: &str) -> Vec<Hunk<'_>> {
    let starts: Vec<usize> = patch
        .match_indices("@@ -")
        .filter(|(i, _)| *i == 0 || patch.as_bytes()[i - 1] == b'\n')
        .map(|(i, _)| i)
        .collect();
    let mut hunks = Vec::new();
    for (index, &start) in starts.iter().enumerate() {
        let raw = &patch[start..starts.get(index + 1).copied().unwrap_or(patch.len())];
        let mut lines = raw.split('\n');
        let Some(((old_start, mut old_left), (new_start, mut new_left))) =
            lines.next().and_then(header)
        else {
            continue;
        };
        let mut hunk = Hunk {
            old_start,
            old_count: old_left,
            new_start,
            new_count: new_left,
            rows: Vec::new(),
            raw,
        };
        for line in lines {
            if line.starts_with('\\') {
                if let Some(row) = hunk.rows.last_mut() {
                    row.no_newline = true;
                }
                continue;
            }
            if old_left == 0 && new_left == 0 {
                break;
            }
            let (kind, text) = match line.as_bytes().first() {
                Some(b'+') => (Kind::Add, &line[1..]),
                Some(b'-') => (Kind::Del, &line[1..]),
                Some(b' ') => (Kind::Context, &line[1..]),
                _ => (Kind::Context, line),
            };
            if kind != Kind::Add {
                old_left = old_left.saturating_sub(1);
            }
            if kind != Kind::Del {
                new_left = new_left.saturating_sub(1);
            }
            hunk.rows.push(Row {
                kind,
                text,
                no_newline: false,
            });
        }
        hunks.push(hunk);
    }
    hunks
}

/// The hunk creating a new file, when the patch is one.
fn created(patch: &str) -> Option<Hunk<'_>> {
    let mut hunks = hunks(patch);
    (hunks.len() == 1 && hunks[0].creates()).then(|| hunks.remove(0))
}

fn source(hunk: &Hunk<'_>) -> String {
    hunk.rows
        .iter()
        .map(|row| row.text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The pieces a new file walks in, from its patch; `None` when the file is
/// not new or its language has no blocks (it walks as one hunk).
pub fn pieces(path: &str, patch: &str) -> Option<Vec<LineSpan>> {
    let hunk = created(patch)?;
    cut(&hunk, code_blocks(path, &source(&hunk))?)
}

/// Blocks cut into pieces covering lines 1..=newCount without gaps.
fn cut(hunk: &Hunk<'_>, blocks: Vec<LineSpan>) -> Option<Vec<LineSpan>> {
    // Blocks cut from an older text may start past the end; they go.
    let starts: Vec<u32> = blocks
        .iter()
        .enumerate()
        .filter(|(i, block)| *i == 0 || block.start <= hunk.new_count)
        .map(|(i, block)| if i == 0 { 1 } else { block.start })
        .collect();
    if starts.is_empty() {
        return None;
    }
    Some(
        starts
            .iter()
            .enumerate()
            .map(|(i, &start)| LineSpan {
                start,
                end: starts.get(i + 1).map_or(hunk.new_count, |next| next - 1),
            })
            .collect(),
    )
}

/// A new file's rows in `piece`: they are all additions, row `i` being
/// line `i + 1`.
fn piece_rows<'h, 'a>(hunk: &'h Hunk<'a>, piece: LineSpan) -> &'h [Row<'a>] {
    hunk.rows
        .get((piece.start - 1) as usize..piece.end as usize)
        .unwrap_or_default()
}

/// A one-hunk patch holding a new file's `piece`, as git would write it.
fn piece_patch(change: &WorktreeChange, added: bool, rows: &[Row<'_>], piece: LineSpan) -> String {
    let path = &change.path;
    let old = (!added).then(|| change.old_path.as_deref().unwrap_or(path));
    let mut text = format!(
        "diff --git a/{} b/{path}\n--- {}\n+++ b/{path}\n@@ -0,0 +{},{} @@\n",
        old.unwrap_or(path),
        old.map_or("/dev/null".into(), |old| format!("a/{old}")),
        piece.start,
        rows.len(),
    );
    for row in rows {
        text.push('+');
        text.push_str(row.text);
        if row.no_newline {
            text.push_str("\n\\ No newline at end of file");
        }
        text.push('\n');
    }
    text
}

/// The file's walk steps, top to bottom, cutting a new file in `pieces`
/// as given.
fn steps_with(change: &WorktreeChange, pieces: Option<&[LineSpan]>) -> Vec<Step> {
    let whole = || {
        let mut text = format!(
            "{}\n{}\n{}",
            change.path,
            change.status.as_str(),
            change.patch
        );
        if let Some(content) = &change.content {
            text.push('\n');
            text.push_str(content);
        }

        vec![Step {
            id: change.path.clone(),
            fingerprint: fnv1a64(&text),
            kind: StepKind::WholeFile,
        }]
    };
    if change.marker.is_some() {
        return whole();
    }
    let hunks = hunks(&change.patch);
    if hunks.is_empty() {
        return whole();
    }
    if let (Some(pieces), [hunk]) = (pieces.filter(|p| !p.is_empty()), hunks.as_slice()) {
        if hunk.creates() {
            let added = change.patch.lines().any(|line| line == "--- /dev/null");
            return pieces
                .iter()
                .enumerate()
                .map(|(i, &piece)| {
                    let rows = piece_rows(hunk, piece);
                    let patch = piece_patch(change, added, rows, piece);

                    Step {
                        id: format!("{}#{}:1", change.path, piece.start),
                        fingerprint: fingerprint_of(&change.path, rows),
                        kind: StepKind::Piece {
                            index: i + 1,
                            count: pieces.len(),
                            lines: piece,
                            hunk: patch[patch.find("\n@@ ").map_or(0, |i| i + 1)..].to_owned(),
                            patch,
                        },
                    }
                })
                .collect();
        }
    }
    hunks
        .iter()
        .map(|hunk| Step {
            id: hunk.id(&change.path),
            fingerprint: fingerprint_of(&change.path, &hunk.rows),
            kind: StepKind::Hunk {
                old: span(hunk.old_start, hunk.old_count),
                new: span(hunk.new_start, hunk.new_count),
                hunk: hunk.raw.to_owned(),
            },
        })
        .collect()
}

/// The file's walk steps, cutting a new file into its code blocks.
pub fn steps(change: &WorktreeChange) -> Vec<Step> {
    let pieces = change
        .marker
        .is_none()
        .then(|| pieces(&change.path, &change.patch))
        .flatten();
    steps_with(change, pieces.as_deref())
}

#[cfg(test)]
mod tests;
