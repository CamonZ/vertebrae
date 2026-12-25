//! Library-rendered patches between captured observations, never mutable files.

use crate::git::{self, GitError, Limits, MarkerReason, Side};

use serde::Serialize;

use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
}

impl FileStatus {
    /// The status as serialized, and as the GUI's walk reads it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Modified => "modified",
            Self::Deleted => "deleted",
            Self::Renamed => "renamed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize, specta::Type)]
pub struct FileMarker {
    pub reason: MarkerReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize, specta::Type)]
pub struct FileEntry {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub status: FileStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker: Option<FileMarker>,
}

fn marker(side: &Side) -> Option<MarkerReason> {
    match side {
        Side::Unreadable => Some(MarkerReason::Unreadable),
        Side::Opaque { reason, .. } => Some(*reason),
        Side::Absent | Side::Content { .. } => None,
    }
}

/// A private, memory-only libgit2 repository. Its ODB has only a mempack
/// backend, no path or disk backend. Neither blobs nor trees can reach the
/// user's object store, refs, index or worktree. Dropping it frees everything.
pub fn memory_repository() -> Result<git2::Repository, GitError> {
    let odb = git2::Odb::new()?;
    {
        let _memory = odb.add_new_mempack_backend(1000)?;
    }

    Ok(git2::Repository::from_odb(odb)?)
}

fn tree<'repo>(
    repo: &'repo git2::Repository,
    sides: &BTreeMap<String, Side>,
) -> Result<git2::Tree<'repo>, GitError> {
    let mut index = git2::Index::new()?;

    for (path, side) in sides {
        if let Side::Content { mode, bytes } = side {
            index.add(&git2::IndexEntry {
                ctime: git2::IndexTime::new(0, 0),
                mtime: git2::IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: *mode,
                uid: 0,
                gid: 0,
                file_size: bytes.len() as u32,
                id: repo.blob(bytes)?,
                flags: 0,
                flags_extended: 0,
                path: path.as_bytes().to_vec(),
            })?;
        }
    }

    Ok(repo.find_tree(index.write_tree_to(repo)?)?)
}

/// Raw line/binary statistics from the rendered `git2::Patch`, valid when
/// neither side carries a `.gitattributes` `diff` override or a typechange.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PatchStats {
    pub(crate) additions: usize,
    pub(crate) deletions: usize,
    pub(crate) binary: bool,
}

/// Shared recorder/Changes renderer. Libgit2 owns rename matching, modes,
/// symlinks, path quoting, binary classification and patch/hunk formatting.
pub fn compare(
    before: &BTreeMap<String, Side>,
    after: &BTreeMap<String, Side>,
    limits: &Limits,
) -> Result<Vec<(FileEntry, String)>, GitError> {
    Ok(compare_with_stats(before, after, limits)?
        .into_iter()
        .map(|(entry, patch, _)| (entry, patch))
        .collect())
}

pub(crate) fn compare_with_stats(
    before: &BTreeMap<String, Side>,
    after: &BTreeMap<String, Side>,
    limits: &Limits,
) -> Result<Vec<(FileEntry, String, Option<PatchStats>)>, GitError> {
    let repo = memory_repository()?;
    let (old, new, mut markers) = partition_sides(before, after);

    let old_tree = tree(&repo, &old)?;
    let new_tree = tree(&repo, &new)?;
    let mut options = git2::DiffOptions::new();
    options
        .context_lines(3)
        .include_typechange(true)
        .update_index(false);
    let mut diff = repo.diff_tree_to_tree(Some(&old_tree), Some(&new_tree), Some(&mut options))?;

    let mut find = git2::DiffFindOptions::new();
    find.renames(true).rename_threshold(50).rename_limit(50);
    diff.find_similar(Some(&mut find))?;

    let mut result = Vec::new();
    let mut remaining = limits.patch_bytes;

    for i in 0..diff.deltas().len() {
        let mut patch = git2::Patch::from_diff(&diff, i)?
            .ok_or_else(|| GitError::Failed("missing patch".into()))?;
        let rendered = render_patch(&mut patch, (&old, &new), limits, &mut remaining)?;
        if rendered.0.marker.is_some() {
            markers.push(rendered);
        } else {
            result.push(rendered);
        }
    }

    markers.sort_by(|(a, _, _), (b, _, _)| a.path.cmp(&b.path));
    result.extend(markers);

    Ok(result)
}

type SideMap = BTreeMap<String, Side>;
type RenderedEntries = Vec<(FileEntry, String, Option<PatchStats>)>;

