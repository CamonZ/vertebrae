//! The branches a review can start from: what they are, how much each
//! changes, and when the remotes were last asked. Writes nothing but the
//! note of a fetch.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::checkouts::Checkouts;
use crate::comparison::{load_comparison, ComparisonEndpoint, ComparisonRequest};
use crate::git::{self, GitError, Limits};
use crate::merged;
use crate::walk;

/// Its modification time is when every remote was last fetched for reviews.
/// `FETCH_HEAD` cannot tell: git empties it when a fetch fails.
const FETCH_NOTE: &str = "vertebrae-fetched";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    /// The remote it is on; `None` for a local branch.
    pub remote: Option<String>,
    /// When its last commit was made, in seconds since the epoch.
    pub committed: i64,
}

/// Each branch once: one that is local is not listed again for a remote.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Branches {
    pub local: Vec<Branch>,
    pub remote: Vec<Branch>,
    pub remotes: Vec<String>,
}

/// The repository's branches, last committed to first.
pub fn branches(root: &Path) -> Result<Branches, GitError> {
    let repo = git::repository(root)?;
    let remotes = remote_names(&repo)?;
    let mut found = Branches::default();

    for reference in repo.references()? {
        // A ref that cannot be read, or has no commit, cannot be reviewed.
        let Ok(reference) = reference else { continue };
        let Ok(name) = git::utf8_path(reference.name_bytes()) else {
            continue;
        };
        // `refs/remotes/origin/HEAD` only names another branch.
        if reference.kind() == Some(git2::ReferenceType::Symbolic) {
            continue;
        }
        let Some((remote, name)) = branch_name(&name, &remotes) else {
            continue;
        };
        let Ok(commit) = reference.peel_to_commit() else {
            continue;
        };
        let list = match remote {
            Some(_) => &mut found.remote,
            None => &mut found.local,
        };
        list.push(Branch {
            name,
            remote,
            committed: commit.time().seconds(),
        });
    }

    let local: HashSet<&str> = found.local.iter().map(|own| own.name.as_str()).collect();
    found
        .remote
        .retain(|branch| !local.contains(branch.name.as_str()));
    for list in [&mut found.local, &mut found.remote] {
        list.sort_by(|a, b| {
            (b.committed, &a.name, &a.remote).cmp(&(a.committed, &b.name, &b.remote))
        });
    }
    found.remotes = remotes;

    Ok(found)
}

/// The names of the repository's remotes, without reading any branch.
pub fn remotes(root: &Path) -> Result<Vec<String>, GitError> {
    remote_names(&git::repository(root)?)
}

fn remote_names(repo: &git2::Repository) -> Result<Vec<String>, GitError> {
    Ok(repo
        .remotes()?
        .iter()
        .flatten()
        .flatten()
        .map(str::to_owned)
        .collect())
}

/// The remote, if any, and branch a full ref name stands for.
fn branch_name(reference: &str, remotes: &[String]) -> Option<(Option<String>, String)> {
    if let Some(name) = reference.strip_prefix("refs/heads/") {
        return Some((None, name.to_owned()));
    }
    let rest = reference.strip_prefix("refs/remotes/")?;

    // A remote's name may hold a slash, so the longest that fits is meant.
    remotes
        .iter()
        .filter_map(|remote| {
            let name = rest.strip_prefix(remote.as_str())?.strip_prefix('/')?;
            Some((Some(remote.clone()), name.to_owned()))
        })
        .min_by_key(|(_, name)| name.len())
}

/// How much there is to review on a branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
pub struct BranchSize {
    pub files: u32,
    pub chunks: u32,
    /// Files with uncommitted work, which `files` and `chunks` include.
    pub uncommitted: u32,
}

/// Measure a branch against `base` (a full ref name) as a review of it would.
/// `remote` names where it is when it is not local.
pub fn measure(
    root: &Path,
    branch: &str,
    remote: Option<&str>,
    base: &str,
) -> Result<BranchSize, GitError> {
    let checkouts = match remote {
        Some(_) => Checkouts::default(),
        None => Checkouts::read(root)?,
    };
    // During a rebase the files are not the branch's own.
    let worktree = checkouts
        .of(branch)
        .filter(|checkout| !checkout.rebasing)
        .map(|checkout| checkout.path.as_path());
    let target = match (worktree, remote) {
        (Some(_), _) => ComparisonEndpoint::WorkingTree,
        (None, Some(remote)) => ComparisonEndpoint::Ref(format!("refs/remotes/{remote}/{branch}")),
        (None, None) => ComparisonEndpoint::Ref(format!("refs/heads/{branch}")),
    };

    let compare = |base: &str, target, merge_base| {
        let base = Some(ComparisonEndpoint::Ref(base.to_owned()));
        let request = ComparisonRequest {
            base,
            target,
            merge_base,
        };
        load_comparison(worktree.unwrap_or(root), request)
    };
    let mut changes = compare(base, target, true)?;
    if changes.files.is_empty() {
        let tip = &changes.comparison.target_commit;
        if let Some(merge) = merged::landed(root, tip, base)? {
            let target = ComparisonEndpoint::Ref(merge.head);
            changes = compare(&merge.merge_base, target, false)?;
        }
    }
    let chunks = changes
        .files
        .iter()
        .map(|file| walk::steps(file).len())
        .sum();

    Ok(BranchSize {
        files: count(changes.files.len()),
        chunks: count(chunks),
        uncommitted: worktree.map_or(Ok(0), uncommitted)?,
    })
}

fn uncommitted(worktree: &Path) -> Result<u32, GitError> {
    match git::status(worktree, &Limits::default()) {
        Ok(paths) => Ok(count(paths.len())),
        Err(GitError::TooManyEntries(total)) => Ok(count(total)),
        Err(error) => Err(error),
    }
}

fn count(number: usize) -> u32 {
    u32::try_from(number).unwrap_or(u32::MAX)
}

/// When the remotes' branches were last fetched, here or by the user, as far
/// as anything on disk says.
pub fn last_fetch(root: &Path) -> Result<Option<SystemTime>, GitError> {
    let repo = git::repository(root)?;
    let shared = repo.commondir();
    let known = repo
        .branches(Some(git2::BranchType::Remote))?
        .flatten()
        .count();

    let worktrees = fs::read_dir(shared.join("worktrees"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path());
    let by_user = std::iter::once(shared.to_owned())
        .chain(worktrees)
        .map(|git_dir| git_dir.join("FETCH_HEAD"))
        .filter(|path| fetched_every_branch(path, known));

    Ok(by_user
        .chain([shared.join(FETCH_NOTE)])
        .filter_map(|path| fs::metadata(path).ok()?.modified().ok())
        .max())
}

/// `FETCH_HEAD` has a line for each branch fetched. It is empty after a
/// failed fetch, and has one line after `git fetch origin <branch>`.
fn fetched_every_branch(fetch_head: &PathBuf, known: usize) -> bool {
    let lines = fs::read(fetch_head).map_or(0, |held| {
        held.split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .count()
    });

    lines > 1 || (lines == 1 && known <= 1)
}

/// Note that every remote was fetched just now.
pub fn note_fetch(root: &Path) -> Result<(), GitError> {
    let note = git::repository(root)?.commondir().join(FETCH_NOTE);

    // Writing sets the modification time, also when nothing else changes.
    fs::write(
        note,
        "Vertebrae fetched every remote when this was written.\n",
    )
    .map_err(|error| GitError::Failed(error.to_string()))
}

#[cfg(test)]
mod tests;
