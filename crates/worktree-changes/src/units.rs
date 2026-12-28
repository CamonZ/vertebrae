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
    /// The function's name after its enclosing declarations', or a test
    /// case's first line; empty for other units.
    pub name: String,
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

    let whole = LineSpan {
        start: 1,
        end: after.lines().count().max(1) as u32,
    };
    units.extend(unit(
        UnitScope::Diff,
        whole,
        source.diff(change.patch.clone()),
    ));

    if !changed_ranges.is_empty() {
        let changed = |span: &LineSpan| {
            changed_ranges
                .iter()
                .any(|range| span.overlaps(range.start, range.end))
        };
        for span in code_blocks(&change.path, &after).unwrap_or_default() {
            if changed(&span) {
                units.extend(unit(UnitScope::Block, span, source.block(span)));
            }
        }
        for (span, name) in functions(&change.path, &after, &source)
            .into_iter()
            .filter(|(span, _)| changed(span))
        {
            let function = unit(UnitScope::Function, span, source.function(span));
            units.extend(function.map(|unit| ScoringUnit { name, ..unit }));
        }
    }

    if present {
        units.extend(unit(UnitScope::File, whole, source.file()));
    }
    units
}

/// A unit of the new side; `None` when the model reads nothing of it.
fn unit(scope: UnitScope, lines: LineSpan, job: Option<Job>) -> Option<ScoringUnit> {
    Some(ScoringUnit {
        scope,
        lines,
        name: String::new(),
        job: job?,
        declarations: Vec::new(),
        fingerprint: None,
        patch: None,
    })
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
            name: String::new(),
            declarations: touched,
            fingerprint: Some(step.fingerprint),
            patch: Some(hunk.clone()),
        });
    }

    (units, changed_ranges)
}

/// Declared functions and methods, plus test cases that are not
/// declarations (`it(…)`, ExUnit `test`), each with its name; a case around
/// a declared function is that function.
fn functions(path: &str, after: &str, source: &Source) -> Vec<(LineSpan, String)> {
    let snapshot: MemorySnapshot = [(path.to_owned(), after.to_owned())].into_iter().collect();
    let mut functions: Vec<(LineSpan, String)> = EmbeddedProvider::new()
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
        .map(|symbol| {
            let mut name = symbol.scope;
            name.push(symbol.name);
            (symbol.span, name.join(" > "))
        })
        .collect();
    let first_line = |case: &LineSpan| {
        let index = usize::try_from(case.start).unwrap_or(1).saturating_sub(1);
        after.lines().nth(index).unwrap_or_default().trim()
    };
    let cases: Vec<(LineSpan, String)> = source
        .test_cases()
        .iter()
        .filter(|case| {
            !functions
                .iter()
                .any(|(f, _)| case.contains(f.start) && case.contains(f.end))
        })
        .map(|case| (*case, first_line(case).to_owned()))
        .collect();
    functions.extend(cases);
    functions.sort();
    functions
}
