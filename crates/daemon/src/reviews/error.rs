//! Why a review operation did not happen.

use vertebrae_chat_runtime::store::StoreError;
use vertebrae_worktree_changes::git::GitError;

#[derive(Debug, thiserror::Error)]
pub enum ReviewError {
    /// The request names something no review can be made of.
    #[error("{0}")]
    Invalid(String),
    /// No such project, branch or review.
    #[error("{0}")]
    NotFound(String),
    /// The repository or the database cannot be used now.
    #[error("{0}")]
    Unavailable(String),
    #[error("Could not fetch {branch} from {remote}: {reason}")]
    Fetch {
        remote: String,
        branch: String,
        reason: String,
    },
    #[error("Could not fetch from {remote}: {reason}")]
    FetchRemote { remote: String, reason: String },
    #[error("Could not check out {branch}: {reason}")]
    Checkout { branch: String, reason: String },
}

impl ReviewError {
    /// The stable code callers tell the errors apart by.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "invalid",
            Self::NotFound(_) => "not_found",
            Self::Unavailable(_) => "unavailable",
            Self::Fetch { .. } | Self::FetchRemote { .. } => "fetch_failed",
            Self::Checkout { .. } => "checkout_failed",
        }
    }
}

impl From<GitError> for ReviewError {
    fn from(error: GitError) -> Self {
        Self::Unavailable(error.to_string())
    }
}

impl From<StoreError> for ReviewError {
    fn from(error: StoreError) -> Self {
        Self::Unavailable(error.to_string())
    }
}

/// Run blocking work off the runtime's workers.
pub(super) async fn blocking<T: Send + 'static, E: Into<ReviewError> + Send + 'static>(
    work: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<T, ReviewError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| ReviewError::Unavailable(error.to_string()))?
        .map_err(Into::into)
}
