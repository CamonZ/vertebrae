//! Read-only repository observations through libgit2. Filesystem contents are
//! captured once; clean sides are resolved from immutable commit objects.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

pub(crate) const SYMLINK_MODE: u32 = 0o120000;
pub(crate) const EXECUTABLE_MODE: u32 = 0o100755;
const REGULAR_MODE: u32 = 0o100644;

/// Bounds for one session's checkpoints and annotations.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Largest file side kept as content; larger files become markers.
    pub side_bytes: u64,
    /// Dirty paths whose content a checkpoint may cache.
    pub cache_paths: usize,
    /// Total content bytes a checkpoint may cache.
    pub cache_bytes: u64,
    /// Status entries beyond which a segment is skipped.
    pub status_entries: usize,
    /// Largest patch text of one annotation.
    pub patch_bytes: usize,
    /// Optional per-file patch cap used by comparisons.
    pub file_patch_bytes: Option<usize>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            side_bytes: 1024 * 1024,
            cache_paths: 2_000,
            cache_bytes: 64 * 1024 * 1024,
            status_entries: 5_000,
            patch_bytes: 1024 * 1024,
            file_patch_bytes: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitError {
    /// A blocking task panicked or was cancelled.
    Task(String),
    Failed(String),
    TooManyEntries(usize),
    Malformed(String),
}

impl std::fmt::Display for GitError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Task(error) => write!(formatter, "git task failed: {error}"),
            Self::Failed(error) => write!(formatter, "git failed: {error}"),
            Self::TooManyEntries(count) => {
                write!(formatter, "worktree has {count} status entries")
            }
            Self::Malformed(reason) => write!(formatter, "unexpected git output: {reason}"),
        }
    }
}

/// Why a changed file is listed without hunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum MarkerReason {
    Binary,
    TooLarge,
    BaselineUnavailable,
    PatchLimit,
    Unreadable,
}

/// One side of a path: its content when cached, otherwise only its identity.
#[derive(Debug, Clone)]
pub enum Side {
    Absent,
    Content {
        mode: u32,
        bytes: Arc<[u8]>,
    },
    /// Content was not kept. `digest` is absent when it was never read.
    Opaque {
        mode: u32,
        size: u64,
        digest: Option<[u8; 32]>,
        reason: MarkerReason,
    },
    Unreadable,
}

fn content_digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

impl Side {
    fn agrees_with_side(&self, other: &Side) -> bool {
        match (self, other) {
            (Self::Absent | Self::Unreadable, Self::Absent | Self::Unreadable) => true,
            (Self::Content { mode: a, bytes: x }, Self::Content { mode: b, bytes: y }) => {
                a == b && x == y
            }
            (
                Self::Opaque {
                    mode: a,
                    size: x,
                    digest: p,
                    ..
                },
                Self::Opaque {
                    mode: b,
                    size: y,
                    digest: q,
                    ..
                },
            ) => a == b && x == y && p == q,
            (
                Self::Content { mode: a, bytes },
                Self::Opaque {
                    mode: b,
                    size,
                    digest: Some(q),
                    ..
                },
            )
            | (
                Self::Opaque {
                    mode: b,
                    size,
                    digest: Some(q),
                    ..
                },
                Self::Content { mode: a, bytes },
            ) => a == b && bytes.len() as u64 == *size && content_digest(bytes) == *q,
            (
                Self::Content { .. },
                Self::Absent | Self::Unreadable | Self::Opaque { digest: None, .. },
            )
            | (
                Self::Absent | Self::Unreadable | Self::Opaque { digest: None, .. },
                Self::Content { .. },
            )
            | (Self::Opaque { .. }, Self::Absent | Self::Unreadable)
            | (Self::Absent | Self::Unreadable, Self::Opaque { .. }) => false,
        }
    }

