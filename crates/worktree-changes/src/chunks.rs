//! The chunks of a captured branch: the walk's steps, each with the
//! declaration it is in, as a review revision records them.

use std::path::Path;

use vertebrae_syntax::semantic::{DeclarationDiff, LineSpan, ScopeSegment, SemanticOutcome};

use crate::capture::Capture;
use crate::comparison::{
    self, ComparisonEndpoint, ComparisonRequest, ComparisonSnapshot, DiffTotals, WorktreeChange,
    WorktreeChanges,
};
use crate::git::{self, GitError, MarkerReason};
use crate::patch::FileStatus;
use crate::sides;
use crate::walk::{self, ChangedLine, StepKind};

/// One step of the walk, named by what survives a rebase.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
pub struct ChangeChunk {
    pub path: String,
    /// The walk step's fingerprint: equal while its changed lines are.
    pub fingerprint: String,
    /// Its enclosing declarations (`impl GhCliAuth > fn resolve`); empty
    /// when it is in none, or the language is not known.
    pub scope: String,
    /// The lines it shows on the new side; `None` when it only deletes, or
    /// has no text.
    pub lines: Option<LineSpan>,
}

/// Every change between the capture's merge base and its files. Reads only
/// what the capture holds, never the files on disk.
pub fn changes(root: &Path, capture: &Capture) -> Result<WorktreeChanges, GitError> {
    let mut changes = comparison::load_comparison(
        root,
        ComparisonRequest {
            base: Some(ComparisonEndpoint::Ref(capture.merge_base.clone())),
            target: ComparisonEndpoint::Ref(capture.tip().to_owned()),
            merge_base: false,
        },
    )?;
    list_omitted(root, capture, &mut changes.files)?;
    name_contents(root, capture, &mut changes.files)?;

    Ok(changes)
}

/// What changed from one capture of a branch to a later one.
pub fn between(
    root: &Path,
    before: &Capture,
    after: &Capture,
) -> Result<WorktreeChanges, GitError> {
    comparison::load_comparison(
        root,
        ComparisonRequest {
            base: Some(ComparisonEndpoint::Ref(before.tip().to_owned())),
            target: ComparisonEndpoint::Ref(after.tip().to_owned()),
            merge_base: false,
        },
    )
}

/// Every chunk of the capture's changes, in walk order.
pub fn chunks(root: &Path, capture: &Capture) -> Result<Vec<ChangeChunk>, GitError> {
    let read = chunks_with_text(root, capture)?;

    Ok(read.into_iter().map(|(chunk, _)| chunk).collect())
}

/// [`chunks`], each with the lines it shows, as a patch writes them. A file
/// without text has none.
pub fn chunks_with_text(
    root: &Path,
    capture: &Capture,
) -> Result<Vec<(ChangeChunk, String)>, GitError> {
    let changes = changes(root, capture)?;

    Ok(changes
        .files
        .iter()
        .flat_map(|change| file_chunks(root, &changes.comparison, change))
        .collect())
}

/// Files the capture could not keep are listed as the Changes view lists
/// them: whole, without a patch.
fn list_omitted(
    root: &Path,
    capture: &Capture,
    files: &mut Vec<WorktreeChange>,
) -> Result<(), GitError> {
    if capture.omitted.is_empty() {
        return Ok(());
    }
    let repo = git::repository(root)?;
    let base = repo
        .find_commit(git2::Oid::from_str(&capture.merge_base)?)?
        .tree()?;

    for omitted in &capture.omitted {
        files.retain(|file| file.path != omitted.path);
        let at = files.partition_point(|file| file.path < omitted.path);
        let status = match base.get_path(Path::new(&omitted.path)) {
            Ok(_) => FileStatus::Modified,
            Err(_) => FileStatus::Added,
        };

        files.insert(
            at,
            WorktreeChange {
                path: omitted.path.clone(),
                old_path: None,
                status,
                patch: String::new(),
                totals: DiffTotals::default(),
                marker: Some(MarkerReason::TooLarge),
                content: Some(format!("{} bytes", omitted.size)),
            },
        );
    }

    Ok(())
}

