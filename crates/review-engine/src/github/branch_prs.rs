//! The pull request of a branch under its own name, whatever its state. No
//! chat or link is involved: the branch alone says which it is.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use vertebrae_github::{
    BranchPullRequest, GitHubError, PullRequestMerge, PullRequestText, RepoRef,
};
use vertebrae_worktree_changes::git;

use super::{
    git_context::{context_of, push_remote_candidates, WorktreeGitContext},
    GithubFailure, GithubPrState, GithubPullRequest, PrLookup,
};
use crate::review_story::ReviewStoryPr;

/// A branch whose pull request to find.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PrBranch {
    pub name: String,
    /// The remote it is on; none for where Git would push it.
    pub remote: Option<String>,
    /// The pull request it is known to be for, which is then not looked for.
    pub pr: Option<ReviewStoryPr>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BranchPr {
    /// The branch cannot have one here, and why.
    NotApplicable {
        reason: String,
    },
    None,
    Found {
        host: String,
        pr: Box<GithubPullRequest>,
        /// The commit it had on GitHub when this was read.
        head: String,
        /// Set once it was merged.
        merged: Option<BranchMerge>,
    },
    Failed {
        failure: GithubFailure,
    },
}

/// The merge of a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct BranchMerge {
    pub at: String,
    /// The commit its base had before.
    pub base: String,
}

impl From<PullRequestMerge> for BranchMerge {
    fn from(merge: PullRequestMerge) -> Self {
        Self {
            at: merge.at,
            base: merge.base_oid,
        }
    }
}

type Listed = Result<HashMap<String, Vec<BranchPullRequest>>, GitHubError>;

/// The remote a branch is published to under its own name.
pub fn publishing_remote(repo: &git2::Repository, branch: &str) -> Option<String> {
    let remotes = repo.remotes().ok()?;
    let names: Vec<&str> = remotes.iter().flatten().flatten().collect();

    push_remote_candidates(repo, branch)
        .into_iter()
        .find(|wanted| names.contains(&wanted.as_str()))
        .or_else(|| names.first().map(|&name| name.to_owned()))
}

/// The pull request of each branch, in the order asked.
pub async fn branch_prs<L: PrLookup>(
    root: PathBuf,
    branches: Vec<PrBranch>,
    lookup: &L,
) -> Result<Vec<BranchPr>, GithubFailure> {
    let (branches, contexts) = tokio::task::spawn_blocking(move || {
        let repo = git::repository(&root).map_err(|error| error.to_string())?;
        let contexts: Vec<_> = branches
            .iter()
            .map(|branch| {
                let remote = branch
                    .remote
                    .clone()
                    .or_else(|| publishing_remote(&repo, &branch.name));
                context_of(&repo, &branch.name, None, remote.as_deref())
            })
            .collect();
        Ok::<_, String>((branches, contexts))
    })
    .await
    .map_err(|error| GithubFailure::other(format!("Git context task failed: {error}")))?
    .map_err(GithubFailure::other)?;

    let mut asked: Vec<(RepoRef, Vec<String>)> = Vec::new();
    for (branch, context) in branches.iter().zip(&contexts) {
        let (None, Ok(context)) = (&branch.pr, context) else {
            continue;
        };
        for repo in &context.github_remotes {
            match asked.iter_mut().find(|(known, _)| known == repo) {
                Some((_, names)) if names.contains(&branch.name) => {}
                Some((_, names)) => names.push(branch.name.clone()),
                None => asked.push((repo.clone(), vec![branch.name.clone()])),
            }
        }
    }
    let listed: Vec<(&RepoRef, Listed)> = futures::future::join_all(
        asked
            .iter()
            .map(|(repo, names)| async move { (repo, lookup.prs_of_branches(repo, names).await) }),
    )
    .await;

    Ok(
        futures::future::join_all(branches.iter().zip(contexts).map(|(branch, context)| {
            let listed = &listed;
            async move {
                match (context, &branch.pr) {
                    (Err(none), _) => BranchPr::NotApplicable {
                        reason: none.reason,
                    },
                    (Ok(context), Some(pr)) => known(&context, pr, lookup).await,
                    (Ok(context), None) => chosen(&context, listed),
                }
            }
        }))
        .await,
    )
}

