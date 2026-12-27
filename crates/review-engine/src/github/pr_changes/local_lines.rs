//! Which lines of the PR view are local only: in the worktree, not on the
//! PR head. Classified by absolute line numbers in each file, so the three
//! comparisons involved never need to agree on hunk boundaries.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use vertebrae_worktree_changes::comparison::{WorktreeChange, WorktreeChanges};

/// An inclusive run of line numbers on one side of a file's diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LineRange {
    pub start: u32,
    pub end: u32,
}

/// One file's local-only lines in the PR view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalLines {
    /// The file's path in the PR view (its new path).
    pub path: String,
    /// Added lines, by worktree line number, the PR head does not have.
    pub additions: Vec<LineRange>,
    /// Removed lines, by base line number, the PR head still has.
    pub deletions: Vec<LineRange>,
}

/// The lines a unified patch removes (old numbers) and adds (new numbers).
#[derive(Default)]
struct PatchLines {
    deleted: BTreeSet<u32>,
    added: BTreeSet<u32>,
}

fn patch_lines(patch: &str) -> PatchLines {
    let mut lines = PatchLines::default();
    let (mut old, mut new) = (0u32, 0u32);
    let mut in_hunk = false;
    for line in patch.lines() {
        if let Some(header) = line.strip_prefix("@@ -") {
            let mut ranges = header.split(' ');
            let start = |range: Option<&str>| {
                range
                    .and_then(|range| range.trim_start_matches('+').split(',').next())
                    .and_then(|start| start.parse::<u32>().ok())
            };
            match (start(ranges.next()), start(ranges.next())) {
                (Some(o), Some(n)) => {
                    (old, new) = (o, n);
                    in_hunk = true;
                }
                _ => in_hunk = false,
            }
            continue;
        }
        if !in_hunk {
            continue;
        }
        match line.as_bytes().first() {
            Some(b'-') => {
                lines.deleted.insert(old);
                old += 1;
            }
            Some(b'+') => {
                lines.added.insert(new);
                new += 1;
            }
            Some(b' ') | None => {
                old += 1;
                new += 1;
            }
            // `\ No newline at end of file`
            Some(b'\\') => {}
            // The next file's header.
            _ => in_hunk = false,
        }
    }
    lines
}

pub fn ranges(lines: impl IntoIterator<Item = u32>) -> Vec<LineRange> {
    let mut out: Vec<LineRange> = Vec::new();
    for line in lines {
        match out.last_mut() {
            Some(range) if range.end + 1 == line => range.end = line,
            _ => out.push(LineRange {
                start: line,
                end: line,
            }),
        }
    }
    out
}

fn base_path(file: &WorktreeChange) -> &str {
    file.old_path.as_deref().unwrap_or(&file.path)
}

/// The shown (merge base → worktree) lines the PR head lacks: additions the
/// PR head → worktree comparison adds, and removals the merge base → PR head
/// comparison does not make.
pub fn local_lines(
    shown: &WorktreeChanges,
    published: &WorktreeChanges,
    local: &WorktreeChanges,
) -> Vec<LocalLines> {
    let pr_deleted: BTreeMap<&str, BTreeSet<u32>> = published
        .files
        .iter()
        .map(|file| (base_path(file), patch_lines(&file.patch).deleted))
        .collect();
    let local_added: BTreeMap<&str, BTreeSet<u32>> = local
        .files
        .iter()
        .map(|file| (file.path.as_str(), patch_lines(&file.patch).added))
        .collect();
    let none = BTreeSet::new();
    shown
        .files
        .iter()
        .filter_map(|file| {
            let lines = patch_lines(&file.patch);
            let added = local_added.get(file.path.as_str()).unwrap_or(&none);
            let deleted = pr_deleted.get(base_path(file)).unwrap_or(&none);
            let entry = LocalLines {
                path: file.path.clone(),
                additions: ranges(lines.added.intersection(added).copied()),
                deletions: ranges(lines.deleted.difference(deleted).copied()),
            };
            (!entry.additions.is_empty() || !entry.deletions.is_empty()).then_some(entry)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_lines_follow_hunk_numbering() {
        let patch = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2,3 +2,3 @@ fn x\n a\n-b\n+B\n c\n@@ -10 +10,2 @@\n-z\n\\ No newline at end of file\n+y\n+z\n";
        let lines = patch_lines(patch);
        assert_eq!(lines.deleted, BTreeSet::from([3, 10]));
        assert_eq!(lines.added, BTreeSet::from([3, 10, 11]));
    }

    #[test]
    fn ranges_join_consecutive_lines() {
        assert_eq!(
            ranges([1, 2, 3, 7, 9, 10]),
            vec![
                LineRange { start: 1, end: 3 },
                LineRange { start: 7, end: 7 },
                LineRange { start: 9, end: 10 },
            ]
        );
    }
}
