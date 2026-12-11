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

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn marker(side: &Side) -> Option<MarkerReason> {
    match side {
        Side::Unreadable => Some(MarkerReason::Unreadable),
        Side::Opaque { reason, .. } => Some(*reason),
        _ => None,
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

/// Shared recorder/Changes renderer. Libgit2 owns rename matching, modes,
/// symlinks, path quoting, binary classification and patch/hunk formatting.
#[expect(
    clippy::too_many_lines,
    clippy::wildcard_enum_match_arm,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub fn compare(
    before: &BTreeMap<String, Side>,
    after: &BTreeMap<String, Side>,
    limits: &Limits,
) -> Result<Vec<(FileEntry, String)>, GitError> {
    let repo = memory_repository()?;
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
            markers.push((
                FileEntry {
                    path: path.clone(),
                    old_path: None,
                    status: if matches!(a, Side::Absent) {
                        FileStatus::Added
                    } else if matches!(b, Side::Absent) {
                        FileStatus::Deleted
                    } else {
                        FileStatus::Modified
                    },
                    marker: Some(FileMarker { reason }),
                },
                String::new(),
            ));
        } else {
            old.insert(path.clone(), a.clone());
            new.insert(path.clone(), b.clone());
        }
    }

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
        let delta = patch.delta();
        let deleted = delta.status() == git2::Delta::Deleted;
        let renamed = delta.status() == git2::Delta::Renamed;

        let path = git::utf8_path(
            if deleted {
                delta.old_file().path_bytes()
            } else {
                delta.new_file().path_bytes()
            }
            .ok_or_else(|| GitError::Malformed("missing diff path".into()))?,
        )?;
        let old_path = if renamed {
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

        let mut entry = FileEntry {
            path,
            old_path,
            status: match delta.status() {
                git2::Delta::Added => FileStatus::Added,
                git2::Delta::Deleted => FileStatus::Deleted,
                git2::Delta::Renamed => FileStatus::Renamed,
                _ => FileStatus::Modified,
            },
            marker: None,
        };

        if delta.old_file().is_binary() || delta.new_file().is_binary() || invalid_text {
            entry.marker = Some(FileMarker {
                reason: MarkerReason::Binary,
            });
            markers.push((entry, String::new()));
            continue;
        }

        let buffer = patch.to_buf()?;
        let file_limit = limits.file_patch_bytes.unwrap_or(remaining);
        if buffer.len() > remaining.min(file_limit) {
            entry.marker = Some(FileMarker {
                reason: if limits
                    .file_patch_bytes
                    .is_some_and(|limit| limit <= remaining)
                {
                    MarkerReason::TooLarge
                } else {
                    MarkerReason::PatchLimit
                },
            });
            markers.push((entry, String::new()));
        } else {
            let text = String::from_utf8(buffer.to_vec())
                .map_err(|_| GitError::Malformed("non-UTF-8 patch".into()))?;
            remaining -= text.len();
            result.push((entry, text));
        }
    }

    markers.sort_by(|(a, _), (b, _)| a.path.cmp(&b.path));
    result.extend(markers);

    Ok(result)
}
