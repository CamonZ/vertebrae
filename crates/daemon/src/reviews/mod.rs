//! Reviews of branches: the only writer of the review store.
//!
//! A review names a project's branch. Opening one checks the branch out, and
//! a revision records what the branch held, uncommitted work included, each
//! time it moves. Snapshots are kept from `git gc` by refs under
//! `refs/vertebrae/reviews/<review>/<revision>`.
//!
//! Changes to one branch's review happen one at a time, and run to the end
//! even when the caller stops waiting, so none is left half done.

mod branches;
mod checkout;
mod discussions;
mod edits;
mod error;
mod findings;
mod git;
mod intent;
mod locks;
mod merges;
mod remote;
mod stories;
mod tickets;
mod watcher;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{SecondsFormat, TimeDelta, Utc};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use specta::Type;
use tokio::sync::broadcast;
use uuid::Uuid;
use vertebrae_chat_intelligence::association::get_main_chat_worktree;
use vertebrae_chat_runtime::store::{
    LocalChatStore, NewReview, NewReviewDiscussion, NewRevision, ReviewDiscussionAnchor,
    ReviewEditRecord, ReviewRecord, ReviewRevision, StoredMerge, new_review_discussion_id,
};
use vertebrae_chat_runtime::worktree_turns::WorktreeTurns;
use vertebrae_review_engine::review_story::ReviewStoryPr;
use vertebrae_worktree_changes::capture::{self, Capture};
use vertebrae_worktree_changes::checkouts::{self, Checkout, Checkouts};
use vertebrae_worktree_changes::chunks::{ChangeChunk, changes, chunks};
use vertebrae_worktree_changes::comparison::WorktreeChanges;
use vertebrae_worktree_changes::git::{GitError, Limits, repository as git_repository, status};
use vertebrae_worktree_changes::merged::{self, Before, Merge, Reading};
use vertebrae_worktree_changes::outline::{Outline, outline};

use crate::config::ProjectEntry;

pub use branches::{ReviewBranch, ReviewBranches};
pub use discussions::ReviewDiscussion;
pub use edits::{EditUndo, ReviewEdit};
pub use error::ReviewError;
use error::blocking;
pub use findings::{PlacedFinding, ReviewReport};
pub use intent::ReviewIntent;
use locks::{Locks, Turn};
use merges::MergedPr;
pub use merges::{FindPr, find_through};
pub use remote::{BranchPrs, BranchStanding, BranchUpdate, SyncBranch, UpdateRefusal};
use stories::Writes;
pub use stories::{
    Answer, AskModel, ModelRun, NewStory, ReviewStory, StoryState, StoryStatus, ask_through,
};
pub use tickets::ReviewTicket;

/// Changes a slow subscriber may fall behind by.
pub const EVENT_CAPACITY: usize = 128;
/// How long a replaced revision nothing refers to is kept, so that a review
/// of it still under way can land.
const REPLACED_KEPT: TimeDelta = TimeDelta::hours(2);
/// Uncommitted paths named when a removal is refused.
const PATHS_NAMED: usize = 20;

const EDIT_RUNS: &str = "An edit asked for in a discussion is changing its files.";

/// Finds a configured project by its ID.
pub type Projects = Arc<dyn Fn(&str) -> Option<ProjectEntry> + Send + Sync>;

/// Ends the live session of a conversation, given its ID, if it has one.
pub type EndConversation = Arc<dyn Fn(String) -> BoxFuture<'static, ()> + Send + Sync>;

/// A project whose branches are reviewed.
#[derive(Debug, Clone)]
struct Project {
    /// The slug it is registered as, which names its worktrees.
    slug: String,
    /// The directory it is configured at, which holds the main checkout or
    /// is it.
    root: PathBuf,
    main: PathBuf,
}

/// The branch to review. `remote`, `base`, `ticket_id` and `pr` only matter
/// to a new review, and `story` to one without a story.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct OpenReviewRequest {
    pub branch: String,
    /// The remote to take the branch from when it is not local.
    #[serde(default)]
    #[specta(optional)]
    pub remote: Option<String>,
    /// The ref to compare with; the repository's default branch without one.
    #[serde(default)]
    #[specta(optional)]
    pub base: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub ticket_id: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub pr: Option<ReviewStoryPr>,
    /// Start writing its story, without waiting for it.
    #[serde(default)]
    #[specta(optional)]
    pub story: Option<NewStory>,
}

