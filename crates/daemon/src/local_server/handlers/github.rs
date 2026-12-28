//! GitHub PR, check, and review-thread RPC handlers for `local-server`.
//!
//! Wraps `vertebrae_review_engine::github` over the daemon's shared
//! `ReviewThreadsCache`.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::Arc;

use vertebrae_chat_runtime::shell_environment::{ShellEnvironment, user_shell_environment};
use vertebrae_github::GhCliAuth;
use vertebrae_review_engine::github::{
    GitHubLookup, GithubCiRunRequest, GithubFailure, GithubPrPollRequest,
    GithubThreadMappingRequest, GithubThreadWrite, checks, ci_run, fetch_review_threads,
    map_worktree_threads, require_git_context, resolve_checkout_github, write_review_thread,
};

use crate::local_server::handlers::LocalServerState;
use crate::local_server::protocol::{ApiError, LocalServerResult};

fn find_gh_binary(shell: &ShellEnvironment) -> Result<PathBuf, String> {
    if let Some(raw_path) = std::env::var("GH_CLI_PATH")
        .ok()
        .or_else(|| shell.variables.get("GH_CLI_PATH").cloned())
    {
        let path = PathBuf::from(raw_path.trim());
        if path.exists() {
            return Ok(path);
        }
        return Err(format!(
            "GitHub CLI path specified in GH_CLI_PATH does not exist: {}",
            path.display()
        ));
    }

    for directory in std::env::split_paths(OsStr::new(&shell.path)) {
        let path = directory.join("gh");
        if path.is_file() {
            return Ok(path);
        }
    }

    let mut well_known = vec![
        PathBuf::from("/opt/homebrew/bin/gh"),
        PathBuf::from("/usr/local/bin/gh"),
    ];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        well_known.insert(0, home.join(".local/bin/gh"));
    }
    well_known
        .into_iter()
        .find(|path| path.exists())
        .ok_or_else(|| {
            "GitHub CLI not found. Set GH_CLI_PATH or ensure 'gh' is in PATH.".to_string()
        })
}

fn user_gh_auth() -> GhCliAuth {
    let shell = user_shell_environment();
    let gh = find_gh_binary(&shell);
    let auth = GhCliAuth::from_env(shell.variables);
    match gh {
        Ok(path) => auth.with_gh_binary(path),
        Err(_) => auth,
    }
}

pub(super) fn github_lookup() -> GitHubLookup {
    GitHubLookup::with_auth_factory(Arc::new(user_gh_auth))
}

fn map_github_error(err: impl Into<GithubFailure>) -> ApiError {
    let err = err.into();
    let message = serde_json::to_string(&err).unwrap_or_else(|_| err.message.clone());
    ApiError::new("github_failure", message)
}

pub(super) async fn resolve_worktree_github(
    worktree_path: String,
    branch: String,
) -> Result<LocalServerResult, ApiError> {
    resolve_checkout_github(worktree_path, branch)
        .await
        .map(LocalServerResult::WorktreeGithub)
        .map_err(map_github_error)
}

pub(super) async fn poll_github_prs(
    requests: Vec<GithubPrPollRequest>,
) -> Result<LocalServerResult, ApiError> {
    Ok(LocalServerResult::GithubPrPollBatch(
        checks::poll(requests, &github_lookup()).await,
    ))
}

pub(super) async fn get_github_ci_run(
    request: GithubCiRunRequest,
) -> Result<LocalServerResult, ApiError> {
    ci_run(&request, &github_lookup())
        .await
        .map(|run| LocalServerResult::GithubCiRun(Box::new(run)))
        .map_err(map_github_error)
}

pub(super) async fn rerun_github_pr_check(
    worktree_path: String,
    branch: String,
    repo: String,
    pr_number: u32,
    check_id: String,
) -> Result<LocalServerResult, ApiError> {
    let ctx = require_git_context(worktree_path, branch)
        .await
        .map_err(map_github_error)?;
    let repo = ctx.remote(Some(&repo)).map_err(map_github_error)?;
    checks::rerun_check(repo, pr_number, &check_id, &github_lookup())
        .await
        .map_err(map_github_error)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn cancel_github_pr_check(
    worktree_path: String,
    branch: String,
    repo: String,
    pr_number: u32,
    check_id: String,
) -> Result<LocalServerResult, ApiError> {
    let ctx = require_git_context(worktree_path, branch)
        .await
        .map_err(map_github_error)?;
    let repo = ctx.remote(Some(&repo)).map_err(map_github_error)?;
    checks::cancel_check(repo, pr_number, &check_id, &github_lookup())
        .await
        .map_err(map_github_error)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn get_worktree_published_head(
    worktree_path: String,
    branch: String,
) -> Result<LocalServerResult, ApiError> {
    let head = tokio::task::spawn_blocking(move || {
        checks::published_head(&PathBuf::from(worktree_path), &branch)
    })
    .await
    .map_err(|err| {
        map_github_error(GithubFailure::other(format!(
            "Git lookup task failed: {err}"
        )))
    })?;
    Ok(LocalServerResult::OptionalString(head))
}

pub(super) struct ReviewThreadTarget {
    pub worktree_path: String,
    pub branch: String,
    pub repo: String,
    pub pr_number: u32,
}

pub(super) async fn get_github_pr_review_threads(
    state: &LocalServerState,
    target: ReviewThreadTarget,
    refresh: Option<bool>,
) -> Result<LocalServerResult, ApiError> {
    if target.pr_number == 0 {
        return Err(map_github_error(GithubFailure::other(
            "Pull request number must be greater than zero",
        )));
    }
    let ctx = require_git_context(target.worktree_path, target.branch)
        .await
        .map_err(map_github_error)?;
    let repo = ctx.remote(Some(&target.repo)).map_err(map_github_error)?;
    fetch_review_threads(
        &state.review_threads_cache,
        repo,
        target.pr_number,
        refresh.unwrap_or(false),
        &github_lookup(),
    )
    .await
    .map(LocalServerResult::GithubPrReviewThreads)
    .map_err(map_github_error)
}

pub(super) async fn write_github_pr_review_thread(
    state: &LocalServerState,
    target: ReviewThreadTarget,
    write: GithubThreadWrite,
) -> Result<LocalServerResult, ApiError> {
    if target.pr_number == 0 {
        return Err(map_github_error(GithubFailure::other(
            "Pull request number must be greater than zero",
        )));
    }
    let ctx = require_git_context(target.worktree_path, target.branch)
        .await
        .map_err(map_github_error)?;
    let repo = ctx.remote(Some(&target.repo)).map_err(map_github_error)?;
    write_review_thread(
        &state.review_threads_cache,
        repo,
        target.pr_number,
        write,
        &github_lookup(),
    )
    .await
    .map(LocalServerResult::GithubThreadWritten)
    .map_err(map_github_error)
}

pub(super) async fn map_worktree_pr_review_threads(
    worktree_path: String,
    request: GithubThreadMappingRequest,
) -> Result<LocalServerResult, ApiError> {
    map_worktree_threads(worktree_path, request)
        .await
        .map(LocalServerResult::GithubThreadPositions)
        .map_err(map_github_error)
}