fn partition_sides(before: &SideMap, after: &SideMap) -> (SideMap, SideMap, RenderedEntries) {
    let mut old = BTreeMap::new();
    let mut new = BTreeMap::new();
    let mut markers = Vec::new();
    let paths: BTreeSet<_> = before.keys().chain(after.keys()).collect();

    for path in paths {
        let a = before.get(path).unwrap_or(&Side::Absent);
        let b = after.get(path).unwrap_or(&Side::Absent);
        if a.same_as(b) {
            continue;
        }

        if let Some(reason) = marker(a).or_else(|| marker(b)) {
            let status = if matches!(a, Side::Absent) {
                FileStatus::Added
            } else if matches!(b, Side::Absent) {
                FileStatus::Deleted
            } else {
                FileStatus::Modified
            };
            markers.push((
                FileEntry {
                    path: path.clone(),
                    old_path: None,
                    status,
                    marker: Some(FileMarker { reason }),
                },
                String::new(),
                None,
            ));
        } else {
            old.insert(path.clone(), a.clone());
            new.insert(path.clone(), b.clone());
        }
    }

    (old, new, markers)
}

fn delta_status(status: git2::Delta) -> FileStatus {
    match status {
        git2::Delta::Added => FileStatus::Added,
        git2::Delta::Deleted => FileStatus::Deleted,
        git2::Delta::Renamed => FileStatus::Renamed,
        git2::Delta::Unmodified
        | git2::Delta::Modified
        | git2::Delta::Copied
        | git2::Delta::Ignored
        | git2::Delta::Untracked
        | git2::Delta::Typechange
        | git2::Delta::Unreadable
        | git2::Delta::Conflicted => FileStatus::Modified,
    }
}

fn patch_stats(patch: &git2::Patch<'_>, is_binary: bool) -> Result<Option<PatchStats>, GitError> {
    if patch.delta().status() == git2::Delta::Typechange {
        return Ok(None);
    }
    if is_binary {
        return Ok(Some(PatchStats {
            additions: 0,
            deletions: 0,
            binary: true,
        }));
    }
    let (_, additions, deletions) = patch.line_stats()?;
    Ok(Some(PatchStats {
        additions,
        deletions,
        binary: false,
    }))
}

fn render_patch(
    patch: &mut git2::Patch<'_>,
    (old, new): (&BTreeMap<String, Side>, &BTreeMap<String, Side>),
    limits: &Limits,
    remaining: &mut usize,
) -> Result<(FileEntry, String, Option<PatchStats>), GitError> {
    let delta = patch.delta();
    let path_bytes = if delta.status() == git2::Delta::Deleted {
        delta.old_file().path_bytes()
    } else {
        delta.new_file().path_bytes()
    };
    let path =
        git::utf8_path(path_bytes.ok_or_else(|| GitError::Malformed("missing diff path".into()))?)?;
    let old_path = if delta.status() == git2::Delta::Renamed {
        Some(git::utf8_path(
            delta.old_file().path_bytes().unwrap_or_default(),
        )?)
    } else {
        None
    };

    let invalid_text = [old.get(old_path.as_ref().unwrap_or(&path)), new.get(&path)]
        .into_iter()
        .flatten()
        .any(|side| {
            matches!(side, Side::Content { bytes, .. } if std::str::from_utf8(bytes).is_err())
        });

    let is_binary = delta.old_file().is_binary() || delta.new_file().is_binary();
    let stats = patch_stats(patch, is_binary)?;

    let mut entry = FileEntry {
        path,
        old_path,
        status: delta_status(delta.status()),
        marker: None,
    };

    if is_binary || invalid_text {
        entry.marker = Some(FileMarker {
            reason: MarkerReason::Binary,
        });
        return Ok((entry, String::new(), stats));
    }

    let buffer = patch.to_buf()?;
    let file_limit = limits.file_patch_bytes.unwrap_or(*remaining);
    if buffer.len() > (*remaining).min(file_limit) {
        let reason = if limits
            .file_patch_bytes
            .is_some_and(|limit| limit <= *remaining)
        {
            MarkerReason::TooLarge
        } else {
            MarkerReason::PatchLimit
        };
        entry.marker = Some(FileMarker { reason });
        return Ok((entry, String::new(), stats));
    }

    let text = String::from_utf8(buffer.to_vec())
        .map_err(|_| GitError::Malformed("non-UTF-8 patch".into()))?;
    *remaining -= text.len();
    Ok((entry, text, stats))
}
