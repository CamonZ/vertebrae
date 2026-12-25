//! Review threads of a pull request, the user's writes to them, and where
//! their published anchors land in the comparison Changes shows.

pub mod cache;
pub mod placement;
pub mod types;

pub use cache::ReviewThreadsCache;
pub use types::*;

use super::{GithubFailure, PrLookup};
use cache::ThreadsKey;
use std::path::PathBuf;
use vertebrae_github::{GitHubError, RepoRef};
use vertebrae_worktree_changes::git;

pub async fn review_threads<L: PrLookup>(
    cache: &ReviewThreadsCache,
    repo: &RepoRef,
    pr_number: u32,
    refresh: bool,
    lookup: &L,
) -> Result<GithubPrReviewThreads, GithubFailure> {
    let number = u64::from(pr_number);
    cache
        .read(ThreadsKey::new(repo, number), refresh, || async {
            let read = lookup.review_threads(repo, number).await?;
            Ok(GithubPrReviewThreads {
                repo: repo.full_name(),
                pr_number,
                pull_request_id: read.pull_request_id,
                viewer_login: read.viewer_login,
                head_oid: read.head_oid,
                base_oid: read.base_oid,
                threads: read.threads.into_iter().map(Into::into).collect(),
                truncated: read.truncated,
            })
        })
        .await
}

/// Sends `write` once, to the thread or pull request node it names. A new
/// thread is sent only if its node is PR `pr_number`'s, as this backend
/// read it. Whatever GitHub answers, PR `pr_number`'s cached read is
/// dropped so the caller's next read shows what GitHub applied.
pub async fn write_review_thread<L: PrLookup>(
    cache: &ReviewThreadsCache,
    repo: &RepoRef,
    pr_number: u32,
    write: GithubThreadWrite,
    lookup: &L,
) -> Result<GithubThreadWritten, GithubFailure> {
    if let GithubThreadWrite::Start {
        pull_request_id, ..
    } = &write
    {
        let read = review_threads(cache, repo, pr_number, false, lookup).await?;
        if read.pull_request_id != *pull_request_id {
            return Err(GitHubError::InvalidInput {
                message: format!(
                    "this thread was meant for another pull request than {}#{pr_number}",
                    repo.full_name()
                ),
            }
            .into());
        }
    }
    let number = u64::from(pr_number);
    let result = lookup.write_review_thread(&write.into()).await;
    cache.invalidate(&ThreadsKey::new(repo, number));
    result.map(Into::into).map_err(GithubFailure::from)
}

/// Place published review-thread anchors on the shown comparison. Local only.
pub async fn map_worktree_threads(
    worktree_path: String,
    request: GithubThreadMappingRequest,
) -> Result<Vec<GithubThreadPosition>, GithubFailure> {
    tokio::task::spawn_blocking(move || {
        let repo = git::repository(&PathBuf::from(&worktree_path))
            .map_err(|_| GithubFailure::other("Worktree is not a Git repository"))?;
        placement::map_threads(&repo, &request)
    })
    .await
    .map_err(|err| GithubFailure::other(format!("Thread placement task failed: {err}")))?
}

#[cfg(test)]
mod tests;
