//! What a merged branch's review shows. Git's history tells most merges;
//! its pull request tells the rest, and which commits to fetch for one that
//! is gone.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::DateTime;
use futures::future::BoxFuture;
use vertebrae_chat_runtime::store::{LocalChatStore, ReviewRecord, StoredMerge};
use vertebrae_review_engine::github::{
    BranchPr, PrBranch, PrLookup, branch_prs, publishing_remote,
};
use vertebrae_worktree_changes::capture::Capture;
use vertebrae_worktree_changes::checkouts;
use vertebrae_worktree_changes::git::repository;
use vertebrae_worktree_changes::merged::{self, Before, Merge, Told};

use super::error::{ReviewError, blocking};
use super::{OpenReviewRequest, ReviewService, checkout};

/// Asks for the pull request of a branch of the repository at a path; none
/// when it could not be asked.
pub type FindPr =
    Arc<dyn Fn(PathBuf, PrBranch) -> BoxFuture<'static, Option<BranchPr>> + Send + Sync>;

/// Ask the GitHub `lookup` gives.
pub fn find_through<L: PrLookup + Send + 'static>(lookup: fn() -> L) -> FindPr {
    Arc::new(move |root, branch| {
        Box::pin(async move {
            branch_prs(root, vec![branch], &lookup())
                .await
                .inspect_err(|failure| {
                    tracing::debug!(reason = failure.message, "pull request not looked up");
                })
                .ok()?
                .pop()
        })
    })
}

/// A pull request that was merged.
#[derive(Debug, Clone)]
pub(super) struct MergedPr {
    number: u32,
    /// The branch it was merged into.
    into: String,
    told: Told,
}

impl MergedPr {
    fn of(found: &BranchPr) -> Option<Self> {
        let BranchPr::Found {
            pr,
            head,
            merged: Some(merge),
            ..
        } = found
        else {
            return None;
        };

        Some(Self {
            number: pr.number,
            into: pr.base_ref.clone(),
            told: Told {
                head: head.clone(),
                base: merge.base.clone(),
                at: DateTime::parse_from_rfc3339(&merge.at)
                    .ok()
                    .map(|at| at.timestamp()),
            },
        })
    }

    /// Whether `base`, a full ref name, is the branch it was merged into.
    fn is_into(&self, base: &str) -> bool {
        let name = base.strip_prefix("refs/heads/").or_else(|| {
            let (_, name) = base.strip_prefix("refs/remotes/")?.split_once('/')?;
            Some(name)
        });

        name == Some(self.into.as_str())
    }
}

/// What the review's branch holds now, unless what is shown still holds, and
/// whether what is stored of its merge changed.
pub(super) fn read(
    store: &LocalChatStore,
    main: &Path,
    checkout: Option<&Path>,
    review: &ReviewRecord,
    told: Option<&MergedPr>,
) -> Result<(Option<Capture>, bool), ReviewError> {
    let stored = store.review_merge(&review.id)?;
    let known = match &stored {
        Some(StoredMerge::Known(merge)) => Some(merge),
        _ => None,
    };
    let heard = match told {
        Some(pr) => merged::heard(main, &review.branch, &review.base, &pr.told, known)?,
        None => None,
    };
    let own = store
        .review_revisions(&review.id)?
        .into_iter()
        .rev()
        .map(|revision| revision.capture)
        .find(|held| held.merge_base != held.head);
    let shown = &review.revision.capture;
    let before = Before {
        merge: heard.as_ref().or(known),
        shown: Some(shown),
        own: own.as_ref(),
    };
    let now = merged::read(main, checkout, &review.branch, &review.base, before)?;

    let shows = now.capture.as_ref().unwrap_or(shown);
    let is_empty = shows.tip() == shows.merge_base && shows.omitted.is_empty();
    let merge = match (now.merge, told) {
        (Some(merge), _) => Some(StoredMerge::Known(merge)),
        (None, Some(pr)) if is_empty => Some(StoredMerge::Missing {
            shown: shows.head.clone(),
            at: pr.told.at,
        }),
        (None, _) => stored
            .clone()
            .filter(|stored| matches!(stored, StoredMerge::Missing { .. })),
    };
    let changed = merge != stored;
    if changed {
        store.set_review_merge(&review.id, merge.as_ref())?;
    }

    Ok((now.capture, changed))
}

