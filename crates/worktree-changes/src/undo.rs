//! Taking back one edit of a branch's files, and nothing else.
//!
//! The edit is what differs between two captures. Only its own lines are put
//! back, wherever they are now: what changed since around them stays. When
//! those very lines changed since, nothing is written.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::ops::Range;
use std::path::{Component, Path};

use crate::capture::Capture;
use crate::git::{self, GitError};

/// Why an edit is not taken back: the file in the way, and what is with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub path: String,
    pub reason: Reason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The lines the edit changed are not as it left them.
    Changed,
    /// It is too large to be kept in a capture.
    TooLarge,
    /// It is not on disk as Git keeps it, or not a file of the branch.
    Unlike,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { path, reason } = self;
        match reason {
            Reason::Changed => write!(formatter, "{path} was changed again in the same place"),
            Reason::TooLarge => write!(formatter, "{path} is too large to be put back"),
            Reason::Unlike => write!(formatter, "{path} cannot be put back as it was"),
        }
    }
}

/// A file as a capture or the disk has it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct File {
    mode: u32,
    bytes: Vec<u8>,
}

impl File {
    /// Whether its lines can be told apart from its other content.
    fn has_lines(&self) -> bool {
        self.mode != git::SYMLINK_MODE && !self.bytes.contains(&0)
    }
}

/// What to do with a file on disk: `None` removes it.
type Plan = BTreeMap<String, Option<File>>;

/// Put back what the edit from `before` to `after` changed in `worktree`.
/// The files it was taken back in; refused, no file was touched.
pub fn undo(
    worktree: &Path,
    before: &Capture,
    after: &Capture,
) -> Result<Result<Vec<String>, Refusal>, GitError> {
    let repo = git::repository(worktree)?;
    if let Some(path) = omitted_since(before, after) {
        return Ok(Err(Refusal {
            path,
            reason: Reason::TooLarge,
        }));
    }

    let mut now = Plan::new();
    let mut then = Plan::new();
    for path in git::changed_between_in(&repo, Some(before.tip()), after.tip())? {
        let refused = |reason| {
            Ok(Err(Refusal {
                path: path.clone(),
                reason,
            }))
        };
        let current = match on_disk(&repo, worktree, &path)? {
            Ok(current) => current,
            Err(reason) => return refused(reason),
        };
        let (old, new) = (
            captured(&repo, before.tip(), &path)?,
            captured(&repo, after.tip(), &path)?,
        );
        if current == old {
            continue;
        }
        let Some(wanted) = taken_back(old, new, current.clone())? else {
            return refused(Reason::Changed);
        };
        then.insert(path.clone(), wanted);
        now.insert(path, current);
    }

    if let Err(error) = put(worktree, &then) {
        // Best effort: whatever stopped it may stop this too.
        let _ = put(worktree, &now);
        return Err(GitError::Failed(error.to_string()));
    }

    Ok(Ok(then.into_keys().collect()))
}

/// A file that became too large to capture, or stopped being, or grew.
fn omitted_since(before: &Capture, after: &Capture) -> Option<String> {
    let only_in = |these: &Capture, those: &Capture| {
        these
            .omitted
            .iter()
            .find(|file| !those.omitted.contains(file))
            .map(|file| file.path.clone())
    };

    only_in(after, before).or_else(|| only_in(before, after))
}

