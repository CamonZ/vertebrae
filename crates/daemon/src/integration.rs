//! The integration branch of each checkout, as its remote has it now, and
//! where the checkout stands against it.
//!
//! Fetching changes nothing a developer works with: not a branch, `HEAD`, the
//! index, a file or a tag. It does not move `refs/remotes` either, as that
//! would tell `git push --force-with-lease` that the new commits were seen.
//! The tip is kept by a ref of its own under `refs/vertebrae/integration`.
//!
//! `model/IntegrationFetch.tla` models who may use which fetch.

use std::collections::HashMap;
use std::fs::File;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Utc};
use tokio::time::Instant;
use vertebrae_worktree_changes::checkouts::is_branch_name;
pub use vertebrae_worktree_changes::integration::{PR_TARGET, Relation};
use vertebrae_worktree_changes::integration::{Target, has_commit, relation, relation_of, target};

use crate::git;

/// How old a fetch may be before the remote is asked again.
pub(crate) const FETCH_INTERVAL: Duration = Duration::from_secs(300);

const ASK_LIMIT: Duration = Duration::from_secs(30);
const FETCH_LIMIT: Duration = Duration::from_secs(120);

/// The tip of an integration branch, which is in the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tip {
    pub remote: String,
    pub branch: String,
    pub revision: String,
    /// The remote had this tip then, or later.
    pub at: DateTime<Utc>,
}

/// Where a checkout's commit stands against the last tip fetched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Position {
    pub tip: Tip,
    pub head: String,
    pub relation: Relation,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unknown {
    #[error("the integration branch cannot be told: {0}")]
    NoTarget(String),
    #[error("the integration branch could not be fetched: {0}")]
    NotFetched(String),
    #[error("the checkout cannot be compared: {0}")]
    NotCompared(String),
}

pub type Freshness = Result<Position, Unknown>;

/// A commit, and how it relates to the tip if the repository has it.
pub type Compared = (String, Result<Option<Relation>, Unknown>);

/// Fetches the integration branches of this machine's checkouts, one at a
/// time for each repository and remote, also among several daemons.
#[derive(Default)]
pub struct IntegrationBranches {
    fetches: Mutex<HashMap<Target, Arc<Fetches>>>,
}

type Fetches = tokio::sync::Mutex<Option<Fetch>>;

struct Fetch {
    started: Instant,
    outcome: Result<Tip, Unknown>,
}

impl IntegrationBranches {
    /// The tip the remote has now, for work that is to start from it. Nothing
    /// fetched before this call is used, so an error means that no such work
    /// can start.
    pub async fn fetch(&self, checkout: &Path) -> Result<Tip, Unknown> {
        self.tip(checkout, Duration::ZERO).await
    }

    /// Where the checkout stands now against a tip fetched at most `max_age`
    /// ago. Once a fetch failed that is unknown, whatever was fetched before.
    pub async fn freshness(&self, checkout: &Path, max_age: Duration) -> Freshness {
        let tip = self.tip(checkout, max_age).await?;

        let (root, revision) = (checkout.to_owned(), tip.revision.clone());
        let (head, relation) = blocking(move || relation(&root, &revision))
            .await
            .map_err(Unknown::NotCompared)?;

        Ok(Position {
            tip,
            head,
            relation,
        })
    }

    /// Where `commits`, which other checkouts are at, stand against a tip
    /// fetched at most `max_age` ago. Each is compared on its own: `None` is a
    /// commit this repository does not have.
    pub async fn compare(
        &self,
        checkout: &Path,
        commits: Vec<String>,
        max_age: Duration,
    ) -> Result<(Tip, Vec<Compared>), Unknown> {
        let tip = self.tip(checkout, max_age).await?;

        let (root, revision) = (checkout.to_owned(), tip.revision.clone());
        let compared = blocking(move || {
            let compared = commits.into_iter().map(|commit| {
                let relation = relation_of(&root, &commit, &revision)
                    .map_err(|error| Unknown::NotCompared(error.to_string()));
                (commit, relation)
            });
            Ok(compared.collect())
        })
        .await
        .map_err(Unknown::NotCompared)?;

        Ok((tip, compared))
    }

