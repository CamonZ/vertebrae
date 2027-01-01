//! Which branch a repository's work is integrated into, and where a checkout
//! stands against it. Reads only; fetching is up to the caller.

use std::path::{Path, PathBuf};

use crate::checkouts::is_branch_name;
use crate::git::{self, GitError};

/// The Git setting that names the branch pull requests go to.
pub const PR_TARGET: &str = "vertebrae.prTarget";

/// What to ask a remote for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    /// The Git directory all worktrees of the repository share.
    pub repository: PathBuf,
    pub remote: String,
    /// The configured branch; without one it is the remote's default branch.
    pub branch: Option<String>,
}

/// The integration branch of the repository checked out at `root`.
pub fn target(root: &Path) -> Result<Target, GitError> {
    let repo = git::repository(root)?;
    let shared = repo.commondir();

    Ok(Target {
        repository: shared.canonicalize().unwrap_or(shared.to_owned()),
        remote: remote(&repo)?,
        branch: configured_branch(&repo)?,
    })
}

/// The URL of the remote the repository at `root` is integrated through. It can
/// hold credentials.
pub fn remote_url(root: &Path) -> Result<String, GitError> {
    let repo = git::repository(root)?;
    let remote = repo.find_remote(&remote(&repo)?)?;

    Ok(remote.url()?.to_owned())
}

fn remote(repo: &git2::Repository) -> Result<String, GitError> {
    let names = repo.remotes()?;
    let remotes: Vec<&str> = names.iter().flatten().flatten().collect();

    match remotes.as_slice() {
        [] => Err(GitError::Failed("the repository has no remote".into())),
        [only] => Ok((*only).to_owned()),
        several if several.contains(&"origin") => Ok("origin".to_owned()),
        _ => Err(GitError::Failed(
            "the repository has several remotes, none named origin".into(),
        )),
    }
}

/// An unusable setting is an error: another branch must not take its place.
fn configured_branch(repo: &git2::Repository) -> Result<Option<String>, GitError> {
    match repo.config()?.snapshot()?.get_str(PR_TARGET) {
        Ok(name) if is_branch_name(name) => Ok(Some(name.to_owned())),
        Ok(name) => Err(GitError::Malformed(format!(
            "{PR_TARGET} is {name:?}, which is no branch name"
        ))),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// How a checkout's commit relates to the tip of the integration branch.
/// Uncommitted work has no part in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    Fresh,
    Ahead { ahead: usize },
    Behind { behind: usize },
    Diverged { ahead: usize, behind: usize },
}

/// The commit checked out at `root`, and how it relates to `tip`.
pub fn relation(root: &Path, tip: &str) -> Result<(String, Relation), GitError> {
    let repo = git::repository(root)?;
    let head =
        git::head_id(&repo)?.ok_or_else(|| GitError::Failed("there is no commit yet".into()))?;
    let relation = relate(
        &repo,
        git2::Oid::from_str(&head)?,
        git2::Oid::from_str(tip)?,
    )?;

    Ok((head, relation))
}

/// How `commit`, which another checkout is at, relates to `tip`. `None` when
/// the repository at `root` does not have it.
pub fn relation_of(root: &Path, commit: &str, tip: &str) -> Result<Option<Relation>, GitError> {
    if !has_commit(root, commit)? {
        return Ok(None);
    }

    let repo = git::repository(root)?;
    relate(
        &repo,
        git2::Oid::from_str(commit)?,
        git2::Oid::from_str(tip)?,
    )
    .map(Some)
}

fn relate(
    repo: &git2::Repository,
    commit: git2::Oid,
    tip: git2::Oid,
) -> Result<Relation, GitError> {
    match repo.graph_ahead_behind(commit, tip)? {
        (0, 0) => Ok(Relation::Fresh),
        (ahead, 0) => Ok(Relation::Ahead { ahead }),
        (0, behind) => Ok(Relation::Behind { behind }),
        // The commits that connect the two may be the ones left out.
        _ if repo.is_shallow() => Err(GitError::Failed("the history here is incomplete".into())),
        (ahead, behind) => Ok(Relation::Diverged { ahead, behind }),
    }
}

/// Whether the commit `id` is in the repository at `root`.
pub fn has_commit(root: &Path, id: &str) -> Result<bool, GitError> {
    let id = git2::Oid::from_str(id)?;

    match git::repository(root)?.find_commit(id) {
        Ok(_) => Ok(true),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests;