fn captured(repo: &git2::Repository, commit: &str, path: &str) -> Result<Option<File>, GitError> {
    let tree = repo.find_commit(git2::Oid::from_str(commit)?)?.tree()?;
    let entry = match tree.get_path(Path::new(path)) {
        Ok(entry) => entry,
        Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    // A directory there now was no file then.
    let Ok(blob) = repo.find_blob(entry.id()) else {
        return Ok(None);
    };

    Ok(Some(File {
        mode: u32::try_from(entry.filemode()).unwrap_or_default(),
        bytes: blob.content().to_vec(),
    }))
}

/// The file as it is, unless that is not what a capture of it would hold.
fn on_disk(
    repo: &git2::Repository,
    worktree: &Path,
    path: &str,
) -> Result<Result<Option<File>, Reason>, GitError> {
    if !stays_inside(worktree, path) {
        return Ok(Err(Reason::Unlike));
    }
    let full = worktree.join(path);
    let failed = |error: std::io::Error| GitError::Failed(error.to_string());
    let metadata = match fs::symlink_metadata(&full) {
        Ok(metadata) => metadata,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(Ok(None));
        }
        Err(error) => return Err(failed(error)),
    };
    if metadata.is_dir() {
        return Ok(Ok(None));
    }
    if metadata.file_type().is_symlink() {
        let target = fs::read_link(&full).map_err(failed)?;
        return Ok(Ok(Some(File {
            mode: git::SYMLINK_MODE,
            bytes: target.into_os_string().into_encoded_bytes(),
        })));
    }

    let file = File {
        mode: git::file_mode(&metadata),
        bytes: fs::read(&full).map_err(failed)?,
    };
    // Git may keep other line endings than the disk has.
    let kept = repo.blob_path(&full)?;
    if kept != git2::Oid::hash_object(git2::ObjectType::Blob, &file.bytes)? {
        return Ok(Err(Reason::Unlike));
    }

    Ok(Ok(Some(file)))
}

/// Whether `path` is in `worktree` without going through a link.
fn stays_inside(worktree: &Path, path: &str) -> bool {
    let path = Path::new(path);
    let plain = path
        .components()
        .all(|part| matches!(part, Component::Normal(name) if !name.eq_ignore_ascii_case(".git")));

    plain
        && path
            .ancestors()
            .skip(1)
            .filter(|parent| !parent.as_os_str().is_empty())
            .all(|parent| {
                fs::symlink_metadata(worktree.join(parent))
                    .map_or(true, |parent| !parent.file_type().is_symlink())
            })
}

/// `now` without what the edit from `old` to `new` did to the file; `None`
/// when that is not as the edit left it.
#[allow(clippy::option_option)]
fn taken_back(
    old: Option<File>,
    new: Option<File>,
    now: Option<File>,
) -> Result<Option<Option<File>>, GitError> {
    if now == new {
        return Ok(Some(old));
    }
    let (Some(old), Some(new), Some(now)) = (old, new, now) else {
        return Ok(None);
    };
    if ![&old, &new, &now].into_iter().all(File::has_lines) {
        return Ok(None);
    }
    let mode = match (old.mode == new.mode, now.mode == new.mode) {
        (true, _) => now.mode,
        (false, true) => old.mode,
        (false, false) => return Ok(None),
    };
    let bytes = lines_taken_back(&old.bytes, &new.bytes, &now.bytes)?;

    Ok(bytes.map(|bytes| Some(File { mode, bytes })))
}

fn lines(text: &[u8]) -> Vec<&[u8]> {
    text.split_inclusive(|byte| *byte == b'\n').collect()
}

/// Lines of one text, and those of another in their place.
type Hunk = (Range<usize>, Range<usize>);

fn hunks(old: &[u8], new: &[u8]) -> Result<Vec<Hunk>, GitError> {
    // A hunk without lines on a side names the line before it, from 1.
    let range = |start: u32, count: u32| {
        let start = (start as usize).saturating_sub(usize::from(count > 0));
        start..start + count as usize
    };
    let mut options = git2::DiffOptions::new();
    options.context_lines(0).interhunk_lines(0).force_text(true);
    let patch = git2::Patch::from_buffers(old, None, new, None, Some(&mut options))?;

    (0..patch.num_hunks())
        .map(|index| {
            let (hunk, _) = patch.hunk(index)?;
            Ok((
                range(hunk.old_start(), hunk.old_lines()),
                range(hunk.new_start(), hunk.new_lines()),
            ))
        })
        .collect()
}

