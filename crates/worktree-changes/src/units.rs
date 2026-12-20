//! The units the code-scoring model reads for one changed file: each walk
//! step (hunk, or a new file's piece), the whole diff, the code blocks and
//! functions (test cases included) that overlap a changed range, and the
//! file. Each unit carries its routed [`Job`], whose key names its input.

use crate::comparison::{ComparisonSnapshot, WorktreeChange};
use crate::files::FileBody;
use crate::walk::{self, StepKind};
use crate::{intelligence, sides};
use std::path::Path;
use vertebrae_code_scoring::{HunkLines, Job, Source, Touched};
use vertebrae_syntax::{
    code_blocks::code_blocks,
    intelligence::{Budget, CodeIntelligence, EmbeddedProvider, MemorySnapshot, Snapshot},
    semantic::{DeclarationDiff, DeclarationKind, LineSpan, SemanticOutcome},
};

/// What a unit covers. A hunk unit is named by its walk step's identity
/// (`path#newStart:oldStart`); the other kinds by their lines alone.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UnitScope {
    Hunk {
        #[serde(rename = "hunk")]
        id: String,
    },
    Diff,
    Block,
    Function,
    File,
}

#[derive(Debug)]
pub struct ScoringUnit {
    pub scope: UnitScope,
    pub lines: LineSpan,
    pub job: Job,
    /// The named declarations a hunk touches; empty for other units.
    pub declarations: Vec<Touched>,
    /// A hunk's walk step fingerprint; `None` for other units.
    pub fingerprint: Option<String>,
    pub patch: Option<String>,
}

/// The units of `change` in `comparison`, read from the worktree at
/// `root`. Hunk prompts carry `title` (the ticket's).
pub fn units(
    root: &Path,
    comparison: &ComparisonSnapshot,
    change: &WorktreeChange,
    title: &str,
) -> Result<Vec<ScoringUnit>, String> {
    let sides = sides::load(
        root,
        comparison,
        &change.path,
        change.old_path.as_deref(),
        true,
    )
    .map_err(|e| e.to_string())?;
    // A test file is read with the production file it tests, from the same revision.
    let target = || intelligence::open_snapshot(root, &sides::target_snapshot(comparison)).ok();
    Ok(units_for_sides(change, title, sides, target))
}

/// [`units`] over already-loaded sides; `target` opens the revision a test
/// file's subject is read from.
pub fn units_for_sides(
    change: &WorktreeChange,
    title: &str,
    sides: sides::ChangeSides,
    target: impl FnOnce() -> Option<Box<dyn Snapshot>>,
) -> Vec<ScoringUnit> {
    let declarations = if let Some(SemanticOutcome::Semantic { declarations, .. }) = &sides.semantic
    {
        declarations.as_slice()
    } else {
        &[]
    };
    let present = matches!(&sides.new, FileBody::Text { .. });
    let after = match sides.new {
        FileBody::Text { contents, .. } => Some(contents),
        FileBody::Missing => Some(String::new()),
        FileBody::Binary | FileBody::TooLarge | FileBody::Unreadable { .. } => None,
    };

    let mut source = Source::new(change.path.clone(), after.clone().unwrap_or_default());
    source.find_subject(target, intelligence::embedded(), &intelligence::budget());

    let (mut units, changed_ranges) = hunk_units(change, title, declarations, &source);
    let Some(after) = after else {
        return units;
    };

    let mut push = |scope, lines, job: Option<Job>| {
        if let Some(job) = job {
            units.push(ScoringUnit {
                scope,
                lines,
                job,
                declarations: Vec::new(),
                fingerprint: None,
                patch: None,
            });
        }
    };

    let whole = LineSpan {
        start: 1,
        end: after.lines().count().max(1) as u32,
    };
    push(UnitScope::Diff, whole, source.diff(change.patch.clone()));

    if !changed_ranges.is_empty() {
        let changed = |span: &LineSpan| {
            changed_ranges
                .iter()
                .any(|range| span.overlaps(range.start, range.end))
        };
        for span in code_blocks(&change.path, &after).unwrap_or_default() {
            if changed(&span) {
                push(UnitScope::Block, span, source.block(span));
            }
        }
        for span in functions(&change.path, &after, &source)
            .into_iter()
            .filter(changed)
        {
            push(UnitScope::Function, span, source.function(span));
        }
    }

    if present {
        push(UnitScope::File, whole, source.file());
    }
    units
}

fn hunk_units(
    change: &WorktreeChange,
    title: &str,
    declarations: &[DeclarationDiff],
    source: &Source,
) -> (Vec<ScoringUnit>, Vec<LineSpan>) {
    let mut units = Vec::new();
    let mut changed_ranges = Vec::new();

    for step in walk::steps(change) {
        let (old, new, hunk) = match &step.kind {
            StepKind::WholeFile => continue,
            StepKind::Hunk { old, new, hunk } => (*old, *new, hunk),
            StepKind::Piece { lines, hunk, .. } => (None, Some(*lines), hunk),
        };
        let Some(lines) = new.or(old) else {
            continue;
        };
        changed_ranges.extend(new);
        let hunk_lines = HunkLines { old, new };
        let touched = hunk_lines.touched(declarations);
        units.push(ScoringUnit {
            job: source.hunk(title.into(), declarations, hunk_lines, hunk),
            scope: UnitScope::Hunk { id: step.id },
            lines,
            declarations: touched,
            fingerprint: Some(step.fingerprint),
            patch: Some(hunk.clone()),
        });
    }

    (units, changed_ranges)
}

/// Declared functions and methods, plus test cases that are not
/// declarations (`it(…)`, ExUnit `test`); a case around a declared
/// function is that function.
fn functions(path: &str, after: &str, source: &Source) -> Vec<LineSpan> {
    let snapshot: MemorySnapshot = [(path.to_owned(), after.to_owned())].into_iter().collect();
    let mut functions: Vec<LineSpan> = EmbeddedProvider::new()
        .definitions(&snapshot, path, &Budget::default())
        .map(|answer| answer.items)
        .unwrap_or_default()
        .into_iter()
        .filter(|symbol| {
            matches!(
                symbol.kind,
                DeclarationKind::Function | DeclarationKind::Method
            )
        })
        .map(|symbol| symbol.span)
        .collect();
    let cases: Vec<LineSpan> = source
        .test_cases()
        .iter()
        .filter(|case| {
            !functions
                .iter()
                .any(|f| case.contains(f.start) && case.contains(f.end))
        })
        .copied()
        .collect();
    functions.extend(cases);
    functions.sort();
    functions
}
