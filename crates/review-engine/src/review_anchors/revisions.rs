//! Lines of one commit, and where they are in another commit of the branch.

use std::path::Path;

use git2::{DiffFindOptions, Oid, Repository};
use serde::{Deserialize, Serialize};
use vertebrae_worktree_changes::git::repository;

use super::{commit_file, map_range, read_text, AnchorError, ReviewLineRange, Source};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct DiscussedLines {
    pub path: String,
    pub range: ReviewLineRange,
}

fn open(root: &Path) -> Result<Repository, AnchorError> {
    repository(root).map_err(|_| AnchorError::NotRepository)
}

fn oid(commit: &str) -> Result<Oid, AnchorError> {
    Oid::from_str(commit).map_err(|_| AnchorError::MissingCommit)
}

/// The text of `lines` at `commit`, line endings included.
pub fn text_at(root: &Path, commit: &str, lines: &DiscussedLines) -> Result<String, AnchorError> {
    let source = Source::Commit(oid(commit)?);
    let bytes = read_text(&open(root)?, source, &lines.path)?.ok_or(AnchorError::InvalidPath)?;

    std::str::from_utf8(lines.range.slice(&bytes)?)
        .map(str::to_owned)
        .map_err(|_| AnchorError::Unreadable)
}

/// The file `path` at `commit`; `None` when there is none.
pub fn file_at(root: &Path, commit: &str, path: &str) -> Result<Option<String>, AnchorError> {
    let bytes = read_text(&open(root)?, Source::Commit(oid(commit)?), path)?;

    bytes
        .map(|bytes| String::from_utf8(bytes).map_err(|_| AnchorError::Unreadable))
        .transpose()
}

/// Where `lines` of `from` are in `to`, also in a renamed file; `None` once
/// they were changed or removed. A diff sees lines that moved within their
/// file as removed and added again, so those are looked for in `shown`:
/// where `to` has the change they were part of.
pub fn follow(
    root: &Path,
    (from, to): (&str, &str),
    lines: &DiscussedLines,
    shown: Option<ReviewLineRange>,
) -> Result<Option<DiscussedLines>, AnchorError> {
    if from == to {
        return Ok(Some(lines.clone()));
    }
    let (repo, from, to) = (open(root)?, oid(from)?, oid(to)?);
    let original = commit_file(&repo, from, &lines.path)?.ok_or(AnchorError::InvalidPath)?;
    let path = match commit_file(&repo, to, &lines.path)? {
        Some(_) => Some(lines.path.clone()),
        None => renamed(&repo, from, to, &lines.path)?,
    };
    let Some(path) = path else {
        return Ok(None);
    };
    let Some(current) = commit_file(&repo, to, &path)? else {
        return Ok(None);
    };
    let range = match (map_range(&original, &current, lines.range)?, shown) {
        (Some(range), _) => Some(range),
        (None, Some(shown)) => only_copy(lines.range.slice(&original)?, &current, shown),
        (None, None) => None,
    };

    Ok(range.map(|range| DiscussedLines { path, range }))
}

/// What `path` is called in `to`, when it was renamed.
fn renamed(
    repo: &Repository,
    from: Oid,
    to: Oid,
    path: &str,
) -> Result<Option<String>, AnchorError> {
    let (from, to) = (
        repo.find_commit(from)?.tree()?,
        repo.find_commit(to)?.tree()?,
    );
    let mut diff = repo.diff_tree_to_tree(Some(&from), Some(&to), None)?;
    diff.find_similar(Some(DiffFindOptions::new().renames(true)))?;

    Ok(diff
        .deltas()
        .find(|delta| {
            delta.status() == git2::Delta::Renamed
                && delta.old_file().path() == Some(Path::new(path))
        })
        .and_then(|delta| Some(delta.new_file().path()?.to_str()?.to_owned())))
}

/// The one place within `shown` that reads `wanted`.
fn only_copy(wanted: &[u8], current: &[u8], shown: ReviewLineRange) -> Option<ReviewLineRange> {
    let below = u32::try_from(wanted.split_inclusive(|byte| *byte == b'\n').count())
        .ok()?
        .checked_sub(1)?;
    let mut copies = (shown.start_line..=shown.line.saturating_sub(below))
        .map(|start_line| ReviewLineRange {
            start_line,
            line: start_line + below,
        })
        .filter(|range| range.slice(current).is_ok_and(|lines| lines == wanted));

    copies.next().filter(|_| copies.next().is_none())
}