/// Whether a later change of `later` leaves the lines `edited` as they were.
/// One beside them does; two that are both only a place between lines do not:
/// which came first is not known.
fn apart(edited: &Range<usize>, later: &Range<usize>) -> bool {
    let same_place = edited.is_empty() && later.is_empty() && edited.start == later.start;

    !same_place && (later.end <= edited.start || edited.end <= later.start)
}

/// `now` with the lines that differ from `old` to `new` as `old` has them;
/// `None` when any of those changed from `new` to `now`.
fn lines_taken_back(old: &[u8], new: &[u8], now: &[u8]) -> Result<Option<Vec<u8>>, GitError> {
    let (edits, since) = (hunks(old, new)?, hunks(new, now)?);
    let (old, now) = (lines(old), lines(now));
    let mut back = Vec::new();
    let mut kept = 0;

    for (was, edited) in edits {
        if since.iter().any(|(later, _)| !apart(&edited, later)) {
            return Ok(None);
        }
        // Everything later that lies before it moved it by this much.
        let (gone, come) = since
            .iter()
            .filter(|(later, _)| later.end <= edited.start)
            .fold((0, 0), |(gone, come), (later, put)| {
                (gone + later.len(), come + put.len())
            });
        let start = edited.start + come - gone;
        back.extend(&now[kept..start]);
        back.extend(&old[was]);
        kept = start + edited.len();
    }
    back.extend(&now[kept..]);

    // A last line that lost its end since would run into the one after it.
    let whole = back
        .iter()
        .rev()
        .skip(1)
        .all(|line: &&[u8]| line.ends_with(b"\n"));

    Ok(whole.then(|| back.concat()))
}

/// Make the files in `plan` what it says.
fn put(worktree: &Path, plan: &Plan) -> std::io::Result<()> {
    // Removals first: a file may have become a directory of files.
    for path in plan
        .iter()
        .filter(|(_, file)| file.is_none())
        .map(|(p, _)| p)
    {
        let full = worktree.join(path);
        match fs::remove_file(&full) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        // Git knows no empty directories, so neither did the capture.
        for parent in Path::new(path).ancestors().skip(1) {
            if parent.as_os_str().is_empty() || fs::remove_dir(worktree.join(parent)).is_err() {
                break;
            }
        }
    }
    for (path, file) in plan {
        if let Some(file) = file {
            write(&worktree.join(path), file)?;
        }
    }

    Ok(())
}

/// Write beside `path` and rename over it, so that nobody reads half a file.
fn write(path: &Path, file: &File) -> std::io::Result<()> {
    let directory = path.parent().unwrap_or(path);
    fs::create_dir_all(directory)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let beside = directory.join(format!(".{name}.vtb-undo-{}", std::process::id()));
    let _ = fs::remove_file(&beside);

    let written = write_new(&beside, path, file).and_then(|()| fs::rename(&beside, path));
    if written.is_err() {
        let _ = fs::remove_file(&beside);
    }
    written
}

#[cfg(unix)]
fn write_new(beside: &Path, path: &Path, file: &File) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;

    if file.mode == git::SYMLINK_MODE {
        return std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(&file.bytes), beside);
    }
    fs::write(beside, &file.bytes)?;
    let new = fs::metadata(beside)?.permissions().mode();
    let mode = match fs::symlink_metadata(path) {
        Ok(there) if there.is_file() => there.permissions().mode(),
        _ => new,
    };
    let mode = match file.mode {
        // Whoever may read it may run it.
        git::EXECUTABLE_MODE => mode | (mode & 0o444) >> 2,
        _ => mode & !0o111,
    };

    fs::set_permissions(beside, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn write_new(beside: &Path, _: &Path, file: &File) -> std::io::Result<()> {
    fs::write(beside, &file.bytes)
}

#[cfg(test)]
mod tests;