impl ReviewService {
    /// Bring the reviews of merged branches up to date with what GitHub just
    /// said of them.
    pub(super) fn learn_merges(
        self: &Arc<Self>,
        project_id: &str,
        branches: &[PrBranch],
        found: &[BranchPr],
    ) {
        let merged: Vec<(String, MergedPr)> = branches
            .iter()
            .zip(found)
            .filter_map(|(branch, found)| Some((branch.name.clone(), MergedPr::of(found)?)))
            .collect();
        if merged.is_empty() {
            return;
        }

        let (service, project_id) = (Arc::clone(self), project_id.to_owned());
        tokio::spawn(async move {
            for (branch, pr) in merged {
                if let Err(error) = service.learn_merge(&project_id, &branch, pr).await {
                    tracing::warn!(%error, branch, "merge of a reviewed branch not followed");
                }
            }
        });
    }

    async fn learn_merge(
        &self,
        project_id: &str,
        branch: &str,
        pr: MergedPr,
    ) -> Result<(), ReviewError> {
        let (store, project, name) = (self.store.clone(), project_id.to_owned(), branch.to_owned());
        let Some(review) = blocking(move || store.review_of_branch(&project, &name)).await? else {
            return Ok(());
        };
        // Most are known, and need not wait for their turn.
        if !self.is_news(&review, &pr).await? {
            return Ok(());
        }
        let (review, _turn) = self.in_turn(review.id).await?;
        let main = self.main_checkout(project_id).await?;

        self.learn_in_turn(&main, review, pr).await.map(drop)
    }

    async fn is_news(&self, review: &ReviewRecord, pr: &MergedPr) -> Result<bool, ReviewError> {
        if !pr.is_into(&review.base) {
            return Ok(false);
        }
        let (store, id) = (self.store.clone(), review.id.clone());
        let stored = blocking(move || store.review_merge(&id)).await?;

        Ok(match stored {
            Some(StoredMerge::Known(merge)) => {
                let is_same = review.merged.is_some() || merge.head == pr.told.head;
                !is_same || (merge.at.is_none() && pr.told.at.is_some())
            }
            _ => true,
        })
    }

    /// The caller holds the branch's turn.
    async fn learn_in_turn(
        &self,
        main: &Path,
        review: ReviewRecord,
        pr: MergedPr,
    ) -> Result<ReviewRecord, ReviewError> {
        if !self.is_news(&review, &pr).await? {
            return Ok(review);
        }
        if let Err(reason) = fetch(main, &review.branch, &pr.told).await? {
            tracing::info!(reason, review = review.id, "merged commits not fetched");
        }

        self.refresh_told(main, review, Some(pr)).await
    }

    /// A review that shows nothing may be of a merged branch: ask GitHub
    /// before it says there are no changes. The caller holds the branch's
    /// turn.
    pub(super) async fn ask_if_empty(&self, main: &Path, review: ReviewRecord) -> ReviewRecord {
        let is_explained = review
            .merged
            .as_ref()
            .is_some_and(|merge| !merge.commits_missing);
        if review.revision.chunk_count > 0 || is_explained {
            return review;
        }
        let asked = PrBranch {
            name: review.branch.clone(),
            remote: None,
            pr: review.pr.clone(),
        };
        let found = (self.find_pr)(main.to_owned(), asked).await;
        let Some(pr) = found.as_ref().and_then(MergedPr::of) else {
            return review;
        };

        match self.learn_in_turn(main, review.clone(), pr).await {
            Ok(learned) => learned,
            Err(error) => {
                tracing::warn!(%error, review = review.id, "merge not followed");
                review
            }
        }
    }