/// Where a review's branch is checked out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReviewWorktree {
    pub path: String,
    /// The project's main checkout, which is never removed.
    pub main: bool,
    /// While a rebase runs, no revision is made.
    pub rebasing: bool,
}

/// A review and where its branch is checked out now, if anywhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BranchReview {
    pub review: ReviewRecord,
    pub worktree: Option<ReviewWorktree>,
    pub story: StoryState,
}

/// A review with its current revision's chunks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BranchReviewDetail {
    pub review: ReviewRecord,
    pub worktree: Option<ReviewWorktree>,
    pub chunks: Vec<ChangeChunk>,
    /// Fingerprints marked reviewed. Some may have no chunk now.
    pub reviewed: Vec<String>,
    /// Oldest first, also those whose lines are gone.
    pub discussions: Vec<ReviewDiscussion>,
    /// The worst first, also those that are closed or whose code is gone.
    pub findings: Vec<PlacedFinding>,
    pub story: StoryState,
    /// The story there is, over `chunks`.
    pub told: Option<ReviewStory>,
}

/// What a revision changes, as its page reads it. A revision's
/// never change.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ReviewChanges {
    /// A checkout to read both sides of a file from, by the comparison's
    /// commits. It need not have the review's branch checked out.
    pub root: String,
    pub changes: WorktreeChanges,
    pub outline: Outline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorktreeRemoval {
    /// The branch has no worktree now, whether or not it had one.
    Removed,
    Refused {
        reason: RemovalRefusal,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RemovalRefusal {
    /// Removing it would lose work; the user may confirm that. `paths` names
    /// the first of `total` files.
    UncommittedWork { paths: Vec<String>, total: u32 },
    /// The project's main checkout.
    MainCheckout,
    /// A rebase is under way in it.
    Rebasing,
    /// Git's own reason, such as a locked worktree.
    Git { message: String },
}

/// Pushed when a review is opened, gets a revision, a worktree, a mark, a
/// discussion or a report, a finding is closed or reopened, its story is begun or ends, or it goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BranchReviewChanged {
    pub project_id: String,
    pub review_id: String,
    pub change: BranchReviewChange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BranchReviewChange {
    Opened,
    Updated,
    Deleted,
}

/// What reviews need of the sessions agents run in.
pub struct Sessions {
    pub end: EndConversation,
    pub ask: AskModel,
    pub turns: WorktreeTurns,
}

pub struct ReviewService {
    store: LocalChatStore,
    projects: Projects,
    find_pr: FindPr,
    sessions: Sessions,
    locks: Locks,
    writes: Writes,
    /// Edits the last daemon did not see the end of.
    unsettled: Mutex<Vec<ReviewEditRecord>>,
    events: broadcast::Sender<BranchReviewChanged>,
}

impl ReviewService {
    pub fn new(
        store: LocalChatStore,
        projects: Projects,
        find_pr: FindPr,
        sessions: Sessions,
        events: broadcast::Sender<BranchReviewChanged>,
    ) -> Arc<Self> {
        stories::interrupt(&store);
        let unsettled = store.unfinished_review_edits().unwrap_or_else(|error| {
            tracing::warn!(%error, "interrupted edits not read");
            Vec::new()
        });
        Arc::new(Self {
            store,
            projects,
            find_pr,
            sessions,
            locks: Locks::default(),
            writes: Writes::default(),
            unsettled: Mutex::new(unsettled),
            events,
        })
    }

    /// Keep every review's current revision up to date until the task ends.
    pub fn spawn_watcher(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(watcher::watch(
            Arc::clone(self),
            watcher::POLL,
            watcher::EDITS,
        ))
    }

    /// The project's review of a branch, made if there is none, with the
    /// branch checked out. A failure leaves nothing behind.
    pub async fn open(
        self: &Arc<Self>,
        project_id: String,
        request: OpenReviewRequest,
    ) -> Result<BranchReview, ReviewError> {
        let service = Arc::clone(self);
        to_the_end(async move { service.open_now(&project_id, request).await }).await
    }

    /// The branch checked out at `directory`, one of the project's checkouts
    /// or the project's own directory.
    pub async fn branch_at(
        &self,
        project_id: &str,
        directory: PathBuf,
    ) -> Result<String, ReviewError> {
        let project = self.project(project_id).await?;

        blocking(move || {
            let shown = directory.display();
            let at = directory.canonicalize().map_err(|error| {
                ReviewError::Unavailable(format!("Worktree {shown} is gone: {error}"))
            })?;
            let checkouts = Checkouts::read(&project.main)?;
            // The project's directory may hold its checkout instead of being it.
            let holds_main = || {
                project.root.canonicalize().is_ok_and(|root| root == at)
                    && git_repository(&at).is_err()
            };
            checkouts
                .at(&at)
                .or_else(|| holds_main().then(|| checkouts.at(&project.main)).flatten())
                .map(str::to_owned)
                .ok_or_else(|| {
                    ReviewError::Invalid(format!(
                        "No branch of this project is checked out at {shown}"
                    ))
                })
        })
        .await
    }

    /// Fails unless the review is one of the project's.
    pub async fn check_project(
        &self,
        project_id: &str,
        review_id: &str,
    ) -> Result<(), ReviewError> {
        let (store, id) = (self.store.clone(), review_id.to_owned());
        let review = blocking(move || known(&store, &id)).await?;
        if review.project_id != project_id {
            return Err(ReviewError::NotFound(format!("No review {review_id}")));
        }

        Ok(())
    }

    async fn open_now(
        self: &Arc<Self>,
        project_id: &str,
        mut request: OpenReviewRequest,
    ) -> Result<BranchReview, ReviewError> {
        let story = request.story.take();
        let branch = request.branch.clone();
        if !checkouts::is_branch_name(&branch) {
            return Err(ReviewError::Invalid(format!("Not a branch name: {branch}")));
        }
        let project = self.project(project_id).await?;
        let _turn = self.locks.turn(project_id, &branch).await;

        let (store, id, name) = (self.store.clone(), project_id.to_owned(), branch);
        let (review, worktree) = match blocking(move || store.review_of_branch(&id, &name)).await? {
            Some(existing) => self.reopen(&project, existing, request.remote).await,
            None => self.create(&project, project_id, request).await?,
        };
        let review = self.ask_if_empty(&project.main, review).await;
        if let (Some(story), Some(worktree)) = (story, &worktree) {
            self.start_story(&project.main, Path::new(&worktree.path), &review, story)
                .await;
        }

        let store = self.store.clone();
        blocking(move || with_story(&store, review, worktree)).await
    }

    /// An existing review opens whatever became of its branch; without a
    /// worktree it says so.
    async fn reopen(
        &self,
        project: &Project,
        review: ReviewRecord,
        remote: Option<String>,
    ) -> (ReviewRecord, Option<ReviewWorktree>) {
        let ready = checkout::ensure(project, &review.branch, remote.as_deref())
            .await
            .inspect_err(|error| {
                tracing::warn!(%error, review = review.id, "review branch not checked out");
            })
            .ok();
        let review = if ready.as_ref().is_some_and(|ready| ready.made.worktree()) {
            self.worktree_changed(&project.main, review).await
        } else {
            self.refresh_or_keep(&project.main, review).await
        };

        (review, ready.map(|ready| worktree(&ready.checkout)))
    }

    async fn create(
        &self,
        project: &Project,
        project_id: &str,
        request: OpenReviewRequest,
    ) -> Result<(ReviewRecord, Option<ReviewWorktree>), ReviewError> {
        let main = project.main.as_path();
        let (root, asked) = (main.to_owned(), request.base.clone());
        let base = blocking(move || {
            checkouts::base_ref(&root, asked.as_deref())?.ok_or_else(|| {
                ReviewError::Invalid(match asked {
                    Some(name) => format!("No base named {name}"),
                    None => "The repository has no default branch; name a base".to_owned(),
                })
            })
        })
        .await?;
        let ready = match checkout::ensure(project, &request.branch, request.remote.as_deref())
            .await
        {
            Err(gone @ ReviewError::NotFound(_)) => {
                // Merged, it has something to show without a checkout.
                let Some((base, merge)) = self.merge_of_gone(main, &request, base).await? else {
                    return Err(gone);
                };
                let new = new_review(project_id, request, base);
                let review = self.record(main, None, new, Some(merge)).await?;
                return Ok((review, None));
            }
            ready => ready?,
        };
        if ready.checkout.rebasing {
            return Err(ReviewError::Unavailable(format!(
                "{} is being rebased",
                request.branch
            )));
        }

        let new = new_review(project_id, request, base);
        let recorded = self.record(main, Some(&ready.checkout), new, None).await;
        match recorded {
            Ok(review) => Ok((review, Some(worktree(&ready.checkout)))),
            Err(error) => {
                ready.made.undo(main).await;
                Err(error)
            }
        }
    }

    /// Without a checkout, the branch is gone and `merge` is what is left.
    async fn record(
        &self,
        main: &Path,
        checkout: Option<&Checkout>,
        new: NewReview,
        merge: Option<Merge>,
    ) -> Result<ReviewRecord, ReviewError> {
        let (store, main) = (self.store.clone(), main.to_owned());
        let path = checkout.map(|checkout| checkout.path.clone());
        let review = blocking(move || {
            let before = Before {
                merge: merge.as_ref(),
                ..Before::default()
            };
            let Reading { capture, merge } =
                merged::read(&main, path.as_deref(), &new.branch, &new.base, before)?;
            let capture = capture
                .ok_or_else(|| ReviewError::NotFound(format!("No branch named {}", new.branch)))?;
            let first = revision(&main, &new.id, capture)?;
            let created = store
                .create_review(&new, &first, &timestamp(Utc::now()))
                .map_err(|error| {
                    release(&main, &new.id, &[]);
                    ReviewError::from(error)
                })?;
            let Some(merge) = merge else {
                return Ok::<_, ReviewError>(created);
            };
            // The review is there: a later look can still tell it is merged.
            let kept = store
                .set_review_merge(&new.id, Some(&StoredMerge::Known(merge)))
                .and_then(|()| store.review(&new.id));

            Ok(kept.ok().flatten().unwrap_or(created))
        })
        .await?;
        self.changed(&review, BranchReviewChange::Opened);

        Ok(review)
    }

    /// Make a revision if the branch or its files moved since the current
    /// one. The caller holds the branch's turn.
    async fn refresh_in_turn(
        &self,
        main: &Path,
        review: ReviewRecord,
    ) -> Result<ReviewRecord, ReviewError> {
        self.refresh_told(main, review, None).await
    }

    /// [`Self::refresh_in_turn`], knowing of the merge `told` tells of.
    async fn refresh_told(
        &self,
        main: &Path,
        review: ReviewRecord,
        told: Option<MergedPr>,
    ) -> Result<ReviewRecord, ReviewError> {
        // The one it ends with is made then.
        if self.edit_runs(&review.id).await? {
            return Ok(review);
        }
        let (store, main) = (self.store.clone(), main.to_owned());
        let before = (review.revision.number, review.merged.clone());
        let review = blocking(move || refresh_told(&store, &main, review, told.as_ref())).await?;
        if (review.revision.number, &review.merged) != (before.0, &before.1) {
            self.changed(&review, BranchReviewChange::Updated);
        }

        Ok(review)
    }

    /// A project's reviews, most recently updated first.
    pub async fn list(&self, project_id: String) -> Result<Vec<BranchReview>, ReviewError> {
        let (store, project) = (self.store.clone(), project_id.clone());
        let reviews = blocking(move || store.reviews(Some(&project))).await?;
        if reviews.is_empty() {
            return Ok(Vec::new());
        }
        let checkouts = self.checkouts(&project_id).await;

        let store = self.store.clone();

        blocking(move || {
            reviews
                .into_iter()
                .map(|review| {
                    let worktree = checkouts.of(&review.branch).map(worktree);
                    with_story(&store, review, worktree)
                })
                .collect::<Result<_, _>>()
        })
        .await
    }

    pub async fn get(&self, review_id: String) -> Result<BranchReviewDetail, ReviewError> {
        let store = self.store.clone();
        let (review, chunks, reviewed, (story, told)) = blocking(move || {
            let review = known(&store, &review_id)?;
            let chunks = store.review_chunks(&review.revision.id)?;
            let reviewed = store.review_marks(&review_id)?;
            let story = stories::read(&store, &review)?;
            Ok::<_, ReviewError>((review, chunks, reviewed, story))
        })
        .await?;
        let checkouts = self.checkouts(&review.project_id).await;
        let main = self.main_checkout(&review.project_id).await.ok();
        let store = self.store.clone();
        let (review, chunks, discussions, findings) = blocking(move || {
            let main = main.as_deref();
            let discussions = discussions::placed(&store, main, &review, &chunks)?;
            let findings = findings::placed(&store, main, &review, &chunks)?;
            Ok::<_, ReviewError>((review, chunks, discussions, findings))
        })
        .await?;

        Ok(BranchReviewDetail {
            worktree: checkouts.of(&review.branch).map(worktree),
            review,
            chunks,
            reviewed,
            discussions,
            findings,
            story,
            told,
        })
    }

    /// What a revision changes; not found once the revision is gone.
    pub async fn changes(&self, revision_id: String) -> Result<ReviewChanges, ReviewError> {
        let store = self.store.clone();
        let (review, revision) = blocking(move || {
            let revision = store
                .review_revision(&revision_id)?
                .ok_or_else(|| ReviewError::NotFound(format!("No revision {revision_id}")))?;
            Ok::<_, ReviewError>((known(&store, &revision.review_id)?, revision))
        })
        .await?;
        let main = self.main_checkout(&review.project_id).await?;

        blocking(move || {
            let Capture {
                merge_base, head, ..
            } = &revision.capture;
            for commit in [merge_base, head] {
                if !merged::has_commit(&main, commit)? {
                    return Err(ReviewError::NotFound(format!(
                        "The commits of {} are no longer in this repository",
                        review.branch
                    )));
                }
            }
            let changes = changes(&main, &revision.capture)?;

            Ok::<_, ReviewError>(ReviewChanges {
                outline: outline(&main, &revision.capture, &changes.files)?,
                changes,
                root: main.to_string_lossy().into_owned(),
            })
        })
        .await
    }

    /// Mark the chunks with this fingerprint reviewed, or unread again.
    pub async fn set_reviewed(
        &self,
        review_id: String,
        chunk: String,
        reviewed: bool,
    ) -> Result<(), ReviewError> {
        fingerprint(&chunk)?;
        let store = self.store.clone();
        let (review, moved) = blocking(move || {
            let review = known(&store, &review_id)?;
            let moved = store.set_review_mark(&review_id, &chunk, reviewed)?;
            Ok::<_, ReviewError>((review, moved))
        })
        .await?;
        if moved {
            self.changed(&review, BranchReviewChange::Updated);
        }

        Ok(())
    }

    /// Start a discussion on lines of a revision. Its agent starts when the
    /// session of the same ID is created, and only reads.
    pub async fn start_discussion(
        &self,
        review_id: String,
        anchor: ReviewDiscussionAnchor,
        question: String,
    ) -> Result<ReviewDiscussion, ReviewError> {
        fingerprint(&anchor.chunk)?;
        if question.trim().is_empty() {
            return Err(ReviewError::Invalid(
                "A discussion starts with a question".into(),
            ));
        }
        let store = self.store.clone();
        let (review, revision, anchor) = blocking(move || {
            let review = known(&store, &review_id)?;
            let revision = store
                .review_revision(&anchor.revision_id)?
                .filter(|revision| revision.review_id == review.id)
                .ok_or_else(|| {
                    ReviewError::NotFound("The branch moved on; select the lines again".into())
                })?;
            Ok::<_, ReviewError>((review, revision, anchor))
        })
        .await?;
        let main = self.main_checkout(&review.project_id).await?;
        let store = self.store.clone();
        let (review, started) = blocking(move || {
            discussions::check(&main, &revision, &anchor)?;
            let id = new_review_discussion_id();
            let now = timestamp(Utc::now());
            let discussion = store.create_review_discussion(
                NewReviewDiscussion {
                    id: &id,
                    review_id: &review.id,
                    anchor: &anchor,
                    question: question.trim(),
                    finding_id: None,
                },
                &now,
            )?;
            let lines = Some(discussions::read_on(&anchor));
            let edits = Vec::new();
            Ok::<_, ReviewError>((
                review,
                ReviewDiscussion {
                    discussion,
                    lines,
                    edits,
                },
            ))
        })
        .await?;
        self.changed(&review, BranchReviewChange::Updated);

        Ok(started)
    }

    /// Delete a discussion and its conversation, ending its agent.
    pub async fn delete_discussion(
        self: &Arc<Self>,
        discussion_id: String,
    ) -> Result<(), ReviewError> {
        let service = Arc::clone(self);
        to_the_end(async move {
            let (store, id) = (service.store.clone(), discussion_id.clone());
            let review = blocking(move || {
                let discussion = store
                    .review_discussion(&id)?
                    .ok_or_else(|| ReviewError::NotFound(format!("No discussion {id}")))?;
                known(&store, &discussion.review_id)
            })
            .await?;
            (service.sessions.end)(discussion_id.clone()).await;
            let store = service.store.clone();
            blocking(move || store.delete_review_discussion(&discussion_id)).await?;
            service.changed(&review, BranchReviewChange::Updated);
            // An edit cut short by this leaves its changes to be seen.
            let (review, _turn) = service.in_turn(review.id).await?;
            let main = service.main_checkout(&review.project_id).await?;
            service.refresh_or_keep(&main, review).await;

            Ok(())
        })
        .await
    }

    /// Delete a review with its revisions and discussions. Its branch and
    /// worktree stay.
    pub async fn delete(self: &Arc<Self>, review_id: String) -> Result<(), ReviewError> {
        let service = Arc::clone(self);
        to_the_end(async move {
            let (review, _turn) = service.in_turn(review_id).await?;
            let main = service.main_checkout(&review.project_id).await.ok();
            let (store, id) = (service.store.clone(), review.id.clone());
            for owned in blocking(move || store.review_discussions(&id)).await? {
                (service.sessions.end)(owned.id).await;
            }
            let (store, id) = (service.store.clone(), review.id.clone());
            blocking(move || {
                store.delete_review(&id)?;
                if let Some(main) = main {
                    release(&main, &id, &[]);
                }
                Ok::<_, ReviewError>(())
            })
            .await?;
            service.writes.stop(&review.id);
            service.changed(&review, BranchReviewChange::Deleted);

            Ok(())
        })
        .await
    }

    /// Remove the worktree a review's branch is checked out in. One holding
    /// uncommitted work is only removed with `discard_uncommitted`.
    pub async fn remove_worktree(
        self: &Arc<Self>,
        review_id: String,
        discard_uncommitted: bool,
    ) -> Result<WorktreeRemoval, ReviewError> {
        let service = Arc::clone(self);
        to_the_end(async move {
            let (review, _turn) = service.in_turn(review_id).await?;
            let main = service.main_checkout(&review.project_id).await?;
            let root = main.clone();
            let checkouts = blocking(move || Checkouts::read(&root)).await?;
            let Some(checkout) = checkouts.of(&review.branch) else {
                return Ok(WorktreeRemoval::Removed);
            };
            if service.edit_runs(&review.id).await? {
                let message = EDIT_RUNS.to_owned();
                return Ok(WorktreeRemoval::Refused {
                    reason: RemovalRefusal::Git { message },
                });
            }
            if let Some(reason) = refusal(checkout, discard_uncommitted).await? {
                return Ok(WorktreeRemoval::Refused { reason });
            }
            if let Err(message) = checkout::remove(&main, &checkout.path, discard_uncommitted).await
            {
                return Ok(WorktreeRemoval::Refused {
                    reason: RemovalRefusal::Git { message },
                });
            }
            service.worktree_changed(&main, review).await;

            Ok(WorktreeRemoval::Removed)
        })
        .await
    }

    /// Bring a review up to date after its worktree was made or removed,
    /// which is announced even without a new revision. The caller holds the
    /// branch's turn.
    async fn worktree_changed(&self, main: &Path, review: ReviewRecord) -> ReviewRecord {
        let before = review.revision.number;
        let review = self.refresh_or_keep(main, review).await;
        // A new revision was announced already.
        if review.revision.number == before {
            self.changed(&review, BranchReviewChange::Updated);
        }

        review
    }

    /// The review brought up to date, or as it was when that fails. The
    /// caller holds the branch's turn.
    async fn refresh_or_keep(&self, main: &Path, review: ReviewRecord) -> ReviewRecord {
        match self.refresh_in_turn(main, review.clone()).await {
            Ok(refreshed) => refreshed,
            Err(error) => {
                tracing::warn!(%error, review = review.id, "review not brought up to date");
                review
            }
        }
    }

    /// The review, once it is this caller's turn to change it.
    async fn in_turn(&self, review_id: String) -> Result<(ReviewRecord, Turn), ReviewError> {
        let (store, id) = (self.store.clone(), review_id.clone());
        let review = blocking(move || known(&store, &id)).await?;
        let turn = self.locks.turn(&review.project_id, &review.branch).await;

        // It may have changed, or gone, while waiting.
        let store = self.store.clone();
        let review = blocking(move || known(&store, &review_id)).await?;

        Ok((review, turn))
    }

    async fn main_checkout(&self, project_id: &str) -> Result<PathBuf, ReviewError> {
        Ok(self.project(project_id).await?.main)
    }

    async fn project(&self, project_id: &str) -> Result<Project, ReviewError> {
        let (projects, id) = (Arc::clone(&self.projects), project_id.to_owned());
        let ProjectEntry { slug, path, .. } = blocking(move || {
            projects(&id).ok_or_else(|| ReviewError::NotFound(format!("No project {id}")))
        })
        .await?;

        let main = get_main_chat_worktree(self.store.project_registry(), path.clone())
            .await
            .ok_or_else(|| {
                ReviewError::Invalid(format!("{path} does not hold exactly one Git repository"))
            })?;

        Ok(Project {
            slug,
            root: PathBuf::from(path),
            main: PathBuf::from(main.path),
        })
    }

    /// Where the project's branches are checked out. A project whose
    /// directory is gone still has reviews to show, without worktrees.
    async fn checkouts(&self, project_id: &str) -> Checkouts {
        let read = async {
            let main = self.main_checkout(project_id).await?;
            blocking(move || Checkouts::read(&main)).await
        };
        read.await.unwrap_or_else(|error: ReviewError| {
            tracing::warn!(%error, project_id, "worktrees not read");
            Checkouts::default()
        })
    }

    fn changed(&self, review: &ReviewRecord, change: BranchReviewChange) {
        // No receivers only means nobody is watching.
        let _ = self.events.send(BranchReviewChanged {
            project_id: review.project_id.clone(),
            review_id: review.id.clone(),
            change,
        });
    }
}

/// Run a change on its own task: a caller that goes away does not stop it.
async fn to_the_end<T: Send + 'static>(
    change: impl Future<Output = Result<T, ReviewError>> + Send + 'static,
) -> Result<T, ReviewError> {
    tokio::spawn(change)
        .await
        .map_err(|error| ReviewError::Unavailable(error.to_string()))?
}

fn known(store: &LocalChatStore, review_id: &str) -> Result<ReviewRecord, ReviewError> {
    store
        .review(review_id)?
        .ok_or_else(|| ReviewError::NotFound(format!("No review {review_id}")))
}

/// Fails unless `chunk` could be a chunk's fingerprint.
fn fingerprint(chunk: &str) -> Result<(), ReviewError> {
    if chunk.len() == 16 && chunk.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Ok(());
    }

    Err(ReviewError::Invalid(format!(
        "Not a chunk's fingerprint: {chunk}"
    )))
}