    /// Whether both sides certainly hold the same file. Unknown identities
    /// and unreadable files compare as different.
    pub fn same_as(&self, other: &Side) -> bool {
        match (self, other) {
            (Self::Absent, Self::Absent) => true,
            (Self::Content { mode: a, bytes: x }, Self::Content { mode: b, bytes: y }) => {
                a == b && x == y
            }
            (
                Self::Opaque {
                    mode: a,
                    size: x,
                    digest: Some(p),
                    ..
                },
                Self::Opaque {
                    mode: b,
                    size: y,
                    digest: Some(q),
                    ..
                },
            ) => a == b && x == y && p == q,
            (
                Self::Content { mode: a, bytes },
                Self::Opaque {
                    mode: b,
                    size,
                    digest: Some(q),
                    ..
                },
            )
            | (
                Self::Opaque {
                    mode: b,
                    size,
                    digest: Some(q),
                    ..
                },
                Self::Content { mode: a, bytes },
            ) => a == b && bytes.len() as u64 == *size && content_digest(bytes) == *q,
            (Self::Unreadable, _)
            | (_, Self::Unreadable)
            | (Self::Absent, _)
            | (_, Self::Absent)
            | (Self::Opaque { .. }, _)
            | (_, Self::Opaque { .. }) => false,
        }
    }
}

/// HEAD plus every dirty path and its on-disk state when the snapshot ran.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub head: Option<String>,
    pub branch: String,
    pub dirty: BTreeSet<String>,
    pub files: BTreeMap<String, Side>,
}

impl Snapshot {
    /// Whether two snapshots observed the same worktree state; used to settle.
    pub fn agrees_with(&self, other: &Snapshot) -> bool {
        self.branch == other.branch
            && self.head == other.head
            && self.dirty == other.dirty
            && self.files.len() == other.files.len()
            && self
                .files
                .iter()
                .zip(&other.files)
                .all(|((a, x), (b, y))| a == b && x.agrees_with_side(y))
    }
}

