//! Tauri-free GitHub reads and writes for chat worktree branches, PR checks,
//! PR changes, and PR review-thread placement.

use serde::{Deserialize, Serialize};
use std::sync::{Arc, OnceLock};
use vertebrae_github::{
    GhCliAuth, GitHubClient, GitHubError, GitHubToken, PullRequestState, PullRequestSummary,
};

pub mod branch_prs;
pub mod checks;
pub mod git_context;
pub mod pr_changes;
pub mod review_threads;

pub use branch_prs::{branch_prs, publishing_remote, BranchPr, PrBranch};
pub use checks::{
    cancel_check, poll, published_head, rerun_check, GithubBranchPrs, GithubCheckCancel,
    GithubCheckOutcome, GithubCheckRerun, GithubCheckStatus, GithubOpenPrsPoll, GithubPolledPr,
    GithubPolledPrResult, GithubPrCheck, GithubPrChecks, GithubPrPollBatch, GithubPrPollRequest,
    GithubRemotePoll, PrLookup, LOW_RATE_LIMIT_REMAINING, OPEN_PR_PAGES,
};
pub use git_context::{
    push_remote_candidates, require_git_context, resolve_checkout_github, resolve_git_context,
    resolve_worktree_git_context, NotApplicable, WorktreeGitContext, WorktreeGithub,
};
pub use pr_changes::{
    fetch as fetch_pr_commits, load_pr_changes_for_worktree, load_published, missing_commits,
    LineRange, LocalLines, LocalWork, PrChanges, PublishedPr,
};
pub use review_threads::{
    map_worktree_threads, review_threads as fetch_review_threads, write_review_thread,
    GithubAnchoredThread, GithubPrReviewThreads, GithubReviewAuthor, GithubReviewComment,
    GithubReviewThread, GithubSnippetLine, GithubThreadAnchor, GithubThreadMappingRequest,
    GithubThreadPlacement, GithubThreadPosition, GithubThreadWrite, GithubThreadWritten,
    GithubUnplaceableReason, ReviewThreadsCache,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum GithubPrState {
    Open,
    Draft,
    Merged,
    Closed,
}

impl From<PullRequestState> for GithubPrState {
    fn from(state: PullRequestState) -> Self {
        match state {
            PullRequestState::Open => Self::Open,
            PullRequestState::Draft => Self::Draft,
            PullRequestState::Merged => Self::Merged,
            PullRequestState::Closed => Self::Closed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct GithubPullRequest {
    pub owner: String,
    pub repo: String,
    pub number: u32,
    pub title: String,
    pub state: GithubPrState,
    pub head_ref: String,
    pub head_repo: Option<String>,
    pub base_ref: String,
    pub url: String,
    pub author: Option<String>,
    pub updated_at: Option<String>,
}

impl GithubPullRequest {
    pub fn from_summary(
        owner: &str,
        repo: &str,
        pr: &PullRequestSummary,
    ) -> Result<Self, GithubFailure> {
        let number = u32::try_from(pr.number).map_err(|_| {
            GithubFailure::other(format!(
                "Pull request number {} exceeds supported range",
                pr.number
            ))
        })?;
        Ok(Self {
            owner: owner.to_string(),
            repo: repo.to_string(),
            number,
            title: pr.title.clone(),
            state: pr.state.into(),
            head_ref: pr.head_ref.clone(),
            head_repo: pr.head_repo.clone(),
            base_ref: pr.base_ref.clone(),
            url: pr.url.clone(),
            author: pr.author.clone(),
            updated_at: pr.updated_at.clone(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum GithubErrorKind {
    GhMissing,
    AuthExpired,
    RateLimited,
    NotFound,
    /// GitHub refused: retrying cannot help.
    Forbidden,
    /// The request is invalid and was refused before it was sent:
    /// resending it unchanged cannot help.
    Rejected,
    /// The request went out but its outcome is unknown (no answer in time,
    /// a dropped connection, a server error, or an answer that does not
    /// confirm the write): a write may have been applied, so check before
    /// resending.
    Ambiguous,
    /// A transient failure the request never got past: retrying may help.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct GithubFailure {
    pub kind: GithubErrorKind,
    pub message: String,
    pub retry_after_secs: Option<u32>,
}

impl GithubFailure {
    pub fn other(message: impl Into<String>) -> Self {
        Self {
            kind: GithubErrorKind::Other,
            message: message.into(),
            retry_after_secs: None,
        }
    }
}

impl From<&GitHubError> for GithubFailure {
    fn from(err: &GitHubError) -> Self {
        let (kind, retry_after_secs) = match err {
            GitHubError::GhMissing => (GithubErrorKind::GhMissing, None),
            GitHubError::AuthExpired { .. } => (GithubErrorKind::AuthExpired, None),
            GitHubError::RateLimited {
                retry_after_secs, ..
            } => (
                GithubErrorKind::RateLimited,
                retry_after_secs.map(|secs| u32::try_from(secs).unwrap_or(u32::MAX)),
            ),
            GitHubError::NotFound { .. } => (GithubErrorKind::NotFound, None),
            GitHubError::Forbidden { .. } => (GithubErrorKind::Forbidden, None),
            // Each may have been applied: the caller checks before resending.
            GitHubError::Timeout { .. }
            | GitHubError::Interrupted { .. }
            | GitHubError::Unconfirmed { .. } => (GithubErrorKind::Ambiguous, None),
            // Refused before anything was sent: resending it unchanged
            // cannot help.
            GitHubError::InvalidInput { .. } => (GithubErrorKind::Rejected, None),
            // A write classifies its own post-send failures as unconfirmed;
            // these remain for reads and writes GitHub did not apply.
            GitHubError::GhFailed { .. }
            | GitHubError::Network { .. }
            | GitHubError::Http { .. }
            | GitHubError::GraphQl { .. }
            | GitHubError::Decode { .. } => (GithubErrorKind::Other, None),
        };
        Self {
            kind,
            message: err.to_string(),
            retry_after_secs,
        }
    }
}

impl From<GitHubError> for GithubFailure {
    fn from(err: GitHubError) -> Self {
        Self::from(&err)
    }
}

pub type AuthFactory = Arc<dyn Fn() -> GhCliAuth + Send + Sync>;

/// Production lookups: one shared HTTP client; the token is resolved lazily,
/// at most once per command, and only if GitHub is actually queried.
pub struct GitHubLookup {
    auth_factory: AuthFactory,
    token: tokio::sync::OnceCell<Result<GitHubToken, GitHubError>>,
}

impl Default for GitHubLookup {
    fn default() -> Self {
        Self::with_auth_factory(Arc::new(|| GhCliAuth::from_env(std::env::vars().collect())))
    }
}

fn shared_client() -> Result<&'static GitHubClient, GitHubError> {
    static CLIENT: OnceLock<Result<GitHubClient, GitHubError>> = OnceLock::new();
    CLIENT
        .get_or_init(GitHubClient::new)
        .as_ref()
        .map_err(Clone::clone)
}

impl GitHubLookup {
    pub fn with_auth_factory(auth_factory: AuthFactory) -> Self {
        Self {
            auth_factory,
            token: tokio::sync::OnceCell::new(),
        }
    }

    pub(crate) async fn session(
        &self,
    ) -> Result<(&'static GitHubClient, GitHubToken), GitHubError> {
        let client = shared_client()?;
        let factory = Arc::clone(&self.auth_factory);
        let token = self
            .token
            .get_or_init(|| async move {
                let auth = tokio::task::spawn_blocking(move || factory())
                    .await
                    .map_err(|err| GitHubError::GhFailed {
                        message: format!("Could not prepare GitHub CLI lookup: {err}"),
                    })?;
                auth.resolve().await
            })
            .await
            .clone()?;
        Ok((client, token))
    }
}

#[cfg(test)]
mod tests;
