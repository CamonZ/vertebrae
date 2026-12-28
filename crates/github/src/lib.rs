//! GitHub adapter with `gh` CLI authentication: pull requests and their
//! checks over GraphQL, batched per repository, and Actions job re-runs and
//! workflow-run cancels and reads over REST, and review threads with their replies,
//! resolution and new threads over GraphQL.

mod actions_runs;
mod auth;
mod branch_prs;
mod checks;
mod client;
mod error;
mod node_id;
mod rate_limit;
mod remote;
mod rest;
mod review_thread_writes;
mod review_threads;
mod step_cache;
mod types;
mod wire;

pub use actions_runs::{ActionsJob, ActionsRun, ReferencedWorkflow};
pub use auth::{GhCliAuth, GitHubToken};
pub use branch_prs::BranchPullRequest;
pub use checks::{
    CheckCancel, CheckOutcome, CheckRerun, CheckStatus, PullRequestCheck, PullRequestChecks,
    PullRequestChecksBatch, PULL_REQUESTS_PER_QUERY,
};
pub use client::GitHubClient;
pub use error::GitHubError;
pub use node_id::{is_valid_node_id, MAX_NODE_ID_LEN};
pub use rate_limit::RateLimitStatus;
pub use remote::parse_github_remote_url;
pub use review_thread_writes::{
    NewReviewThread, ReviewThreadWrite, WrittenReviewThread, MAX_COMMENT_CHARS,
};
pub use review_threads::{
    DiffSide, PullRequestReviewThreads, ReviewAuthor, ReviewComment, ReviewThread,
};
pub use types::{
    OpenPrSearchResult, PullRequestMerge, PullRequestState, PullRequestSummary, PullRequestText,
    RepoRef,
};
