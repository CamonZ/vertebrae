//! Notices when a reviewed branch or its files move, and has the review
//! brought up to date.
//!
//! Commits, rebases, base updates and worktrees that come or go are polled
//! for: each look reads a few refs per project. Edits come from the file
//! watcher a chat's Files section uses.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;
use vertebrae_chat_runtime::store::ReviewRecord;
use vertebrae_chat_runtime::worktree_watch::{Subscription, subscribe};
use vertebrae_worktree_changes::checkouts::{Checkout, Checkouts, commit_of};

use super::{BranchReviewChange, ReviewError, ReviewService, blocking};

pub(super) const POLL: Duration = Duration::from_secs(3);
/// Edits within this window make one revision, also while files keep
/// changing.
pub(super) const EDITS: Duration = Duration::from_secs(3);
/// How long to leave a review alone after it could not be brought up to date.
const RETRY: Duration = Duration::from_secs(60);

/// What a review's revision depends on, apart from file contents.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Position {
    checkout: Option<Checkout>,
    head: Option<String>,
    base: Option<String>,
}

#[derive(Default)]
struct Watched {
    /// Where the review was when it was last brought up to date.
    position: Option<Position>,
    not_before: Option<Instant>,
    files: Option<(PathBuf, Subscription)>,
}

/// Reviews whose files changed.
#[derive(Default)]
pub(super) struct Edited {
    reviews: Mutex<HashSet<String>>,
    any: Notify,
}

impl Edited {
    pub(super) fn add(&self, review_id: &str) {
        self.set().insert(review_id.to_owned());
        self.any.notify_one();
    }

    fn take(&self, review_id: &str) -> bool {
        self.set().remove(review_id)
    }

    fn set(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.reviews.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Watch every review, looking at least each `poll`. File edits are
/// gathered for `edits` before a look.
pub(super) async fn watch(service: Arc<ReviewService>, poll: Duration, edits: Duration) {
    service.settle_edits().await;
    Watcher::new(service, edits).run(poll).await;
}

pub(super) struct Watcher {
    service: Arc<ReviewService>,
    edits: Duration,
    pub(super) edited: Arc<Edited>,
    watched: HashMap<String, Watched>,
}

impl Watcher {
    pub(super) fn new(service: Arc<ReviewService>, edits: Duration) -> Self {
        Self {
            service,
            edits,
            edited: Arc::default(),
            watched: HashMap::new(),
        }
    }

    pub(super) async fn run(mut self, poll: Duration) {
        loop {
            self.look().await;
            tokio::select! {
                () = tokio::time::sleep(poll) => {}
                () = self.edited.any.notified() => {}
            }
        }
    }

    /// Bring every review whose branch moved or whose files were edited up
    /// to date.
    pub(super) async fn look(&mut self) {
        let store = self.service.store.clone();
        let reviews = match blocking(move || store.reviews(None)).await {
            Ok(reviews) => reviews,
            Err(error) => {
                tracing::warn!(%error, "reviews not read");
                return;
            }
        };
        self.watched
            .retain(|id, _| reviews.iter().any(|review| review.id == *id));

        let mut projects: HashMap<String, Vec<ReviewRecord>> = HashMap::new();
        for review in reviews {
            projects
                .entry(review.project_id.clone())
                .or_default()
                .push(review);
        }
        for (project_id, reviews) in projects {
            if let Err(error) = self.look_at(&project_id, reviews).await {
                tracing::debug!(%error, project_id, "project's reviews not watched");
            }
        }
    }

    async fn look_at(
        &mut self,
        project_id: &str,
        reviews: Vec<ReviewRecord>,
    ) -> Result<(), ReviewError> {
        let main = self.service.main_checkout(project_id).await?;
        let root = main.clone();
        let positions = blocking(move || {
            let checkouts = Checkouts::read(&root)?;
            reviews
                .into_iter()
                .map(|review| Ok((position(&root, &checkouts, &review)?, review)))
                .collect::<Result<Vec<_>, ReviewError>>()
        })
        .await?;

        for (position, review) in positions {
            self.follow(&main, review, position).await;
        }

        Ok(())
    }

    async fn follow(&mut self, main: &Path, review: ReviewRecord, position: Position) {
        let watched = self.watched.entry(review.id.clone()).or_default();
        if watched.not_before.is_some_and(|at| Instant::now() < at) {
            return;
        }
        // Before reading the files, so no edit falls in between.
        let path = position.checkout.as_ref().map(|checkout| &checkout.path);
        let watching = watch_files(watched, path, &review.id, &self.edited, self.edits).await;

        let moved = watched.position.as_ref() != Some(&position);
        let edited = self.edited.set().contains(&review.id);
        if !(moved || edited || !watching) {
            return;
        }
        // Its turn is taken while it opens or goes; look again next time.
        let locks = &self.service.locks;
        let Some(_turn) = locks.turn_now(&review.project_id, &review.branch) else {
            return;
        };
        self.edited.take(&review.id);

        match self.service.bring_up_to_date(main, &review.id).await {
            Ok(revised) => {
                let before = watched.position.replace(position);
                let (before, now) = (before.map(|at| at.checkout), watched.position.as_ref());
                let relocated =
                    before.is_some_and(|before| now.is_some_and(|now| now.checkout != before));
                if relocated && !revised {
                    self.service.changed(&review, BranchReviewChange::Updated);
                }
                // Edits go unnoticed: look for them now and then instead.
                watched.not_before = (!watching).then(|| Instant::now() + RETRY);
            }
            Err(error) => {
                tracing::warn!(%error, review = review.id, "review not brought up to date");
                watched.position = None;
                watched.not_before = Some(Instant::now() + RETRY);
            }
        }
    }
}

impl ReviewService {
    /// Whether the review got a new revision. The caller holds its turn.
    async fn bring_up_to_date(&self, main: &Path, review_id: &str) -> Result<bool, ReviewError> {
        let (store, id) = (self.store.clone(), review_id.to_owned());
        let Some(review) = blocking(move || store.review(&id)).await? else {
            return Ok(false);
        };
        let number = review.revision.number;

        Ok(self.refresh_in_turn(main, review).await?.revision.number != number)
    }
}

fn position(
    main: &Path,
    checkouts: &Checkouts,
    review: &ReviewRecord,
) -> Result<Position, ReviewError> {
    Ok(Position {
        checkout: checkouts.of(&review.branch).cloned(),
        head: commit_of(main, &format!("refs/heads/{}", review.branch))?,
        base: commit_of(main, &review.base)?,
    })
}

/// Watch the files at `path`, and no longer those anywhere else. False when
/// they cannot be watched.
async fn watch_files(
    watched: &mut Watched,
    path: Option<&PathBuf>,
    review_id: &str,
    edited: &Arc<Edited>,
    window: Duration,
) -> bool {
    if watched.files.as_ref().map(|(path, _)| path) == path {
        return true;
    }
    watched.files = None;
    let Some(path) = path else {
        return true;
    };

    let (edited, id) = (Arc::clone(edited), review_id.to_owned());
    match subscribe(path, window, move || edited.add(&id)).await {
        Ok(subscription) => {
            watched.files = Some((path.clone(), subscription));
            true
        }
        Err(error) => {
            tracing::warn!(error, path = %path.display(), "review files not watched");
            false
        }
    }
}