fn with_story(
    store: &LocalChatStore,
    review: ReviewRecord,
    worktree: Option<ReviewWorktree>,
) -> Result<BranchReview, ReviewError> {
    let (story, _) = stories::read(store, &review)?;

    Ok(BranchReview {
        review,
        worktree,
        story,
    })
}

fn worktree(checkout: &Checkout) -> ReviewWorktree {
    ReviewWorktree {
        path: checkout.path.to_string_lossy().into_owned(),
        main: checkout.main,
        rebasing: checkout.rebasing,
    }
}

/// One precision throughout: the store compares these as text.
fn timestamp(at: chrono::DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Micros, true)
}

fn namespace(review_id: &str) -> String {
    format!("refs/vertebrae/reviews/{review_id}")
}

fn new_review(project_id: &str, request: OpenReviewRequest, base: String) -> NewReview {
    NewReview {
        id: Uuid::new_v4().to_string(),
        project_id: project_id.to_owned(),
        branch: request.branch,
        base,
        ticket_id: request.ticket_id,
        pr: request.pr,
    }
}

/// A revision of `capture`, its objects kept from `git gc`.
fn revision(main: &Path, review_id: &str, capture: Capture) -> Result<NewRevision, GitError> {
    let chunks = chunks(main, &capture)?;
    let id = Uuid::new_v4().to_string();
    capture::retain(main, &format!("{}/{id}", namespace(review_id)), &capture)?;

    Ok(NewRevision {
        id,
        capture,
        chunks,
    })
}