/// Name both sides of each file without a patch by their blobs.
fn name_contents(
    root: &Path,
    capture: &Capture,
    files: &mut [WorktreeChange],
) -> Result<(), GitError> {
    let mut unnamed = files
        .iter_mut()
        .filter(|file| file.marker.is_some() && file.content.is_none())
        .peekable();
    if unnamed.peek().is_none() {
        return Ok(());
    }
    let repo = git::repository(root)?;
    let tree = |commit: &str| repo.find_commit(git2::Oid::from_str(commit)?)?.tree();
    let (base, tip) = (tree(&capture.merge_base)?, tree(capture.tip())?);
    let blob = |tree: &git2::Tree<'_>, path: &str| {
        tree.get_path(Path::new(path))
            .map(|entry| entry.id().to_string())
            .unwrap_or_default()
    };

    for file in unnamed {
        let old = file.old_path.as_deref().unwrap_or(&file.path);
        file.content = Some(format!("{}..{}", blob(&base, old), blob(&tip, &file.path)));
    }

    Ok(())
}

fn file_chunks(
    root: &Path,
    comparison: &ComparisonSnapshot,
    change: &WorktreeChange,
) -> Vec<(ChangeChunk, String)> {
    let steps = walk::steps(change);
    let semantic = change.marker.is_none().then(|| {
        sides::load(
            root,
            comparison,
            &change.path,
            change.old_path.as_deref(),
            true,
        )
        .ok()
        .and_then(|sides| sides.semantic)
    });
    let declarations = match semantic.flatten() {
        Some(SemanticOutcome::Semantic { declarations, .. }) => declarations,
        Some(SemanticOutcome::Fallback { .. }) | None => Vec::new(),
    };

    steps
        .into_iter()
        .map(|step| {
            let chunk = ChangeChunk {
                path: change.path.clone(),
                scope: scope(&declarations, &step.changed_lines()),
                lines: step.new_lines(),
                fingerprint: step.fingerprint,
            };
            let text = match step.kind {
                StepKind::WholeFile => String::new(),
                StepKind::Hunk { hunk, .. } | StepKind::Piece { hunk, .. } => hunk,
            };

            (chunk, text)
        })
        .collect()
}

/// The innermost changed declaration holding the first of `lines`, else any
/// of them, as `declarationPaths` in the GUI's `reviewStory.ts` names it.
fn scope(declarations: &[DeclarationDiff], lines: &[ChangedLine]) -> String {
    let innermost = |lines: &[ChangedLine]| {
        declarations
            .iter()
            .filter(|declaration| declaration.subject.is_some() || !declaration.scope.is_empty())
            .filter(|declaration| lines.iter().any(|line| holds(declaration, *line)))
            .reduce(|best, next| match next.scope.len() > best.scope.len() {
                true => next,
                false => best,
            })
    };

    innermost(&lines[..lines.len().min(1)])
        .or_else(|| innermost(lines))
        .map(|declaration| {
            declaration
                .scope
                .iter()
                .chain(&declaration.subject)
                .map(segment)
                .collect::<Vec<_>>()
                .join(" > ")
        })
        .unwrap_or_default()
}

fn segment(segment: &ScopeSegment) -> String {
    format!("{} {}", segment.keyword, segment.name)
        .trim()
        .to_owned()
}

fn holds(declaration: &DeclarationDiff, line: ChangedLine) -> bool {
    std::iter::once(declaration.change.spans())
        .chain(declaration.parts.iter().map(|part| part.spans()))
        .any(|(old, new)| {
            let (span, line) = match line {
                ChangedLine::Old(line) => (old, line),
                ChangedLine::New(line) => (new, line),
            };
            span.is_some_and(|span| span.contains(line))
        })
}

#[cfg(test)]
mod tests;
