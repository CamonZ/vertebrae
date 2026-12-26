//! Thin Tauri command wrappers over `vertebrae_review_engine::github` and
//! `vertebrae_review_engine::review_story`.

use crate::helpers::find_gh_binary_with_shell_environment;
use std::{path::PathBuf, sync::Arc};
use tauri::State;
use vertebrae_chat_runtime::shell_environment::user_shell_environment;
use vertebrae_github::GhCliAuth;
use vertebrae_review_engine::github::{
    checks, fetch_review_threads, load_pr_changes_for_worktree, map_worktree_threads,
    require_git_context, resolve_checkout_github, write_review_thread, GitHubLookup, PrLookup,
};

pub use vertebrae_review_engine::github::{
    GithubAnchoredThread, GithubBranchPrs, GithubCheckCancel, GithubCheckOutcome, GithubCheckRerun,
    GithubCheckStatus, GithubErrorKind, GithubFailure, GithubOpenPrsPoll, GithubPolledPr,
    GithubPolledPrResult, GithubPrCheck, GithubPrChecks, GithubPrPollBatch, GithubPrPollRequest,
    GithubPrReviewThreads, GithubPrState, GithubPullRequest, GithubRemotePoll, GithubReviewAuthor,
    GithubReviewComment, GithubReviewThread, GithubSnippetLine, GithubThreadAnchor,
    GithubThreadMappingRequest, GithubThreadPlacement, GithubThreadPosition, GithubThreadWrite,
    GithubThreadWritten, GithubUnplaceableReason, LineRange, LocalLines, LocalWork, PrChanges,
    PublishedPr, ReviewThreadsCache, WorktreeGithub,
};

mod review_story;
pub use review_story::*;

fn user_gh_auth() -> GhCliAuth {
    let shell = user_shell_environment();
    let gh = find_gh_binary_with_shell_environment(&shell);
    let auth = GhCliAuth::from_env(shell.variables);
    match gh {
        Ok(path) => auth.with_gh_binary(path),
        Err(_) => auth,
    }
}

fn github_lookup() -> GitHubLookup {
    GitHubLookup::with_auth_factory(Arc::new(user_gh_auth))
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_worktree_github(
    worktree_path: String,
    branch: String,
) -> Result<WorktreeGithub, GithubFailure> {
    resolve_checkout_github(worktree_path, branch).await
}

#[tauri::command]
#[specta::specta]
pub async fn poll_github_prs(
    requests: Vec<GithubPrPollRequest>,
) -> Result<GithubPrPollBatch, GithubFailure> {
    Ok(checks::poll(requests, &github_lookup()).await)
}

#[tauri::command]
#[specta::specta]
pub async fn list_github_open_prs(
    worktree_path: String,
    branch: String,
    repo: Option<String>,
) -> Result<Vec<GithubPullRequest>, GithubFailure> {
    let ctx = require_git_context(worktree_path, branch).await?;
    let repo = ctx.remote(repo.as_deref())?;
    github_lookup()
        .open_prs(repo, checks::OPEN_PR_PAGES)
        .await?
        .prs
        .iter()
        .map(|pr| GithubPullRequest::from_summary(&repo.owner, &repo.repo, pr))
        .collect()
}

#[tauri::command]
#[specta::specta]
pub async fn get_github_pr(
    worktree_path: String,
    branch: String,
    repo: Option<String>,
    pr_number: u32,
) -> Result<GithubPullRequest, GithubFailure> {
    if pr_number == 0 {
        return Err(GithubFailure::other(
            "Pull request number must be greater than zero",
        ));
    }
    let ctx = require_git_context(worktree_path, branch).await?;
    let repo = ctx.remote(repo.as_deref())?;
    let pr = github_lookup()
        .pull_request(repo, u64::from(pr_number))
        .await?;
    GithubPullRequest::from_summary(&repo.owner, &repo.repo, &pr)
}

#[tauri::command]
#[specta::specta]
pub async fn rerun_github_pr_check(
    worktree_path: String,
    branch: String,
    repo: String,
    pr_number: u32,
    check_id: String,
) -> Result<(), GithubFailure> {
    let ctx = require_git_context(worktree_path, branch).await?;
    let repo = ctx.remote(Some(&repo))?;
    checks::rerun_check(repo, pr_number, &check_id, &github_lookup()).await
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_github_pr_check(
    worktree_path: String,
    branch: String,
    repo: String,
    pr_number: u32,
    check_id: String,
) -> Result<(), GithubFailure> {
    let ctx = require_git_context(worktree_path, branch).await?;
    let repo = ctx.remote(Some(&repo))?;
    checks::cancel_check(repo, pr_number, &check_id, &github_lookup()).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_worktree_published_head(
    worktree_path: String,
    branch: String,
) -> Result<Option<String>, GithubFailure> {
    tokio::task::spawn_blocking(move || {
        checks::published_head(&PathBuf::from(worktree_path), &branch)
    })
    .await
    .map_err(|err| GithubFailure::other(format!("Git lookup task failed: {err}")))
}

#[tauri::command]
#[specta::specta]
pub async fn load_pr_changes(
    worktree_path: String,
    branch: String,
    pr: PublishedPr,
) -> Result<PrChanges, GithubFailure> {
    load_pr_changes_for_worktree(worktree_path, branch, pr).await
}

#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_arguments,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub async fn get_github_pr_review_threads(
    cache: State<'_, ReviewThreadsCache>,
    worktree_path: String,
    branch: String,
    repo: String,
    pr_number: u32,
    refresh: Option<bool>,
) -> Result<GithubPrReviewThreads, GithubFailure> {
    if pr_number == 0 {
        return Err(GithubFailure::other(
            "Pull request number must be greater than zero",
        ));
    }
    let ctx = require_git_context(worktree_path, branch).await?;
    let repo = ctx.remote(Some(&repo))?;
    fetch_review_threads(
        &cache,
        repo,
        pr_number,
        refresh.unwrap_or(false),
        &github_lookup(),
    )
    .await
}

#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_arguments,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub async fn write_github_pr_review_thread(
    cache: State<'_, ReviewThreadsCache>,
    worktree_path: String,
    branch: String,
    repo: String,
    pr_number: u32,
    write: GithubThreadWrite,
) -> Result<GithubThreadWritten, GithubFailure> {
    if pr_number == 0 {
        return Err(GithubFailure::other(
            "Pull request number must be greater than zero",
        ));
    }
    let ctx = require_git_context(worktree_path, branch).await?;
    let repo = ctx.remote(Some(&repo))?;
    write_review_thread(&cache, repo, pr_number, write, &github_lookup()).await
}

#[tauri::command]
#[specta::specta]
pub async fn map_worktree_pr_review_threads(
    worktree_path: String,
    request: GithubThreadMappingRequest,
) -> Result<Vec<GithubThreadPosition>, GithubFailure> {
    map_worktree_threads(worktree_path, request).await
}