impl From<git2::Error> for GitError {
    fn from(error: git2::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

/// Open precisely this worktree, without consulting process GIT_* variables.
/// No index write/refresh API is used. Status explicitly disables index updates.
pub fn repository(worktree: &Path) -> Result<git2::Repository, GitError> {
    let repo = git2::Repository::open(worktree)?;
    let root = repo
        .workdir()
        .ok_or_else(|| GitError::Failed("bare repository".into()))?;

    if root.canonicalize().ok() != worktree.canonicalize().ok() {
        return Err(GitError::Failed("not a worktree root".into()));
    }

    Ok(repo)
}

/// Primary checkout identity comes from Git's common repository, not cwd.
pub fn main_worktree(repo: &git2::Repository) -> Result<Option<PathBuf>, GitError> {
    Ok(git2::Repository::open(repo.commondir())?
        .workdir()
        .map(Path::to_path_buf))
}

/// Registered primary and linked worktrees, shared by Changes and recording target validation.
/// Paths may be stale; each consumer decides whether availability is required.
pub fn worktree_roots(repo: &git2::Repository) -> Result<Vec<PathBuf>, GitError> {
    let mut roots: Vec<_> = main_worktree(repo)?.into_iter().collect();

    for name in repo.worktrees()?.iter() {
        let name = name
            .map_err(|error| GitError::Failed(error.to_string()))?
            .ok_or_else(|| GitError::Malformed("non-UTF-8 worktree name".into()))?;
        roots.push(repo.find_worktree(name)?.path().to_path_buf());

        if roots.len() > 2_000 {
            return Err(GitError::TooManyEntries(roots.len()));
        }
    }

    Ok(roots)
}

/// The canonical root of `path`, which must be a live worktree of `repo`.
/// Refuses removed, pruned and foreign paths rather than using a different repository.
pub fn registered_worktree(repo: &git2::Repository, path: &Path) -> Result<PathBuf, GitError> {
    let canonical = path
        .canonicalize()
        .map_err(|error| GitError::Failed(error.to_string()))?;
    let known = worktree_roots(repo)?
        .into_iter()
        .any(|candidate| candidate.canonicalize().ok().as_ref() == Some(&canonical));

    if !known || !canonical.is_dir() {
        return Err(GitError::Failed("Linked worktree is unavailable".into()));
    }
    Ok(canonical)
}

pub fn head_id(repo: &git2::Repository) -> Result<Option<String>, GitError> {
    match repo.head() {
        Ok(head) => Ok(Some(head.peel_to_commit()?.id().to_string())),
        Err(error) if error.code() == git2::ErrorCode::UnbornBranch => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Whether the commit itself is there, whatever refers to it. Nothing is fetched,
/// also from the remote of a partial clone.
pub fn has_commit(repo: &git2::Repository, id: &str) -> bool {
    git2::Oid::from_str(id).is_ok_and(|id| repo.find_commit(id).is_ok())
}

/// The commit checked out at `directory`, which is a worktree or a directory
/// that is part of that commit, as a project in a monorepo is.
pub fn head_at(directory: &Path) -> Result<Option<String>, GitError> {
    head_id(&repository_at(directory)?)
}

/// The repository of `directory`, which is as [`head_at`] asks.
pub fn repository_at(directory: &Path) -> Result<git2::Repository, GitError> {
    let not_a_root = match repository(directory) {
        Ok(repo) => return Ok(repo),
        Err(error) => error,
    };

    let directory = directory
        .canonicalize()
        .map_err(|error| GitError::Failed(error.to_string()))?;
    let Ok(repo) = git2::Repository::discover(&directory) else {
        return Err(not_a_root);
    };
    let inside = repo
        .workdir()
        .and_then(|root| root.canonicalize().ok())
        .and_then(|root| directory.strip_prefix(root).ok().map(Path::to_path_buf));
    let Some(inside) = inside else {
        return Err(not_a_root);
    };

    let is_part = repo
        .head()?
        .peel_to_tree()?
        .get_path(&inside)
        .is_ok_and(|entry| entry.kind() == Some(git2::ObjectType::Tree));

    if is_part {
        Ok(repo)
    } else {
        Err(not_a_root)
    }
}

pub fn branch(worktree: &Path) -> Result<Option<String>, GitError> {
    branch_in(&repository(worktree)?)
}

pub(crate) fn branch_in(repo: &git2::Repository) -> Result<Option<String>, GitError> {
    let head = repo.find_reference("HEAD")?;

    Ok(head
        .symbolic_target()?
        .and_then(|name| name.strip_prefix("refs/heads/"))
        .map(str::to_owned))
}

/// String annotation paths must round-trip; never replace invalid bytes with
/// U+FFFD and risk attributing a different file.
pub fn utf8_path(path: &[u8]) -> Result<String, GitError> {
    String::from_utf8(path.to_vec())
        .map_err(|_| GitError::Malformed("non-UTF-8 path is unsupported".into()))
}

pub fn status(worktree: &Path, limits: &Limits) -> Result<BTreeSet<String>, GitError> {
    status_in(&repository(worktree)?, limits)
}

pub(crate) fn status_in(
    repo: &git2::Repository,
    limits: &Limits,
) -> Result<BTreeSet<String>, GitError> {
    let mut options = git2::StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .exclude_submodules(true)
        .renames_head_to_index(false)
        .renames_index_to_workdir(false)
        .update_index(false);

    let entries = repo.statuses(Some(&mut options))?;

    if entries.len() > limits.status_entries {
        return Err(GitError::TooManyEntries(entries.len()));
    }

    entries
        .iter()
        .map(|entry| utf8_path(entry.path_bytes()))
        .collect()
}

pub fn changed_between(
    worktree: &Path,
    from: Option<&str>,
    to: &str,
) -> Result<BTreeSet<String>, GitError> {
    changed_between_in(&repository(worktree)?, from, to)
}

pub(crate) fn changed_between_in(
    repo: &git2::Repository,
    from: Option<&str>,
    to: &str,
) -> Result<BTreeSet<String>, GitError> {
    let old = from
        .map(|from| repo.revparse_single(from)?.peel_to_tree())
        .transpose()?;
    let new = repo.revparse_single(to)?.peel_to_tree()?;

    if old.as_ref().is_some_and(|old| old.id() == new.id()) {
        return Ok(BTreeSet::new());
    }

    let mut options = git2::DiffOptions::new();
    options.update_index(false);
    let diff = repo.diff_tree_to_tree(old.as_ref(), Some(&new), Some(&mut options))?;

    let mut paths = BTreeSet::new();

    for delta in diff.deltas() {
        if delta.old_file().mode() == git2::FileMode::Commit
            || delta.new_file().mode() == git2::FileMode::Commit
        {
            continue;
        }
        for file in [delta.old_file(), delta.new_file()] {
            if let Some(path) = file.path_bytes() {
                paths.insert(utf8_path(path)?);
            }
        }
    }

    Ok(paths)
}

/// Running budget for content kept by one checkpoint.
pub struct CacheBudget {
    paths: usize,
    bytes: u64,
}

impl CacheBudget {
    pub fn new(limits: &Limits) -> Self {
        Self {
            paths: limits.cache_paths,
            bytes: limits.cache_bytes,
        }
    }

    fn take(&mut self, size: u64) -> bool {
        if self.paths == 0 || self.bytes < size {
            return false;
        }
        self.paths -= 1;
        self.bytes -= size;
        true
    }
}

/// Read a path from disk. Content is kept when the side cap and the budget
/// allow it; otherwise only size and digest are recorded.
pub fn read_side(worktree: &Path, path: &str, limits: &Limits, budget: &mut CacheBudget) -> Side {
    read_side_with_options(worktree, path, limits, budget, true)
}

/// Read a path from disk for on-demand comparison. Oversized files (`> side_bytes`)
/// skip full-file SHA-256 hashing because commit-side oversized blobs do not carry
/// digests and totals recount oversized files directly.
pub(crate) fn read_side_for_comparison(
    worktree: &Path,
    path: &str,
    limits: &Limits,
    budget: &mut CacheBudget,
) -> Side {
    read_side_with_options(worktree, path, limits, budget, false)
}

fn read_side_with_options(
    worktree: &Path,
    path: &str,
    limits: &Limits,
    budget: &mut CacheBudget,
    hash_oversized: bool,
) -> Side {
    let full = worktree.join(path);
    let metadata = match fs::symlink_metadata(&full) {
        Ok(metadata) => metadata,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Side::Absent;
        }
        Err(_) => return Side::Unreadable,
    };

    if metadata.file_type().is_symlink() {
        let Ok(target) = fs::read_link(&full) else {
            return Side::Unreadable;
        };
        let bytes = target.to_string_lossy().into_owned().into_bytes();
        return keep_or_digest(SYMLINK_MODE, bytes, limits, budget);
    }

    if !metadata.is_file() {
        return Side::Absent;
    }

    let mode = file_mode(&metadata);
    if !hash_oversized && metadata.len() > limits.side_bytes {
        return Side::Opaque {
            mode,
            size: metadata.len(),
            digest: None,
            reason: MarkerReason::TooLarge,
        };
    }

    let Ok(mut file) = File::open(&full) else {
        return Side::Unreadable;
    };

    let mut hasher = Sha256::new();
    let mut size = 0_u64;

    if metadata.len() <= limits.side_bytes {
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        if file
            .by_ref()
            .take(limits.side_bytes + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            return Side::Unreadable;
        }
        if bytes.len() as u64 <= limits.side_bytes {
            return keep_or_digest(mode, bytes, limits, budget);
        }
        if !hash_oversized {
            return Side::Opaque {
                mode,
                size: bytes.len() as u64,
                digest: None,
                reason: MarkerReason::TooLarge,
            };
        }
        hasher.update(&bytes);
        size = bytes.len() as u64;
    }

    hash_remaining(&mut file, mode, hasher, size)
}

fn hash_remaining(file: &mut File, mode: u32, mut hasher: Sha256, mut size: u64) -> Side {
    let mut buffer = vec![0_u8; 64 * 1024];
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);

    loop {
        if std::time::Instant::now() >= deadline {
            return Side::Unreadable;
        }

        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                hasher.update(&buffer[..read]);
                size += read as u64;
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return Side::Unreadable,
        }
    }

    Side::Opaque {
        mode,
        size,
        digest: Some(hasher.finalize().into()),
        reason: MarkerReason::TooLarge,
    }
}

fn keep_or_digest(mode: u32, bytes: Vec<u8>, limits: &Limits, budget: &mut CacheBudget) -> Side {
    let size = bytes.len() as u64;

    if size > limits.side_bytes {
        return Side::Opaque {
            mode,
            size,
            digest: Some(content_digest(&bytes)),
            reason: MarkerReason::TooLarge,
        };
    }

    if budget.take(size) {
        Side::Content {
            mode,
            bytes: bytes.into(),
        }
    } else {
        Side::Opaque {
            mode,
            size,
            digest: Some(content_digest(&bytes)),
            reason: MarkerReason::BaselineUnavailable,
        }
    }
}

#[cfg(unix)]
pub(crate) fn file_mode(metadata: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;

    if metadata.permissions().mode() & 0o111 != 0 {
        EXECUTABLE_MODE
    } else {
        REGULAR_MODE
    }
}

#[cfg(not(unix))]
pub(crate) fn file_mode(_metadata: &fs::Metadata) -> u32 {
    REGULAR_MODE
}

/// Checkpoint the worktree: HEAD, dirty paths and their on-disk state.
pub fn snapshot(
    worktree: &Path,
    limits: &Limits,
    intended_branch: &str,
) -> Result<Snapshot, GitError> {
    let repo = repository(worktree)?;
    snapshot_in(worktree, &repo, limits, intended_branch)
}

fn snapshot_in(
    worktree: &Path,
    repo: &git2::Repository,
    limits: &Limits,
    intended_branch: &str,
) -> Result<Snapshot, GitError> {
    if branch_in(repo)?.as_deref() != Some(intended_branch) {
        return Err(GitError::Failed(
            "worktree is not on the intended branch".into(),
        ));
    }

    let head = head_id(repo)?;
    let dirty = status_in(repo, limits)?;

    let mut budget = CacheBudget::new(limits);
    let files = dirty
        .iter()
        .map(|path| (path.clone(), read_side(worktree, path, limits, &mut budget)))
        .collect();

    if branch_in(repo)?.as_deref() != Some(intended_branch) {
        return Err(GitError::Failed("branch changed during checkpoint".into()));
    }

    Ok(Snapshot {
        head,
        branch: intended_branch.to_owned(),
        dirty,
        files,
    })
}

/// Capture end candidates, including paths which became clean (or were
/// committed) during a tool. Physical end bytes must be observed here, even
/// when attributes make a file compare clean against its commit blob.
pub fn snapshot_since(
    worktree: &Path,
    limits: &Limits,
    intended_branch: &str,
    start: Option<&Snapshot>,
) -> Result<Snapshot, GitError> {
    let repo = repository(worktree)?;
    let mut end = snapshot_in(worktree, &repo, limits, intended_branch)?;

    if let Some(start) = start {
        let mut paths: BTreeSet<_> = start
            .dirty
            .iter()
            .chain(end.dirty.iter())
            .cloned()
            .collect();

        if let Some(to) = &end.head {
            if start.head != end.head {
                paths.extend(changed_between_in(&repo, start.head.as_deref(), to)?);
            }
        }

        if paths.len() > limits.status_entries {
            return Err(GitError::TooManyEntries(paths.len()));
        }

        // Reuse captured dirty sides, accounting for their retained content.
        let mut budget = CacheBudget::new(limits);
        for side in end.files.values() {
            if let Side::Content { bytes, .. } = side {
                budget.take(bytes.len() as u64);
            }
        }

        for path in paths {
            end.files
                .entry(path.clone())
                .or_insert_with(|| read_side(worktree, &path, limits, &mut budget));
        }

        if branch_in(&repo)?.as_deref() != Some(intended_branch) {
            return Err(GitError::Failed(
                "branch changed during end checkpoint".into(),
            ));
        }
    }

    Ok(end)
}

/// Blob contents of `paths` at `commit`. Paths absent from the commit map to
/// `Side::Absent`; blobs over the side cap keep only their size. `modes`
/// supplies the commit's file mode where it is known.
pub fn commit_sides(
    worktree: &Path,
    commit: &str,
    paths: &[(String, u32)],
    limits: &Limits,
) -> Result<BTreeMap<String, Side>, GitError> {
    commit_sides_in(&repository(worktree)?, commit, paths, limits)
}

pub(crate) fn commit_sides_in(
    repo: &git2::Repository,
    commit: &str,
    paths: &[(String, u32)],
    limits: &Limits,
) -> Result<BTreeMap<String, Side>, GitError> {
    let tree = repo.revparse_single(commit)?.peel_to_tree()?;
    if paths.is_empty() {
        return Ok(BTreeMap::new());
    }
    let odb = repo.odb()?;
    let mut sides = BTreeMap::new();
    let mut budget = CacheBudget::new(limits);

    for (path, _) in paths {
        let side = match tree.get_path(Path::new(path)) {
            Ok(entry) => {
                let mode = entry.filemode() as u32;
                let (size, kind) = odb.read_header(entry.id())?;
                if kind != git2::ObjectType::Blob {
                    Side::Unreadable
                } else if size as u64 > limits.side_bytes {
                    Side::Opaque {
                        mode,
                        size: size as u64,
                        digest: None,
                        reason: MarkerReason::TooLarge,
                    }
                } else {
                    keep_or_digest(
                        mode,
                        repo.find_blob(entry.id())?.content().to_vec(),
                        limits,
                        &mut budget,
                    )
                }
            }
            Err(error) if error.code() == git2::ErrorCode::NotFound => Side::Absent,
            Err(error) => return Err(error.into()),
        };
        sides.insert(path.clone(), side);
    }

    Ok(sides)
}

pub const DEFAULT_MODE: u32 = REGULAR_MODE;

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_digest(bytes: &[u8; 32]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn read_side_digests_known_vectors_empty_and_streamed_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let empty_hex = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let abc_hex = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let million_a_hex = "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0";

        fs::write(root.join("empty"), b"").unwrap();
        fs::write(root.join("abc"), b"abc").unwrap();
        fs::write(root.join("million_a"), vec![b'a'; 1_000_000]).unwrap();

        let limits = Limits::default();
        let mut budget = CacheBudget::new(&limits);
        for (path, size, expected) in [("empty", 0, empty_hex), ("abc", 3, abc_hex)] {
            let side = read_side(root, path, &limits, &mut budget);
            let Side::Content { bytes, .. } = &side else {
                panic!("expected in-memory content, got {side:?}");
            };
            assert_eq!(bytes.len(), size);
            assert_eq!(hex_digest(&content_digest(bytes)), expected);
        }

        // Force streaming through `hash_remaining` (64 KiB chunks) by lowering `side_bytes`.
        let small_limits = Limits {
            side_bytes: 1_024,
            ..Limits::default()
        };
        let mut stream_budget = CacheBudget::new(&small_limits);
        let streamed = read_side(root, "million_a", &small_limits, &mut stream_budget);
        let Side::Opaque {
            size,
            digest: Some(streamed_digest),
            reason: MarkerReason::TooLarge,
            ..
        } = &streamed
        else {
            panic!("expected streamed opaque side, got {streamed:?}");
        };
        assert_eq!(*size, 1_000_000);
        assert_eq!(hex_digest(streamed_digest), million_a_hex);

        // Verify streamed `Side::Opaque` matches in-memory `Side::Content` via `same_as`.
        let mut full_budget = CacheBudget::new(&limits);
        let in_memory = read_side(root, "million_a", &limits, &mut full_budget);
        assert!(matches!(in_memory, Side::Content { .. }));
        assert!(streamed.same_as(&in_memory));
        assert!(in_memory.same_as(&streamed));
    }
}
