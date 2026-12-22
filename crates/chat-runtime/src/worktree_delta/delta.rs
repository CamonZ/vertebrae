//! A worktree's change between two recorder checkpoints, sized for one
//! chat annotation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use vertebrae_worktree_changes::git::{self, GitError, Limits, Side, Snapshot};
use vertebrae_worktree_changes::patch::{compare, FileEntry};

/// The change between two checkpoints of one worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Delta {
    pub(crate) base_head: Option<String>,
    pub(crate) head_changed: bool,
    pub(crate) patch: String,
    pub(crate) files: Vec<FileEntry>,
    pub(crate) review_post_images: BTreeMap<String, String>,
}

fn review_post_images(
    files: &[FileEntry],
    after: &BTreeMap<String, Side>,
    mut remaining: usize,
) -> BTreeMap<String, String> {
    let mut images = BTreeMap::new();
    for file in files.iter().filter(|file| file.marker.is_none()) {
        let Some(Side::Content { bytes, .. }) = after.get(&file.path) else {
            continue;
        };
        let Ok(text) = std::str::from_utf8(bytes) else {
            continue;
        };
        let cost = serde_json::to_vec(&(&file.path, text)).map_or(usize::MAX, |bytes| bytes.len());
        if cost <= remaining {
            remaining -= cost;
            images.insert(file.path.clone(), text.into());
        }
    }
    images
}

/// Resolve clean paths from immutable commit objects, dirty paths from the
/// checkpoint cache. In particular a reverted/deleted path is never reread.
fn sides(
    worktree: &Path,
    snapshot: &Snapshot,
    paths: &BTreeSet<String>,
    limits: &Limits,
) -> Result<BTreeMap<String, Side>, GitError> {
    let clean = paths
        .iter()
        .filter(|path| !snapshot.files.contains_key(*path))
        .map(|path| (path.clone(), git::DEFAULT_MODE))
        .collect::<Vec<_>>();

    let mut result = match &snapshot.head {
        Some(head) => git::commit_sides(worktree, head, &clean, limits)?,
        None => BTreeMap::new(),
    };

    result.extend(
        snapshot
            .files
            .iter()
            .filter(|(path, _)| paths.contains(*path))
            .map(|(path, side)| (path.clone(), side.clone())),
    );

    for path in paths {
        result.entry(path.clone()).or_insert_with(|| {
            if snapshot.dirty.contains(path) {
                snapshot
                    .files
                    .get(path)
                    .cloned()
                    .unwrap_or(Side::Unreadable)
            } else {
                Side::Absent
            }
        });
    }

    Ok(result)
}

pub(crate) fn compute(
    worktree: &Path,
    start: &Snapshot,
    end: &Snapshot,
    limits: &Limits,
) -> Result<Delta, GitError> {
    let head_changed = start.head != end.head;
    let mut paths: BTreeSet<_> = start
        .dirty
        .iter()
        .chain(end.dirty.iter())
        .cloned()
        .collect();

    if let Some(to) = &end.head {
        if head_changed {
            paths.extend(git::changed_between(worktree, start.head.as_deref(), to)?);
        }
    }

    if paths.len() > limits.status_entries {
        return Err(GitError::TooManyEntries(paths.len()));
    }

    let before = sides(worktree, start, &paths, limits)?;
    let after = sides(worktree, end, &paths, limits)?;
    let rendered = compare(&before, &after, limits)?;
    let patch = rendered
        .iter()
        .map(|(_, text)| text.as_str())
        .collect::<String>();
    let files = rendered
        .into_iter()
        .map(|(file, _)| file)
        .collect::<Vec<_>>();
    // Leave room for the patch, its file inventory and the annotation envelope.
    let occupied = serde_json::to_vec(&(&patch, &files)).map_or(usize::MAX, |bytes| bytes.len());
    let remaining = super::super::annotations::MAX_ANNOTATION_LINE_BYTES
        .saturating_sub(occupied)
        .saturating_sub(4096);
    let review_post_images = review_post_images(&files, &after, remaining);

    Ok(Delta {
        base_head: start.head.clone(),
        head_changed,
        patch,
        files,
        review_post_images,
    })
}