/// Let `git gc` have the snapshots of every revision not in `keep`.
fn release(main: &Path, review_id: &str, keep: &[String]) {
    if let Err(error) = capture::release_others(main, &namespace(review_id), keep) {
        tracing::warn!(%error, review_id, "review snapshots not released");
    }
}

fn refresh(
    store: &LocalChatStore,
    main: &Path,
    review: ReviewRecord,
) -> Result<ReviewRecord, ReviewError> {
    refresh_told(store, main, review, None)
}

fn refresh_told(
    store: &LocalChatStore,
    main: &Path,
    review: ReviewRecord,
    told: Option<&MergedPr>,
) -> Result<ReviewRecord, ReviewError> {
    if checkouts::commit_of(main, &review.base)?.is_none() {
        return Ok(review);
    }
    let checkouts = Checkouts::read(main)?;
    let checkout = checkouts.of(&review.branch);
    if checkout.is_some_and(|checkout| checkout.rebasing) {
        return Ok(review);
    }
    let path = checkout.map(|checkout| checkout.path.as_path());
    let (capture, merge_changed) = merges::read(store, main, path, &review, told)?;
    let review = match merge_changed {
        true => known(store, &review.id)?,
        false => review,
    };
    let Some(capture) = capture.filter(|capture| *capture != review.revision.capture) else {
        return Ok(review);
    };

    let next = revision(main, &review.id, capture)?;
    let now = Utc::now();
    let updated = store.add_review_revision(&review.id, &next, &timestamp(now));
    if matches!(updated, Ok(Some(_))) {
        store.prune_review_revisions(&review.id, &timestamp(now - REPLACED_KEPT))?;
    }
    let kept: Vec<String> = store
        .review_revisions(&review.id)?
        .into_iter()
        .map(|ReviewRevision { id, .. }| id)
        .collect();
    release(main, &review.id, &kept);

    updated?.ok_or_else(|| ReviewError::NotFound(format!("No review {}", review.id)))
}

/// Why this worktree must not be removed.
async fn refusal(
    checkout: &Checkout,
    discard_uncommitted: bool,
) -> Result<Option<RemovalRefusal>, ReviewError> {
    if checkout.main {
        return Ok(Some(RemovalRefusal::MainCheckout));
    }
    if checkout.rebasing {
        return Ok(Some(RemovalRefusal::Rebasing));
    }
    if discard_uncommitted {
        return Ok(None);
    }

    let path = checkout.path.clone();
    let (paths, total) = blocking(move || match status(&path, &Limits::default()) {
        Ok(paths) => {
            let total = paths.len();
            Ok((paths.into_iter().take(PATHS_NAMED).collect(), total))
        }
        Err(GitError::TooManyEntries(total)) => Ok((Vec::new(), total)),
        Err(error) => Err(error),
    })
    .await?;

    Ok((total > 0).then(|| RemovalRefusal::UncommittedWork {
        paths,
        total: u32::try_from(total).unwrap_or(u32::MAX),
    }))
}

#[cfg(test)]
mod tests;
