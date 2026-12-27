//! Where a branch stands against what is published of it: the head of its
//! pull request, or the branch of the same name on its remote. Read from the
//! commits here each time; no remote is asked and nothing is written.

use std::path::Path;

use git2::Oid;

use crate::git::{self, GitError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BranchSync {
    /// There is no such branch here.
    NoBranch,
    NotPushed,
    /// The pull request's head is not in this repository, so nothing can be
    /// counted until it is fetched.
    NotFetched,
    InSync,
    Ahead {
        ahead: u32,
    },
    Behind {
        behind: u32,
    },
    Diverged {
        ahead: u32,
        behind: u32,
    },
}

/// A branch and what it was compared with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    pub sync: BranchSync,
    /// The branch's commit.
    pub local: Option<String>,
    /// The commit of the same branch on `remote`, as last fetched.
    pub pushed: Option<String>,
    /// The published commit `sync` counts against.
    pub published: Option<String>,
}

/// Compare `branch` with `pr_head`, or without one with the branch on
/// `remote`.
pub fn standing(
    root: &Path,
    branch: &str,
    remote: Option<&str>,
    pr_head: Option<&str>,
) -> Result<Standing, GitError> {
    let repo = git::repository(root)?;
    let local = commit(&repo, &format!("refs/heads/{branch}"))?;
    let pushed = match remote {
        Some(remote) => commit(&repo, &format!("refs/remotes/{remote}/{branch}"))?,
        None => None,
    };
    let published = match pr_head {
        Some(head) => Some(object_id(head)?),
        None => pushed,
    };
    let text = |id: Option<Oid>| id.map(|id| id.to_string());

    Ok(Standing {
        sync: compare(&repo, local, published)?,
        local: text(local),
        pushed: text(pushed),
        published: text(published),
    })
}

fn compare(
    repo: &git2::Repository,
    local: Option<Oid>,
    published: Option<Oid>,
) -> Result<BranchSync, GitError> {
    let Some(local) = local else {
        return Ok(BranchSync::NoBranch);
    };
    let Some(published) = published else {
        return Ok(BranchSync::NotPushed);
    };
    if repo.find_commit(published).is_err() {
        return Ok(BranchSync::NotFetched);
    }

    let (ahead, behind) = repo.graph_ahead_behind(local, published)?;
    Ok(match (count(ahead), count(behind)) {
        (0, 0) => BranchSync::InSync,
        (ahead, 0) => BranchSync::Ahead { ahead },
        (0, behind) => BranchSync::Behind { behind },
        (ahead, behind) => BranchSync::Diverged { ahead, behind },
    })
}

fn commit(repo: &git2::Repository, reference: &str) -> Result<Option<Oid>, GitError> {
    match repo.find_reference(reference) {
        Ok(reference) => Ok(Some(reference.peel_to_commit()?.id())),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// A full object ID: anything else could name a ref or an option.
fn object_id(raw: &str) -> Result<Oid, GitError> {
    if raw.len() != 40 || !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(GitError::Malformed(format!("{raw:?} is not a commit ID")));
    }
    Ok(Oid::from_str(raw)?)
}

fn count(number: usize) -> u32 {
    u32::try_from(number).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests;
