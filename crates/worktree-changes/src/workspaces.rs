//! What a repository records of the workspaces made for tasks.
//!
//! `refs/vertebrae/workspaces/<task>/<branch>` points at the commit the branch
//! was made from. It is written together with the branch, so that a branch
//! without one was made by someone else, and it keeps that commit from being
//! collected.

use std::path::{Path, PathBuf};

use crate::git::{self, GitError};

/// A task's branch, and the commit it was made from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub branch: String,
    pub base: String,
}

pub fn record(root: &Path, task: &str) -> Result<Option<Record>, GitError> {
    let repo = git::repository(root)?;
    let prefix = records_of(task);
    let Some(found) = repo.references_glob(&format!("{prefix}*"))?.next() else {
        return Ok(None);
    };

    let found = found?;
    let name = git::utf8_path(found.name_bytes())?;
    let branch = name.strip_prefix(&prefix).unwrap_or_default().to_owned();
    let base = found.peel_to_commit()?.id().to_string();

    Ok(Some(Record { branch, base }))
}

/// Make the branch and its record. False, changing nothing, when either exists.
pub fn claim(root: &Path, task: &str, record: &Record) -> Result<bool, GitError> {
    let repo = git::repository(root)?;
    let base = git2::Oid::from_str(&record.base)?;
    let names = [record_ref(task, record), branch_ref(record)];

    let mut refs = repo.transaction()?;
    for name in &names {
        refs.lock_ref(name)?;
    }
    for name in &names {
        if target(&repo, name)?.is_some() {
            return Ok(false);
        }
    }

    for name in &names {
        refs.set_target(name, base, None, "workspace: created")?;
    }
    refs.commit()?;

    Ok(true)
}

/// Make the branch of an existing record again, where the record says.
pub fn restore_branch(root: &Path, record: &Record) -> Result<(), GitError> {
    let base = git2::Oid::from_str(&record.base)?;
    git::repository(root)?.reference(&branch_ref(record), base, false, "workspace: restored")?;

    Ok(())
}

/// Delete the branch and its record. False, changing nothing, when the branch
/// is not at `tip` anymore.
pub fn forget(
    root: &Path,
    task: &str,
    record: &Record,
    tip: Option<&str>,
) -> Result<bool, GitError> {
    let repo = git::repository(root)?;
    let (kept, branch) = (record_ref(task, record), branch_ref(record));

    let mut refs = repo.transaction()?;
    refs.lock_ref(&kept)?;
    refs.lock_ref(&branch)?;
    if target(&repo, &branch)?.as_deref() != tip {
        return Ok(false);
    }

    if tip.is_some() {
        refs.remove(&branch)?;
    }
    refs.remove(&kept)?;
    refs.commit()?;

    Ok(true)
}

/// How many commits of `tip` no remote is known to have.
pub fn unpublished(root: &Path, record: &Record, tip: &str) -> Result<usize, GitError> {
    let repo = git::repository(root)?;
    let mut commits = repo.revwalk()?;
    commits.push(git2::Oid::from_str(tip)?)?;
    commits.hide(git2::Oid::from_str(&record.base)?)?;
    commits.hide_glob("refs/remotes/*")?;
    commits.hide_glob("refs/vertebrae/integration/*")?;

    commits.try_fold(0, |count, commit| {
        commit.map(|_| count + 1).map_err(Into::into)
    })
}

/// The registered worktrees that are locked for `reason`.
pub fn locked_for(root: &Path, reason: &str) -> Result<Vec<PathBuf>, GitError> {
    let repo = git::repository(root)?;
    let names = repo.worktrees()?;
    let locked = names
        .iter()
        .flatten()
        .flatten()
        // One that cannot be read was never registered completely.
        .filter_map(|name| repo.find_worktree(name).ok())
        .filter(|worktree| {
            matches!(
                worktree.is_locked(),
                Ok(git2::WorktreeLockStatus::Locked(Some(said))) if said.trim() == reason
            )
        })
        .map(|worktree| worktree.path().to_path_buf())
        .collect();

    Ok(locked)
}

fn target(repo: &git2::Repository, name: &str) -> Result<Option<String>, GitError> {
    match repo.refname_to_id(name) {
        Ok(id) => Ok(Some(id.to_string())),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn records_of(task: &str) -> String {
    format!("refs/vertebrae/workspaces/{task}/")
}

fn record_ref(task: &str, record: &Record) -> String {
    format!("{}{}", records_of(task), record.branch)
}

fn branch_ref(record: &Record) -> String {
    format!("refs/heads/{}", record.branch)
}
