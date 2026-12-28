//! An immutable capture of a branch: its merge base, its HEAD, and its
//! uncommitted work as a commit no branch points at.
//!
//! Capturing writes objects to the repository's store and nothing else: the
//! index, the files and every existing ref stay as they are. The capture's
//! objects outlive a rebase or `git gc` only while a ref retains them.

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use crate::git::{self, GitError, Limits};

/// Largest uncommitted file copied into the repository's object store.
const FILE_LIMIT: u64 = 16 * 1024 * 1024;
/// Uncommitted paths one capture may hold, as many as a comparison reads.
const PATH_LIMIT: usize = 2_000;
/// Times a capture starts over because the branch moved under it.
const ATTEMPTS: usize = 3;

/// What a branch held at one moment. Two captures are equal exactly when
/// the branch, its base and its files had not moved between them.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
pub struct Capture {
    pub merge_base: String,
    pub head: String,
    /// A commit on `head` holding the uncommitted work, staged and untracked
    /// files included; `None` when there is none.
    pub snapshot: Option<String>,
    /// Uncommitted files `snapshot` does not hold.
    pub omitted: Vec<OmittedFile>,
}

/// An uncommitted file too large to copy, or not readable.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
pub struct OmittedFile {
    pub path: String,
    pub size: u64,
}

impl Capture {
    /// The commit holding every file of the capture.
    pub fn tip(&self) -> &str {
        self.snapshot.as_deref().unwrap_or(&self.head)
    }
}

/// Capture `branch` against `base` (a full ref name). `worktree` is where
/// the branch is checked out; without one it has no uncommitted work and is
/// read from the repository at `root`.
pub fn capture(
    root: &Path,
    worktree: Option<&Path>,
    branch: &str,
    base: &str,
) -> Result<Capture, GitError> {
    let mut outcome = Err(GitError::Failed(format!(
        "{branch} kept moving while it was read"
    )));

    for _ in 0..ATTEMPTS {
        match attempt(root, worktree, branch, base) {
            Ok(Some(capture)) => return Ok(capture),
            Ok(None) => {}
            Err(error) => outcome = Err(error),
        }
    }

    outcome
}

/// `None` when the branch moved meanwhile.
fn attempt(
    root: &Path,
    worktree: Option<&Path>,
    branch: &str,
    base: &str,
) -> Result<Option<Capture>, GitError> {
    let repo = git::repository(worktree.unwrap_or(root))?;
    let head = tip(&repo, branch)?;
    let base = repo.find_reference(base)?.peel_to_commit()?.id();
    let merge_base = repo.merge_base(base, head)?;

    let (snapshot, omitted) = match worktree {
        Some(worktree) => {
            if git::branch_in(&repo)?.as_deref() != Some(branch) {
                return Err(GitError::Failed(format!(
                    "{} is not on {branch}",
                    worktree.display()
                )));
            }
            uncommitted(&repo, worktree, head)?
        }
        None => (None, Vec::new()),
    };

    let still_there = tip(&repo, branch)? == head
        && (worktree.is_none() || git::branch_in(&repo)?.as_deref() == Some(branch));

    Ok(still_there.then(|| Capture {
        merge_base: merge_base.to_string(),
        head: head.to_string(),
        snapshot: snapshot.map(|id| id.to_string()),
        omitted,
    }))
}

fn tip(repo: &git2::Repository, branch: &str) -> Result<git2::Oid, GitError> {
    Ok(repo
        .find_reference(&format!("refs/heads/{branch}"))?
        .peel_to_commit()?
        .id())
}