    async fn tip(&self, checkout: &Path, max_age: Duration) -> Result<Tip, Unknown> {
        let asked = Instant::now();
        let root = checkout.to_owned();
        let target = blocking(move || target(&root))
            .await
            .map_err(Unknown::NoTarget)?;

        let fetches = {
            let mut all = self.fetches.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(all.entry(target.clone()).or_default())
        };
        let mut last = fetches.lock().await;
        if let Some(fetch) = &*last
            && fetch.started + max_age > asked
        {
            return fetch.outcome.clone();
        }

        // Git fails one of two fetches that move the same ref. The mutex only
        // knows this process, and not that two targets can be one branch.
        // Git does not inherit this lock: a fetch that hangs after its daemon
        // was killed must not hold up every later one.
        let _lock = lock(&target).await.map_err(Unknown::NotFetched)?;
        let started = Instant::now();
        let outcome = fetch(checkout, &target).await.map_err(Unknown::NotFetched);
        *last = Some(Fetch {
            started,
            outcome: outcome.clone(),
        });

        outcome
    }
}

async fn lock(target: &Target) -> Result<File, String> {
    let directory = target.repository.join("vertebrae/integration");

    git::lock(&directory, &target.remote.replace('/', "%2F"))
        .await
        .map_err(|error| format!("the fetch cannot be locked: {error}"))
}

async fn fetch(checkout: &Path, target: &Target) -> Result<Tip, String> {
    let remote = &target.remote;
    let at = Utc::now();
    let asked_for = match &target.branch {
        Some(branch) => format!("refs/heads/{branch}"),
        None => "HEAD".to_owned(),
    };
    let args = ["ls-remote", "--symref", "--", remote, &asked_for];
    let listed = git::output(checkout, ASK_LIMIT, args).await?;
    let (branch, revision) = listed_tip(&listed, &asked_for)
        .ok_or_else(|| format!("{remote} has no branch at {asked_for}"))?;

    // One name for each branch: `a` and `a/b` cannot both be refs.
    let kept = format!("{remote}/{branch}").replace('/', "%2F");
    let refspec = format!("+refs/heads/{branch}:refs/vertebrae/integration/{kept}");
    let args = [
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-prune",
        "--no-write-fetch-head",
        "--no-recurse-submodules",
        "--no-auto-maintenance",
        // Without this git also moves the branch in `refs/remotes`.
        "--refmap=",
        "--",
        remote,
        &refspec,
    ];
    git::run(checkout, FETCH_LIMIT, args).await?;

    let (root, id) = (checkout.to_owned(), revision.to_owned());
    if !blocking(move || has_commit(&root, &id)).await? {
        return Err(format!("{branch} was rewritten while it was fetched"));
    }

    Ok(Tip {
        remote: remote.clone(),
        branch: branch.to_owned(),
        revision: revision.to_owned(),
        at,
    })
}

/// The branch and commit that `git ls-remote --symref` lists for `name`. It
/// also lists refs that only end in that name.
fn listed_tip<'a>(listed: &'a str, name: &'a str) -> Option<(&'a str, &'a str)> {
    let mut values = listed
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(_, listed)| *listed == name)
        .map(|(value, _)| value);

    let first = values.next()?;
    let (reference, commit) = match first.strip_prefix("ref: ") {
        Some(reference) => (reference, values.next()?),
        None => (name, first),
    };
    // The remote says what it likes, and this becomes part of a refspec.
    let branch = reference.strip_prefix("refs/heads/")?;
    is_branch_name(branch).then_some((branch, commit))
}

pub(crate) async fn blocking<T: Send + 'static>(
    read: impl FnOnce() -> Result<T, vertebrae_worktree_changes::git::GitError> + Send + 'static,
) -> Result<T, String> {
    match tokio::task::spawn_blocking(read).await {
        Ok(result) => result.map_err(|error| error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_ref_asked_for_is_the_tip() {
        let listed = "ref: refs/heads/develop\tHEAD\n1111\tHEAD\n\
                      ref: refs/heads/old\trefs/remotes/up/HEAD\n2222\trefs/remotes/up/HEAD\n";
        assert_eq!(listed_tip(listed, "HEAD"), Some(("develop", "1111")));

        let listed = "2222\trefs/heads/refs/heads/a/b\n1111\trefs/heads/a/b\n";
        let tip = Some(("a/b", "1111"));
        assert_eq!(listed_tip(listed, "refs/heads/a/b"), tip);

        for listed in [
            "",
            "1111\tHEAD\n",
            "ref: refs/heads/main\tHEAD\n",
            "ref: refs/heads/*\tHEAD\n1111\tHEAD\n",
            "ref: refs/heads/a:refs/heads/main\tHEAD\n1111\tHEAD\n",
        ] {
            assert_eq!(listed_tip(listed, "HEAD"), None, "{listed:?}");
        }
    }
}
