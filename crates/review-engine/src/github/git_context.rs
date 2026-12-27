//! Where a worktree branch lives on GitHub: the repository it is pushed to,
//! the one new PRs target, and every GitHub remote, read from git config.

use super::GithubFailure;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use vertebrae_github::{parse_github_remote_url, RepoRef};
use vertebrae_worktree_changes::{comparison::default_branch_name, git};

/// Where a worktree branch's pull requests live. Read from git config only;
/// GitHub is never asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WorktreeGithub {
    #[serde(rename_all = "camelCase")]
    Github {
        branch: String,
        head_ref: String,
        host: String,
        /// `owner/name` the branch is pushed to; a PR's head must live here
        /// to be linked automatically.
        head_repo: String,
        /// `owner/name` new PRs target: the `upstream` parent when configured.
        base_repo: String,
        /// Every GitHub remote, head repository first, then the base.
        search_repos: Vec<String>,
        create_pr_url: String,
    },
    /// There is no GitHub branch to look up (no Git repository, an invalid
    /// branch name, the repository's default branch, or no GitHub remote).
    #[serde(rename_all = "camelCase")]
    NotApplicable {
        branch: Option<String>,
        reason: String,
    },
}

/// Why a worktree branch has no GitHub context: `WorktreeGithub::NotApplicable`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotApplicable {
    pub branch: Option<String>,
    pub reason: String,
}

fn not_applicable(branch: Option<&str>, reason: impl Into<String>) -> NotApplicable {
    NotApplicable {
        branch: branch.map(str::to_owned),
        reason: reason.into(),
    }
}

#[derive(Debug, Clone)]
pub struct WorktreeGitContext {
    pub branch: String,
    pub head_repo: RepoRef,
    pub head_ref: String,
    pub base_repo: RepoRef,
    /// Head repository first, then the base, then the other remotes.
    pub github_remotes: Vec<RepoRef>,
}

impl WorktreeGitContext {
    /// One of the worktree's GitHub remotes, by `owner/name`; the base
    /// repository when none is given.
    pub fn remote(&self, full_name: Option<&str>) -> Result<&RepoRef, GithubFailure> {
        let Some(full_name) = full_name else {
            return Ok(&self.base_repo);
        };
        self.github_remotes
            .iter()
            .find(|remote| remote.is_named(full_name))
            .ok_or_else(|| {
                GithubFailure::other(format!(
                    "{full_name} is not a GitHub remote of this worktree"
                ))
            })
    }

    pub fn github(&self) -> WorktreeGithub {
        WorktreeGithub::Github {
            branch: self.branch.clone(),
            head_ref: self.head_ref.clone(),
            host: self.head_repo.host.clone(),
            head_repo: self.head_repo.full_name(),
            base_repo: self.base_repo.full_name(),
            search_repos: self.github_remotes.iter().map(RepoRef::full_name).collect(),
            create_pr_url: self
                .base_repo
                .create_pr_url(&self.head_repo, &self.head_ref),
        }
    }
}

/// Resolves the GitHub context of `branch` in the worktree. The branch is the
/// caller's pinned branch; it need not be checked out (or even exist locally,
/// e.g. after a merged branch was deleted). HEAD is never read.
pub fn resolve_worktree_git_context(
    worktree_path: &Path,
    branch: &str,
) -> Result<WorktreeGitContext, NotApplicable> {
    let repo = git::repository(worktree_path)
        .map_err(|_| not_applicable(None, "Worktree is not a Git repository"))?;
    resolve_git_context_in_repo(&repo, branch)
}

fn resolve_git_context_in_repo(
    repo: &git2::Repository,
    branch: &str,
) -> Result<WorktreeGitContext, NotApplicable> {
    if !git2::Branch::name_is_valid(branch).unwrap_or(false) {
        return Err(not_applicable(
            None,
            format!("{branch:?} is not a valid branch name"),
        ));
    }
    context_of(repo, branch, tracking_branch(repo, branch), None)
}