/// The uncommitted files over `head`'s tree, as a commit. A file both staged
/// and edited since is taken from disk, as a working-tree comparison shows it.
fn uncommitted(
    repo: &git2::Repository,
    worktree: &Path,
    head: git2::Oid,
) -> Result<(Option<git2::Oid>, Vec<OmittedFile>), GitError> {
    let limits = Limits {
        status_entries: PATH_LIMIT,
        ..Limits::default()
    };
    let paths = git::status_in(repo, &limits)?;
    let head = repo.find_commit(head)?;
    let tree = head.tree()?;

    // Never the repository's own index: this one lives in memory.
    let mut index = git2::Index::new()?;
    index.read_tree(&tree)?;
    let omitted = apply(repo, worktree, &paths, &mut index)?;

    let captured = index.write_tree_to(repo)?;
    if captured == tree.id() {
        return Ok((None, omitted));
    }

    // Fixed author and time: the same files on the same HEAD are the same commit.
    let author = git2::Signature::new(
        "Vertebrae",
        "reviews@vertebrae.invalid",
        &git2::Time::new(0, 0),
    )?;
    let snapshot = repo.commit(
        None,
        &author,
        &author,
        "Uncommitted work\n",
        &repo.find_tree(captured)?,
        &[&head],
    )?;

    Ok((Some(snapshot), omitted))
}

fn apply(
    repo: &git2::Repository,
    worktree: &Path,
    paths: &BTreeSet<String>,
    index: &mut git2::Index,
) -> Result<Vec<OmittedFile>, GitError> {
    let mut entries = Vec::new();
    let mut omitted = Vec::new();

    // Deletions first: a file may have become a directory of files.
    for path in paths {
        match read(repo, worktree, path)? {
            OnDisk::Kept(entry) => entries.push(entry),
            OnDisk::Omitted(file) => omitted.push(file),
            OnDisk::Absent => match index.remove(Path::new(path), 0) {
                Ok(()) => {}
                Err(error) if error.code() == git2::ErrorCode::NotFound => {}
                Err(error) => return Err(error.into()),
            },
        }
    }

    for entry in &entries {
        index.add(entry)?;
    }

    Ok(omitted)
}

enum OnDisk {
    Kept(git2::IndexEntry),
    Omitted(OmittedFile),
    /// Nothing there, or a directory (such as a nested repository).
    Absent,
}

fn read(repo: &git2::Repository, worktree: &Path, path: &str) -> Result<OnDisk, GitError> {
    let full = worktree.join(path);
    let omitted = |size| {
        Ok(OnDisk::Omitted(OmittedFile {
            path: path.to_owned(),
            size,
        }))
    };
    let metadata = match fs::symlink_metadata(&full) {
        Ok(metadata) => metadata,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(OnDisk::Absent)
        }
        Err(_) => return omitted(0),
    };

    let (mode, id) = if metadata.file_type().is_symlink() {
        let target = fs::read_link(&full).map_err(|error| GitError::Failed(error.to_string()))?;
        let target = target
            .to_str()
            .ok_or_else(|| GitError::Malformed("non-UTF-8 symlink target".into()))?;
        (git::SYMLINK_MODE, repo.blob(target.as_bytes())?)
    } else if !metadata.is_file() {
        return Ok(OnDisk::Absent);
    } else if metadata.len() > FILE_LIMIT || fs::File::open(&full).is_err() {
        return omitted(metadata.len());
    } else {
        // Through the repository's filters, as `git add` would store it.
        (git::file_mode(&metadata), repo.blob_path(&full)?)
    };

    Ok(OnDisk::Kept(git2::IndexEntry {
        ctime: git2::IndexTime::new(0, 0),
        mtime: git2::IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode,
        uid: 0,
        gid: 0,
        file_size: 0,
        id,
        flags: 0,
        flags_extended: 0,
        path: path.as_bytes().to_vec(),
    }))
}

/// Keep the capture's objects from `git gc` with `reference`.
pub fn retain(root: &Path, reference: &str, capture: &Capture) -> Result<(), GitError> {
    git::repository(root)?.reference(
        reference,
        git2::Oid::from_str(capture.tip())?,
        true,
        "retain a review revision",
    )?;

    Ok(())
}

/// Drop every ref under `namespace` whose last part is not in `keep`.
pub fn release_others(root: &Path, namespace: &str, keep: &[String]) -> Result<(), GitError> {
    let repo = git::repository(root)?;
    let mut released = Vec::new();

    for reference in repo.references_glob(&format!("{namespace}/*"))? {
        let name = git::utf8_path(reference?.name_bytes())?;
        let kept = name
            .rsplit('/')
            .next()
            .is_some_and(|id| keep.iter().any(|kept| kept == id));
        if !kept {
            released.push(name);
        }
    }

    for name in released {
        repo.find_reference(&name)?.delete()?;
    }

    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