    /// The base and the merge to review a branch by that is nowhere any more;
    /// `None` when nothing tells it was merged.
    pub(super) async fn merge_of_gone(
        &self,
        main: &Path,
        request: &OpenReviewRequest,
        base: String,
    ) -> Result<Option<(String, Merge)>, ReviewError> {
        let (root, branch, into) = (main.to_owned(), request.branch.clone(), base.clone());
        // Fetched before it was deleted there.
        let kept = blocking(move || kept_merge(&root, &branch, &into)).await?;

        match kept {
            Some(merge) => Ok(Some((base, merge))),
            None => self.merged_on_github(main, request, base).await,
        }
    }

    async fn merged_on_github(
        &self,
        main: &Path,
        request: &OpenReviewRequest,
        base: String,
    ) -> Result<Option<(String, Merge)>, ReviewError> {
        let asked = PrBranch {
            name: request.branch.clone(),
            remote: request.remote.clone(),
            pr: request.pr.clone(),
        };
        let found = (self.find_pr)(main.to_owned(), asked).await;
        let Some(pr) = found.as_ref().and_then(MergedPr::of) else {
            return Ok(None);
        };
        let base = match (&request.base, pr.is_into(&base)) {
            (None, false) => base_of(main, &request.branch, &pr.into)
                .await?
                .unwrap_or(base),
            _ => base,
        };

        let missing = |reason: &str| {
            ReviewError::NotFound(format!(
                "{} was merged in pull request #{}, but its commits cannot be found: {reason}",
                request.branch, pr.number
            ))
        };
        if let Err(reason) = fetch(main, &request.branch, &pr.told).await? {
            return Err(missing(&reason));
        }
        let (root, branch, into, told) = (
            main.to_owned(),
            request.branch.clone(),
            base.clone(),
            pr.told.clone(),
        );
        let merge = blocking(move || merged::heard(&root, &branch, &into, &told, None)).await?;

        merge
            .map(|merge| Some((base, merge)))
            .ok_or_else(|| missing("nothing tells what they were based on"))
    }
}

/// The merge of a branch that is still noted for a remote.
fn kept_merge(main: &Path, branch: &str, base: &str) -> Result<Option<Merge>, ReviewError> {
    for remote in checkouts::branch_sources(main, branch)?.fetched {
        let noted = format!("refs/remotes/{remote}/{branch}");
        let Some(commit) = checkouts::commit_of(main, &noted)? else {
            continue;
        };
        if let Some(merge) = merged::landed(main, &commit, base)? {
            return Ok(Some(merge));
        }
    }

    Ok(None)
}

/// The ref of the branch a pull request was merged into, on its remote or
/// here.
async fn base_of(main: &Path, branch: &str, into: &str) -> Result<Option<String>, ReviewError> {
    let (main, branch, into) = (main.to_owned(), branch.to_owned(), into.to_owned());
    blocking(move || {
        let remote = publishing_remote(&repository(&main)?, &branch);
        let names = remote
            .map(|remote| format!("refs/remotes/{remote}/{into}"))
            .into_iter()
            .chain([format!("refs/heads/{into}")]);
        for name in names {
            if checkouts::commit_of(&main, &name)?.is_some() {
                return Ok(Some(name));
            }
        }
        Ok::<_, ReviewError>(None)
    })
    .await
}

/// Get the commits `told` names that are not here. The inner error is why its
/// head could not be had; without the base's commit Git may still tell.
async fn fetch(main: &Path, branch: &str, told: &Told) -> Result<Result<(), String>, ReviewError> {
    let (root, branch, commits) = (
        main.to_owned(),
        branch.to_owned(),
        [told.base.clone(), told.head.clone()],
    );
    let (missing, remote) = blocking(move || {
        let mut missing = Vec::new();
        for commit in commits {
            if !merged::has_commit(&root, &commit)? {
                missing.push(commit);
            }
        }
        Ok::<_, ReviewError>((missing, publishing_remote(&repository(&root)?, &branch)))
    })
    .await?;

    let mut outcome = Ok(());
    for commit in missing {
        let fetched = match &remote {
            Some(remote) => checkout::fetch_commit(main, remote, &commit).await,
            None => Err("this repository has no remote".to_owned()),
        };
        if commit == told.head {
            outcome = fetched;
        } else if let Err(reason) = fetched {
            tracing::debug!(reason, commit, "base of a merge not fetched");
        }
    }

    Ok(outcome)
}
