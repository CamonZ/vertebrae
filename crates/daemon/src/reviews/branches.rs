//! The branches a review can start from, for the New review list.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use specta::Type;
use vertebrae_worktree_changes::branches::{self, Branch, BranchSize};
use vertebrae_worktree_changes::checkouts;

use super::error::{ReviewError, blocking};
use super::{ReviewService, checkout, timestamp, to_the_end};

/// No branch has this name, so fetching queues only behind fetching.
pub(super) const FETCHING: &str = "";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReviewBranch {
    pub name: String,
    /// The remote it is on; none for a local branch.
    pub remote: Option<String>,
    /// When its last commit was made.
    pub committed_at: Option<String>,
}

/// A project's branches, last committed to first. One that is both local and
/// on a remote is only in `local`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReviewBranches {
    pub local: Vec<ReviewBranch>,
    pub remote: Vec<ReviewBranch>,
    pub remotes: Vec<String>,
    /// When the remotes were last fetched, if that is known.
    pub fetched_at: Option<String>,
}

impl ReviewService {
    pub async fn branches(&self, project_id: String) -> Result<ReviewBranches, ReviewError> {
        let main = self.main_checkout(&project_id).await?;

        blocking(move || read(&main)).await
    }

    /// Fetch every remote's branches, then list them. Branches a remote no
    /// longer has are dropped from its list; local ones are never touched.
    pub async fn fetch_branches(
        self: &Arc<Self>,
        project_id: String,
    ) -> Result<ReviewBranches, ReviewError> {
        let service = Arc::clone(self);
        to_the_end(async move {
            let main = service.main_checkout(&project_id).await?;
            let _turn = service.locks.turn(&project_id, FETCHING).await;
            fetch(&main).await?;

            blocking(move || {
                branches::note_fetch(&main)?;
                read(&main)
            })
            .await
        })
        .await
    }

    /// How much a branch changes. Measured against its review's base when it
    /// has a review, else against the default one.
    pub async fn measure_branch(
        &self,
        project_id: String,
        branch: String,
        remote: Option<String>,
    ) -> Result<BranchSize, ReviewError> {
        let main = self.main_checkout(&project_id).await?;
        let store = self.store.clone();

        blocking(move || {
            let reviewed = store.review_of_branch(&project_id, &branch)?;
            let base = match reviewed {
                Some(review) => review.base,
                None => checkouts::base_ref(&main, None)?.ok_or_else(|| {
                    ReviewError::Invalid("The repository has no default branch".to_owned())
                })?,
            };
            branches::measure(&main, &branch, remote.as_deref(), &base).map_err(ReviewError::from)
        })
        .await
    }
}

/// Every remote is tried, also after one failed.
async fn fetch(main: &Path) -> Result<(), ReviewError> {
    let root: PathBuf = main.to_owned();
    let remotes = blocking(move || branches::remotes(&root)).await?;

    let mut outcome = Ok(());
    for remote in remotes {
        if let Err(reason) = checkout::fetch_all(main, &remote).await {
            outcome = outcome.and(Err(ReviewError::FetchRemote { remote, reason }));
        }
    }

    outcome
}

fn read(main: &Path) -> Result<ReviewBranches, ReviewError> {
    let found = branches::branches(main)?;
    let fetched = branches::last_fetch(main)?;
    let listed = |branches: Vec<Branch>| branches.into_iter().map(ReviewBranch::from).collect();

    Ok(ReviewBranches {
        local: listed(found.local),
        remote: listed(found.remote),
        remotes: found.remotes,
        fetched_at: fetched.map(|at| timestamp(DateTime::<Utc>::from(at))),
    })
}

impl From<Branch> for ReviewBranch {
    fn from(branch: Branch) -> Self {
        Self {
            name: branch.name,
            remote: branch.remote,
            committed_at: DateTime::from_timestamp(branch.committed, 0).map(timestamp),
        }
    }
}
