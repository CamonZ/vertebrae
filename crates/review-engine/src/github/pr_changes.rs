//! The linked PR's changes, as GitHub compares them: against the merge base
//! of its head and base. While the worktree has the PR's branch checked out,
//! the comparison reaches the working tree and the lines the PR head lacks
//! are reported as local only. The commits come from the PR read
//! the frontend already holds; this asks GitHub nothing. A commit missing
//! locally (a merged PR's deleted branch, a fork's head) is fetched from the
//! PR's remote by object ID, without writing any ref.

pub mod local_lines;

use super::{git_context::remote_name, require_git_context, GithubFailure};
pub use local_lines::{LineRange, LocalLines};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use vertebrae_worktree_changes::{
    comparison::{self as changes, ComparisonEndpoint, ComparisonRequest, WorktreeChanges},
    git::{self, GitError, Limits},
};

const FETCH_TIMEOUT: Duration = Duration::from_secs(90);

/// The PR's published commits, as GitHub last reported them.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct PublishedPr {
    /// `owner/name`: one of the worktree's GitHub remotes.
    pub repo: String,
    pub number: u32,
    pub head_oid: String,
    pub base_oid: String,
}

/// Local work the PR head does not have. Counted only while the worktree
/// has the PR's branch checked out: any other checkout's work is not the PR's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct LocalWork {
    /// Commits on the checked-out branch that are not on the PR head.
    pub commits: u32,
    /// Staged, unstaged or untracked edits.
    pub uncommitted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct PrChanges {
    pub changes: WorktreeChanges,
    pub local_work: LocalWork,
    /// Per file, the shown lines that are local only (not on the PR head).
    pub local_lines: Vec<LocalLines>,
}

/// The PR's changes with the checked-out branch's local work, which is
/// marked line by line, and what local work exists.
pub async fn load_pr_changes_for_worktree(
    worktree_path: String,
    branch: String,
    pr: PublishedPr,
) -> Result<PrChanges, GithubFailure> {
    let root = PathBuf::from(&worktree_path);
    let missing = blocking({
        let (root, pr) = (root.clone(), pr.clone());
        move || missing_commits(&root, &pr)
    })
    .await?;
    if !missing.is_empty() {
        let ctx = require_git_context(worktree_path, branch.clone()).await?;
        let target = ctx.remote(Some(&pr.repo))?.clone();
        let remote = blocking({
            let root = root.clone();
            move || {
                let repo = git::repository(&root)?;
                remote_name(&repo, &target).ok_or_else(|| {
                    GitError::Failed(format!("No local remote points at {}", target.full_name()))
                })
            }
        })
        .await?;
        fetch(&root, &remote, &missing).await?;
    }
    blocking(move || load_published(&root, &branch, &pr)).await
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, GitError> + Send + 'static,
) -> Result<T, GithubFailure> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|err| GithubFailure::other(format!("Git task failed: {err}")))?
        .map_err(|err| GithubFailure::other(err.to_string()))
}

fn oid(raw: &str) -> Result<git2::Oid, GitError> {
    // Full object IDs only: anything else could name a ref or an option.
    if raw.len() != 40 || !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(GitError::Malformed(format!("{raw:?} is not a commit ID")));
    }
    Ok(git2::Oid::from_str(raw)?)
}

/// The PR's commits this repository does not have, deduplicated.
pub fn missing_commits(root: &Path, pr: &PublishedPr) -> Result<Vec<String>, GitError> {
    let repo = git::repository(root)?;
    let mut missing = Vec::new();
    for raw in [&pr.head_oid, &pr.base_oid] {
        let id = oid(raw)?;
        if repo.find_commit(id).is_err() && !missing.contains(raw) {
            missing.push(raw.clone());
        }
    }
    Ok(missing)
}

/// Fetches commits by object ID with the user's own Git credentials. Never
/// prompts, writes no ref (not even `FETCH_HEAD`) and fetches no tags.
pub async fn fetch(root: &Path, remote: &str, commits: &[String]) -> Result<(), GithubFailure> {
    let mut command = tokio::process::Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args([
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            "--",
        ])
        .arg(remote)
        .args(commits)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(FETCH_TIMEOUT, command.output())
        .await
        .map_err(|_| GithubFailure::other("Fetching the pull request's commits timed out"))?
        .map_err(|err| GithubFailure::other(format!("Could not run git fetch: {err}")))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr.lines().find(|line| !line.trim().is_empty());
    Err(GithubFailure::other(match detail {
        Some(line) => format!(
            "Could not fetch the pull request's commits: {}",
            line.trim()
        ),
        None => "Could not fetch the pull request's commits".into(),
    }))
}

/// The PR comparison from local commits and, on the PR's branch, the
/// working tree, with the local work beside it.
pub fn load_published(root: &Path, branch: &str, pr: &PublishedPr) -> Result<PrChanges, GitError> {
    let head = oid(&pr.head_oid)?;
    let base = oid(&pr.base_oid)?;
    let repo = git::repository(root)?;
    let merge_base = repo.merge_base(base, head)?.to_string();
    let compare = |base: &str, target: ComparisonEndpoint| {
        changes::load_comparison(
            root,
            ComparisonRequest {
                base: Some(ComparisonEndpoint::Ref(base.to_owned())),
                target,
                merge_base: false,
            },
        )
    };
    let published = compare(&merge_base, ComparisonEndpoint::Ref(pr.head_oid.clone()))?;
    let Some(local_head) = checked_out(&repo, branch)? else {
        return Ok(PrChanges {
            changes: as_github(published, pr),
            local_work: LocalWork::default(),
            local_lines: Vec::new(),
        });
    };
    let shown = compare(&merge_base, ComparisonEndpoint::WorkingTree)?;
    let local = compare(&pr.head_oid, ComparisonEndpoint::WorkingTree)?;
    let local_lines = local_lines::local_lines(&shown, &published, &local);
    Ok(PrChanges {
        changes: as_github(shown, pr),
        local_work: local_work(&repo, root, local_head, head)?,
        local_lines,
    })
}

/// The comparison as GitHub names it: the PR's base, through the merge base.
fn as_github(mut changes: WorktreeChanges, pr: &PublishedPr) -> WorktreeChanges {
    changes.comparison.selected_base_commit = pr.base_oid.clone();
    changes.comparison.merge_base = true;
    changes
}

/// The checked-out commit while the worktree is on the PR's branch.
fn checked_out(repo: &git2::Repository, branch: &str) -> Result<Option<git2::Oid>, GitError> {
    let head = match repo.head() {
        Ok(head) => head,
        Err(error) if error.code() == git2::ErrorCode::UnbornBranch => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if head.name().ok() != Some(format!("refs/heads/{branch}").as_str()) {
        return Ok(None);
    }
    let commit = head.peel_to_commit()?.id();
    Ok(Some(commit))
}

fn local_work(
    repo: &git2::Repository,
    root: &Path,
    local_head: git2::Oid,
    pr_head: git2::Oid,
) -> Result<LocalWork, GitError> {
    let (ahead, _) = repo.graph_ahead_behind(local_head, pr_head)?;
    let limits = Limits {
        status_entries: 2_000,
        ..Limits::default()
    };
    let uncommitted = match git::status(root, &limits) {
        Ok(paths) => !paths.is_empty(),
        Err(GitError::TooManyEntries(_)) => true,
        Err(error) => return Err(error),
    };
    Ok(LocalWork {
        commits: u32::try_from(ahead).unwrap_or(u32::MAX),
        uncommitted,
    })
}

#[cfg(test)]
mod tests;