/// The context of `branch` as pushed to `tracking`, else under its own name
/// to `remote`, else to the remote Git would push it to.
pub(super) fn context_of(
    repo: &git2::Repository,
    branch: &str,
    tracking: Option<(String, RepoRef)>,
    remote: Option<&str>,
) -> Result<WorktreeGitContext, NotApplicable> {
    let branch = branch.to_owned();
    match default_branch_name(repo) {
        Ok(Some(default)) if default == branch => {
            return Err(not_applicable(
                Some(&branch),
                format!("{branch} is the repository's default branch"),
            ))
        }
        Ok(_) => {}
        // Unknown default: look the branch up rather than hide its PR.
        Err(err) => tracing::warn!(error = %err, "Could not read the default branch"),
    }

    let remotes = github_remotes(repo);
    let head_repo = tracking
        .as_ref()
        .map(|(_, remote)| remote.clone())
        .or_else(|| github_remote(repo, remote?))
        .or_else(|| {
            push_remote_candidates(repo, &branch)
                .into_iter()
                .find_map(|name| github_remote(repo, &name))
                .or_else(|| remotes.first().cloned())
        })
        .ok_or_else(|| {
            not_applicable(
                Some(&branch),
                "No GitHub remote configured for this repository",
            )
        })?;
    let base_repo = github_remote(repo, "upstream").unwrap_or_else(|| head_repo.clone());

    let mut search_order = vec![head_repo.clone()];
    for remote in std::iter::once(&base_repo).chain(&remotes) {
        if !search_order.contains(remote) {
            search_order.push(remote.clone());
        }
    }

    Ok(WorktreeGitContext {
        head_ref: tracking.map_or_else(|| branch.clone(), |(name, _)| name),
        branch,
        head_repo,
        base_repo,
        github_remotes: search_order,
    })
}

/// The upstream's remote branch, even before its tracking ref has been fetched.
pub fn tracking_branch(repo: &git2::Repository, branch: &str) -> Option<(String, RepoRef)> {
    let config = repo.config().ok()?.snapshot().ok()?;
    let remote = config.get_string(&format!("branch.{branch}.remote")).ok()?;
    let merge = config.get_string(&format!("branch.{branch}.merge")).ok()?;
    let head = merge.strip_prefix("refs/heads/")?;
    git2::Branch::name_is_valid(head).ok()?.then_some(())?;
    Some((head.to_owned(), github_remote(repo, &remote)?))
}

pub async fn resolve_checkout_github(
    worktree_path: String,
    branch: String,
) -> Result<WorktreeGithub, GithubFailure> {
    tokio::task::spawn_blocking(move || {
        let result = git::repository(Path::new(&worktree_path))
            .map_err(|_| not_applicable(None, "Worktree is not a Git Repository"))
            .and_then(|repo| {
                let checkout = repo.head().ok().filter(git2::Reference::is_branch);
                let actual = checkout.as_ref().and_then(|head| head.shorthand().ok());
                resolve_git_context_in_repo(&repo, actual.unwrap_or(&branch))
            });
        match result {
            Ok(ctx) => ctx.github(),
            Err(NotApplicable { branch, reason }) => {
                WorktreeGithub::NotApplicable { branch, reason }
            }
        }
    })
    .await
    .map_err(|err| GithubFailure::other(format!("Git context task failed: {err}")))
}

fn github_remote(repo: &git2::Repository, remote_name: &str) -> Option<RepoRef> {
    let remote = repo.find_remote(remote_name).ok()?;
    parse_github_remote_url(remote.url().ok()?)
}

/// The name of the local remote that points at `target`, if any.
pub fn remote_name(repo: &git2::Repository, target: &RepoRef) -> Option<String> {
    let names = repo.remotes().ok()?;
    names
        .iter()
        .flatten()
        .flatten()
        .find(|name| {
            github_remote(repo, name).is_some_and(|remote| {
                remote.host.eq_ignore_ascii_case(&target.host)
                    && remote.is_same(&target.owner, &target.repo)
            })
        })
        .map(str::to_owned)
}

pub fn github_remotes(repo: &git2::Repository) -> Vec<RepoRef> {
    let mut found = Vec::new();
    let Ok(names) = repo.remotes() else {
        return found;
    };
    for name in names.iter().flatten().flatten() {
        if let Some(remote) = github_remote(repo, name) {
            if !found.contains(&remote) {
                found.push(remote);
            }
        }
    }
    found
}

/// Remote names Git would push `branch` to, in Git's precedence order:
/// `branch.<name>.pushRemote`, `remote.pushDefault`, `branch.<name>.remote`,
/// then `origin`.
pub fn push_remote_candidates(repo: &git2::Repository, branch: &str) -> Vec<String> {
    let config = repo.config().and_then(|mut config| config.snapshot()).ok();
    let get = |key: &str| config.as_ref()?.get_string(key).ok();
    [
        get(&format!("branch.{branch}.pushRemote")),
        get("remote.pushDefault"),
        get(&format!("branch.{branch}.remote")),
        Some("origin".to_string()),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub async fn resolve_git_context(
    worktree_path: String,
    branch: String,
) -> Result<Result<WorktreeGitContext, NotApplicable>, GithubFailure> {
    tokio::task::spawn_blocking(move || {
        resolve_worktree_git_context(&PathBuf::from(worktree_path), &branch)
    })
    .await
    .map_err(|err| GithubFailure::other(format!("Git context task failed: {err}")))
}

pub async fn require_git_context(
    worktree_path: String,
    branch: String,
) -> Result<WorktreeGitContext, GithubFailure> {
    resolve_git_context(worktree_path, branch)
        .await?
        .map_err(|not_applicable| GithubFailure::other(not_applicable.reason))
}