/// What a branch's pull request says it is for, read from GitHub.
pub async fn pr_text<L: PrLookup>(
    root: PathBuf,
    branch: String,
    pr: &ReviewStoryPr,
    lookup: &L,
) -> Result<PullRequestText, GithubFailure> {
    let context = tokio::task::spawn_blocking(move || {
        let repo = git::repository(&root).map_err(|error| error.to_string())?;
        let remote = publishing_remote(&repo, &branch);
        context_of(&repo, &branch, None, remote.as_deref()).map_err(|none| none.reason)
    })
    .await
    .map_err(|error| GithubFailure::other(format!("Git context task failed: {error}")))?
    .map_err(GithubFailure::other)?;
    let repo = context.remote(Some(&format!("{}/{}", pr.owner, pr.repo)))?;

    Ok(lookup.pull_request_text(repo, u64::from(pr.number)).await?)
}

/// The pull request a branch is known to be for.
async fn known<L: PrLookup>(
    context: &WorktreeGitContext,
    pr: &ReviewStoryPr,
    lookup: &L,
) -> BranchPr {
    let read = async {
        let repo = context.remote(Some(&format!("{}/{}", pr.owner, pr.repo)))?;
        let number = u64::from(pr.number);
        let read = lookup
            .checks(repo, &[number])
            .await?
            .pull_requests
            .remove(&number)
            .unwrap_or_else(|| {
                Err(GitHubError::NotFound {
                    message: format!("Pull request #{number} not found"),
                })
            })?;

        Ok(BranchPr::Found {
            host: repo.host.clone(),
            pr: Box::new(GithubPullRequest::from_summary(
                &repo.owner,
                &repo.repo,
                &read.pull_request,
            )?),
            head: read.head_sha,
            merged: read.merged.map(BranchMerge::from),
        })
    };

    read.await
        .unwrap_or_else(|failure| BranchPr::Failed { failure })
}

/// The branch's own pull request: one from a fork's branch of the same name
/// is not. An open one goes before any other, then the last updated.
fn chosen(context: &WorktreeGitContext, listed: &[(&RepoRef, Listed)]) -> BranchPr {
    let mut failure = None;
    let mut own = Vec::new();
    for repo in &context.github_remotes {
        match listed.iter().find(|(asked, _)| *asked == repo) {
            Some((_, Ok(prs))) => own.extend(
                prs.get(&context.branch)
                    .into_iter()
                    .flatten()
                    .filter(|pr| {
                        pr.summary
                            .head_repo
                            .as_deref()
                            .is_some_and(|head| context.head_repo.is_named(head))
                    })
                    .map(|pr| (repo, pr)),
            ),
            Some((_, Err(error))) => {
                failure.get_or_insert_with(|| GithubFailure::from(error.clone()));
            }
            None => {}
        }
    }

    let best = own.into_iter().max_by_key(|(_, pr)| {
        let state = GithubPrState::from(pr.summary.state);
        let open = matches!(state, GithubPrState::Open | GithubPrState::Draft);
        (open, pr.summary.updated_at.clone(), pr.summary.number)
    });
    match (best, failure) {
        (Some((repo, pr)), _) => {
            match GithubPullRequest::from_summary(&repo.owner, &repo.repo, &pr.summary) {
                Ok(found) => BranchPr::Found {
                    host: repo.host.clone(),
                    pr: Box::new(found),
                    head: pr.head_oid.clone(),
                    merged: pr.merged.clone().map(BranchMerge::from),
                },
                Err(failure) => BranchPr::Failed { failure },
            }
        }
        (None, Some(failure)) => BranchPr::Failed { failure },
        (None, None) => BranchPr::None,
    }
}
