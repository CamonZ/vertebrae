//! A review's branch against what is published of it: comparing them, asking
//! the remote, and moving the branch forward to it.

use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use vertebrae_review_engine::github::{
    BranchPr, PrBranch, PrLookup, branch_prs, publishing_remote,
};
use vertebrae_worktree_changes::checkouts::Checkouts;
use vertebrae_worktree_changes::git::{Limits, changed_between, repository, status};
use vertebrae_worktree_changes::sync::{self, BranchSync, Standing};

use super::branches::FETCHING;
use super::error::{ReviewError, blocking};
use super::{BranchReviewChange, EDIT_RUNS, PATHS_NAMED, ReviewService, checkout, to_the_end};
use crate::git;

/// A branch to compare: with its pull request's head, or without one with
/// the same branch on its remote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SyncBranch {
    pub name: String,
    pub pr_head: Option<String>,
}

/// Where a branch stands, worked out from the commits here when asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BranchStanding {
    pub sync: BranchSync,
    /// The remote the branch is published to; none when there is none.
    pub remote: Option<String>,
    /// The branch's commit.
    pub local: Option<String>,
    /// The commit of the same branch on `remote`, as last fetched.
    pub pushed: Option<String>,
}

/// The pull requests of a project's branches, in the order asked, and the
/// checkout to ask for the rest of each from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct BranchPrs {
    pub root: String,
    pub prs: Vec<BranchPr>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BranchUpdate {
    /// The branch has every published commit now.
    Updated,
    /// Nothing was changed.
    Refused { reason: UpdateRefusal },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UpdateRefusal {
    /// Uncommitted work is in files the update changes. `paths` names the
    /// first of `total`; none when git alone could tell.
    UncommittedWork { paths: Vec<String>, total: u32 },
    /// The branch is not only behind any more.
    NotBehind,
    /// A rebase is under way.
    Rebasing,
    /// Git's own reason.
    Git { message: String },
}

impl ReviewService {
    /// Asks GitHub; what it could not say is in each branch's own answer. The
    /// reviews of merged ones are brought up to date without waiting for it.
    pub async fn branch_prs<L: PrLookup>(
        self: &Arc<Self>,
        project_id: String,
        branches: Vec<PrBranch>,
        lookup: &L,
    ) -> Result<BranchPrs, ReviewError> {
        let root = self.main_checkout(&project_id).await?;
        let prs = branch_prs(root.clone(), branches.clone(), lookup)
            .await
            .map_err(|failure| ReviewError::Unavailable(failure.message))?;
        self.learn_merges(&project_id, &branches, &prs);

        Ok(BranchPrs {
            root: root.to_string_lossy().into_owned(),
            prs,
        })
    }

    /// Where branches stand, in the order asked. Asks no remote.
    pub async fn branch_standings(
        &self,
        project_id: String,
        branches: Vec<SyncBranch>,
    ) -> Result<Vec<BranchStanding>, ReviewError> {
        let main = self.main_checkout(&project_id).await?;

        blocking(move || {
            branches
                .iter()
                .map(|branch| Ok(read(&main, &branch.name, branch.pr_head.as_deref())?.1))
                .collect::<Result<_, ReviewError>>()
        })
        .await
    }

    /// Ask the remote for a review's branch, and for its pull request's head
    /// if that is not here, then say where the branch stands. Neither the
    /// branch nor its files change.
    pub async fn fetch_review_branch(
        self: &Arc<Self>,
        review_id: String,
        pr_head: Option<String>,
    ) -> Result<BranchStanding, ReviewError> {
        let service = Arc::clone(self);
        to_the_end(async move {
            let store = service.store.clone();
            let review = blocking(move || super::known(&store, &review_id)).await?;
            let main = service.main_checkout(&review.project_id).await?;
            let _turn = service.locks.turn(&review.project_id, FETCHING).await;
            let (_, before) = read_off(&main, &review.branch, &pr_head).await?;
            let Some(remote) = before.remote else {
                return Ok(before);
            };

            match checkout::fetch(&main, &remote, &review.branch).await {
                Err(ReviewError::NotFound(_)) => {
                    forget(&main, &remote, &review.branch, before.pushed).await?;
                }
                fetched => fetched?,
            }
            let (standing, now) = read_off(&main, &review.branch, &pr_head).await?;
            let (BranchSync::NotFetched, Some(head)) = (now.sync, standing.published) else {
                return Ok(now);
            };
            checkout::fetch_commit(&main, &remote, &head)
                .await
                .map_err(|reason| ReviewError::FetchRemote { remote, reason })?;

            Ok(read_off(&main, &review.branch, &pr_head).await?.1)
        })
        .await
    }

    /// Fast-forward a review's branch to what is published of it. Uncommitted
    /// work is kept; when the update would touch it, nothing changes.
    pub async fn update_review_branch(
        self: &Arc<Self>,
        review_id: String,
        pr_head: Option<String>,
    ) -> Result<BranchUpdate, ReviewError> {
        let service = Arc::clone(self);
        to_the_end(async move {
            let (review, _turn) = service.in_turn(review_id).await?;
            let main = service.main_checkout(&review.project_id).await?;
            let (standing, _) = read_off(&main, &review.branch, &pr_head).await?;
            let (local, published) = match standing {
                Standing {
                    sync: BranchSync::InSync,
                    ..
                } => return Ok(BranchUpdate::Updated),
                Standing {
                    sync: BranchSync::Behind { .. },
                    local: Some(local),
                    published: Some(published),
                    ..
                } => (local, published),
                _ => return Ok(refused(UpdateRefusal::NotBehind)),
            };

            if service.edit_runs(&review.id).await? {
                let message = EDIT_RUNS.to_owned();
                return Ok(refused(UpdateRefusal::Git { message }));
            }
            let moved = fast_forward(&main, &review.branch, &local, &published).await?;
            if let Some(reason) = moved {
                return Ok(refused(reason));
            }
            let before = review.revision.number;
            let review = service.refresh_or_keep(&main, review).await;
            if review.revision.number == before {
                service.changed(&review, BranchReviewChange::Updated);
            }

            Ok(BranchUpdate::Updated)
        })
        .await
    }
}

fn refused(reason: UpdateRefusal) -> BranchUpdate {
    BranchUpdate::Refused { reason }
}

fn read(
    main: &Path,
    branch: &str,
    pr_head: Option<&str>,
) -> Result<(Standing, BranchStanding), ReviewError> {
    let remote = publishing_remote(&repository(main)?, branch);
    let standing = sync::standing(main, branch, remote.as_deref(), pr_head)?;
    let shown = BranchStanding {
        sync: standing.sync,
        remote,
        local: standing.local.clone(),
        pushed: standing.pushed.clone(),
    };

    Ok((standing, shown))
}

async fn read_off(
    main: &Path,
    branch: &str,
    pr_head: &Option<String>,
) -> Result<(Standing, BranchStanding), ReviewError> {
    let (main, branch, pr_head) = (main.to_owned(), branch.to_owned(), pr_head.clone());

    blocking(move || read(&main, &branch, pr_head.as_deref())).await
}

/// Drop the note of a branch its remote no longer has.
async fn forget(
    main: &Path,
    remote: &str,
    branch: &str,
    pushed: Option<String>,
) -> Result<(), ReviewError> {
    let Some(pushed) = pushed else {
        return Ok(());
    };
    let reference = format!("refs/remotes/{remote}/{branch}");
    let args = ["update-ref", "-d", &reference, &pushed];

    git::run(main, checkout::CHECKOUT_LIMIT, args)
        .await
        .map_err(ReviewError::Unavailable)
}

/// Move `branch` from `local` to `published`, which has every commit of it.
/// Without a refusal it moved.
async fn fast_forward(
    main: &Path,
    branch: &str,
    local: &str,
    published: &str,
) -> Result<Option<UpdateRefusal>, ReviewError> {
    let root = main.to_owned();
    let checkouts = blocking(move || Checkouts::read(&root)).await?;
    let Some(checkout) = checkouts.of(branch) else {
        // No files to bring along. Git moves it only if it is still there.
        let reference = format!("refs/heads/{branch}");
        let args = [
            "update-ref",
            "-m",
            "review: fast-forward",
            &reference,
            published,
            local,
        ];
        let moved = git::run(main, checkout::CHECKOUT_LIMIT, args).await;
        return Ok(moved.err().map(|message| UpdateRefusal::Git { message }));
    };
    if checkout.rebasing {
        return Ok(Some(UpdateRefusal::Rebasing));
    }

    // Git refuses for most of these too, but it would bring a file back that
    // was deleted and not committed.
    let (path, from, to) = (
        checkout.path.clone(),
        local.to_owned(),
        published.to_owned(),
    );
    let paths = blocking(move || in_the_way(&path, &from, &to)).await?;
    if !paths.is_empty() {
        return Ok(Some(UpdateRefusal::UncommittedWork {
            total: u32::try_from(paths.len()).unwrap_or(u32::MAX),
            paths: paths.into_iter().take(PATHS_NAMED).collect(),
        }));
    }

    // Git checks every file it would change before it changes one. By default
    // it would write over ignored files, and the user may have set it to stash
    // and reapply uncommitted work, which can end in conflicts.
    let args = [
        "merge",
        "--quiet",
        "--ff-only",
        "--no-autostash",
        "--no-overwrite-ignore",
        published,
    ];
    let merged = git::run(&checkout.path, checkout::CHECKOUT_LIMIT, args).await;

    Ok(merged.err().map(|message| {
        let in_the_way = message.contains("would be overwritten")
            || message.contains("would lose untracked files");
        match in_the_way {
            true => UpdateRefusal::UncommittedWork {
                paths: Vec::new(),
                total: 0,
            },
            false => UpdateRefusal::Git { message },
        }
    }))
}

/// The files with uncommitted work that the update changes too.
fn in_the_way(checkout: &Path, from: &str, to: &str) -> Result<Vec<String>, ReviewError> {
    let changed = changed_between(checkout, Some(from), to)?;
    let uncommitted = status(
        checkout,
        &Limits {
            status_entries: usize::MAX,
            ..Limits::default()
        },
    )?;

    Ok(changed.intersection(&uncommitted).cloned().collect())
}
