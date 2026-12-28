//! Writing a review's story, and reading it against the code as it is now.
//!
//! A write runs on its own while the review is read and its branch moves.
//! The story it makes is of the revision it began with; whether that is
//! still current is worked out on every read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;
use uuid::Uuid;
use vertebrae_chat_runtime::store::{
    FinishedStory, LocalChatStore, ReviewRecord, StoryMode, StoryRecord,
};
use vertebrae_chat_runtime::{LocalChatHarnessKind, LocalChatSessionManager, RunActivity, RunStop};
use vertebrae_review_engine::review_story::told::{Fit, Placement, Staleness, Story, hunks};
use vertebrae_review_engine::review_story::{
    Asking, Brief, LIMITS, Progress, Question, ReviewStoryAmendment, StoryError, StoryHunk,
    StoryRunFailure, StoryStop, Subject, ToldHunk,
};
use vertebrae_worktree_changes::checkouts::Checkouts;
use vertebrae_worktree_changes::chunks::{ChangeChunk, chunks_with_text};

use super::error::blocking;
use super::{BranchReviewChange, ReviewError, ReviewService, edits, known, timestamp, to_the_end};
use crate::story_run::{self, DiscussionModelDto, StoryRun};

const INTERRUPTED: &str = "Writing was interrupted when Vertebrae stopped.";

/// One question to a model that may read the review's files.
pub struct ModelRun {
    pub working_dir: PathBuf,
    pub model: DiscussionModelDto,
    pub question: Question<RunActivity>,
    pub stop: StoryStop,
}

pub type Answer = Pin<Box<dyn Future<Output = Result<Value, StoryRunFailure>> + Send>>;
pub type AskModel = Arc<dyn Fn(ModelRun) -> Answer + Send + Sync>;

/// Ask through the harnesses that run chats.
pub fn ask_through(manager: Arc<LocalChatSessionManager>) -> AskModel {
    Arc::new(move |run| {
        let manager = Arc::clone(&manager);
        Box::pin(async move {
            let stop = RunStop::default();
            let asked = StoryRun {
                request_id: &Uuid::new_v4().to_string(),
                model: &run.model,
                working_dir: run.working_dir,
                stop: stop.clone(),
            };
            let mut answer = std::pin::pin!(story_run::ask(&manager, asked, run.question));
            tokio::select! {
                answer = &mut answer => answer,
                () = run.stop.stopped() => {
                    // The run ends its process before it returns.
                    stop.stop();
                    answer.await
                }
            }
        })
    })
}

/// A story to start with a review.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct NewStory {
    /// Claude's default model without one.
    #[serde(default)]
    #[specta(optional)]
    pub model: Option<DiscussionModelDto>,
}

/// How a review's story is doing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StoryState {
    pub status: StoryStatus,
    /// The title of the story there is, whatever the status.
    pub title: Option<String>,
    /// How far the code is from it; `None` while it is current.
    pub stale: Option<Staleness>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StoryStatus {
    None,
    Writing {
        mode: StoryMode,
    },
    Ready,
    /// The last write failed. The story before it, if any, is still there.
    Failed {
        mode: StoryMode,
        error: String,
    },
}

/// A review's story over its current revision's chunks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReviewStory {
    pub explanation: String,
    /// What the writer says nobody has shown to work.
    pub unverified: Vec<String>,
    pub model: Option<String>,
    pub written_at: String,
    pub placement: Placement,
}

/// The review's story, and how it is doing. Blocks on the store.
pub(super) fn read(
    store: &LocalChatStore,
    review: &ReviewRecord,
) -> Result<(StoryState, Option<ReviewStory>), ReviewError> {
    let kept = store.review_story(&review.id)?;
    let status = match store.review_story_write(&review.id)? {
        Some(write) => match write.error {
            Some(error) => StoryStatus::Failed {
                mode: write.mode,
                error,
            },
            None => StoryStatus::Writing { mode: write.mode },
        },
        None if kept.is_some() => StoryStatus::Ready,
        None => StoryStatus::None,
    };
    let Some(kept) = kept else {
        let state = StoryState {
            status,
            title: None,
            stale: None,
        };
        return Ok((state, None));
    };

    let now = store.review_chunks(&review.revision.id)?;
    let placement = place(store, &kept, &now)?;
    let StoryRecord { story, model, .. } = kept;
    let state = StoryState {
        status,
        title: Some(story.title).filter(|title| !title.is_empty()),
        stale: placement.staleness(),
    };
    let story = ReviewStory {
        explanation: story.explanation,
        unverified: story.unverified,
        model,
        written_at: kept.written_at,
        placement,
    };

    Ok((state, Some(story)))
}

fn place(
    store: &LocalChatStore,
    kept: &StoryRecord,
    now: &[ChangeChunk],
) -> Result<Placement, ReviewError> {
    let seen = store.review_chunks(&kept.revision_id)?;

    Ok(kept.story.place(&seen, now))
}

/// What stops each write under way, by its review.
#[derive(Default)]
pub(super) struct Writes(Mutex<HashMap<String, (String, StoryStop)>>);

impl Writes {
    fn add(&self, review_id: &str, write_id: &str, stop: &StoryStop) {
        let write = (write_id.to_owned(), stop.clone());
        self.all().insert(review_id.to_owned(), write);
    }

    pub(super) fn stop(&self, review_id: &str) {
        if let Some((_, stop)) = self.all().remove(review_id) {
            stop.stop();
        }
    }

    /// Forget a write that ended, unless another took its place.
    fn ended(&self, review_id: &str, write_id: &str) {
        let mut all = self.all();
        if all.get(review_id).is_some_and(|(id, _)| id == write_id) {
            all.remove(review_id);
        }
    }

    #[cfg(test)]
    pub(super) fn all_ended(&self) -> bool {
        self.all().is_empty()
    }

    fn all(&self) -> std::sync::MutexGuard<'_, HashMap<String, (String, StoryStop)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A write as it was asked for.
struct Writing {
    id: String,
    main: PathBuf,
    /// Where the branch is checked out: what the model may read.
    working_dir: PathBuf,
    review: ReviewRecord,
    mode: StoryMode,
    model: DiscussionModelDto,
    stop: StoryStop,
}

/// Writes the last daemon left under way will not end by themselves.
pub(super) fn interrupt(store: &LocalChatStore) {
    if let Err(error) = store.interrupt_review_stories(INTERRUPTED) {
        tracing::warn!(%error, "interrupted review stories not marked");
    }
}

/// What to write, and who writes it: Claude's default model unless told.
struct Wanted {
    mode: StoryMode,
    model: Option<DiscussionModelDto>,
}

impl ReviewService {
    /// Write the review's story anew, or fit the one there is to the code as
    /// it is now. Returns once that has begun, or at once if one is being
    /// written. The story there is stays until the new one is done.
    pub async fn update_story(
        self: &Arc<Self>,
        review_id: String,
        mode: StoryMode,
        model: Option<DiscussionModelDto>,
    ) -> Result<(), ReviewError> {
        let service = Arc::clone(self);
        to_the_end(async move {
            let (review, _turn) = service.in_turn(review_id).await?;
            let main = service.main_checkout(&review.project_id).await?;
            let review = service.refresh_or_keep(&main, review).await;
            if review.revision.chunk_count == 0 {
                return Err(ReviewError::Invalid(format!(
                    "{} has no changes to tell a story of",
                    review.branch
                )));
            }
            let root = main.clone();
            let checkouts = blocking(move || Checkouts::read(&root)).await?;
            let checkout = checkouts.of(&review.branch).ok_or_else(|| {
                ReviewError::Unavailable(format!("{} is not checked out", review.branch))
            })?;

            service
                .begin_story(&main, &checkout.path, review, Wanted { mode, model })
                .await
        })
        .await
    }

    /// Stop writing the review's story. The one there was stays.
    pub async fn stop_story(&self, review_id: String) -> Result<(), ReviewError> {
        let store = self.store.clone();
        let (review, stopped) = blocking(move || {
            let review = known(&store, &review_id)?;
            let stopped = store.cancel_review_story(&review_id)?;
            Ok::<_, ReviewError>((review, stopped))
        })
        .await?;
        self.writes.stop(&review.id);
        if stopped {
            self.changed(&review, BranchReviewChange::Updated);
        }

        Ok(())
    }

    /// Start a review's first story, if it has none and there is something
    /// to tell. The review is there either way.
    pub(super) async fn start_story(
        self: &Arc<Self>,
        main: &Path,
        checkout: &Path,
        review: &ReviewRecord,
        new: NewStory,
    ) {
        let (store, id) = (self.store.clone(), review.id.clone());
        let has_one = blocking(move || store.review_story(&id)).await;
        if review.revision.chunk_count == 0 || !matches!(has_one, Ok(None)) {
            return;
        }
        let wanted = Wanted {
            mode: StoryMode::Rewrite,
            model: new.model,
        };
        let begun = self.begin_story(main, checkout, review.clone(), wanted);
        if let Err(error) = begun.await {
            tracing::warn!(%error, review = review.id, "review story not started");
        }
    }

    async fn begin_story(
        self: &Arc<Self>,
        main: &Path,
        checkout: &Path,
        review: ReviewRecord,
        Wanted { mode, model }: Wanted,
    ) -> Result<(), ReviewError> {
        let writing = Writing {
            id: Uuid::new_v4().to_string(),
            main: main.to_owned(),
            working_dir: checkout.to_owned(),
            review,
            mode,
            model: model.unwrap_or(DiscussionModelDto {
                harness: LocalChatHarnessKind::Claude,
                provider_id: None,
                model_id: None,
                reasoning_effort: None,
            }),
            stop: StoryStop::default(),
        };
        let (store, review, id) = (
            self.store.clone(),
            writing.review.clone(),
            writing.id.clone(),
        );
        let now = timestamp(Utc::now());
        let begun =
            blocking(move || store.begin_review_story(&id, &review.revision.id, mode, &now))
                .await?;
        if !begun {
            return Ok(());
        }
        self.writes
            .add(&writing.review.id, &writing.id, &writing.stop);
        self.changed(&writing.review, BranchReviewChange::Updated);
        tokio::spawn(Arc::clone(self).run_story(Arc::new(writing)));

        Ok(())
    }

    async fn run_story(self: Arc<Self>, writing: Arc<Writing>) {
        let (service, asked) = (Arc::clone(&self), Arc::clone(&writing));
        // On its own task, so that a panic too ends the write.
        let written = tokio::spawn(async move { service.write_story(&asked).await })
            .await
            .unwrap_or_else(|error| Err(ReviewError::Unavailable(error.to_string())));

        let (store, id) = (self.store.clone(), writing.id.clone());
        let model = writing.model.model_id.clone();
        let ended = blocking(move || {
            let kept = written.and_then(|story| {
                let finished = FinishedStory { model, story };
                Ok(store.finish_review_story(&id, &finished, &timestamp(Utc::now()))?)
            });
            match kept {
                Ok(kept) => Ok(kept),
                Err(error) => store.fail_review_story(&id, &error.to_string()),
            }
        })
        .await;
        // An edit may have come while it was written.
        if let (Ok(true), Ok((review, _turn))) =
            (&ended, self.in_turn(writing.review.id.clone()).await)
        {
            let store = self.store.clone();
            let carried = blocking(move || edits::carry_story(&store, &review.id)).await;
            if let Err(error) = carried {
                tracing::warn!(%error, review = writing.review.id, "review story not brought along");
            }
        }
        self.writes.ended(&writing.review.id, &writing.id);
        match ended {
            Ok(true) => self.changed(&writing.review, BranchReviewChange::Updated),
            // Stopped, or the review was deleted: already told.
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(%error, review = writing.review.id, "review story not kept");
            }
        }
    }

    async fn write_story(&self, writing: &Writing) -> Result<Story, ReviewError> {
        let (main, capture) = (
            writing.main.clone(),
            writing.review.revision.capture.clone(),
        );
        let texts = blocking(move || chunks_with_text(&main, &capture)).await?;
        let chunks: Vec<ChangeChunk> = texts.iter().map(|(chunk, _)| chunk.clone()).collect();

        if let Some(fit) = self.fit(writing, chunks.clone()).await? {
            let asked = fit.asked();
            let amendment = if asked.is_empty() {
                ReviewStoryAmendment {
                    chapters: Vec::new(),
                    refs: Vec::new(),
                }
            } else {
                let (hunks, told) = (hunks(&texts, &asked), fit.told());
                let outline = fit.outline();
                self.asking(writing, &hunks, &told)
                    .amend(&outline)
                    .await
                    .map_err(unwritten)?
            };
            return Ok(fit.apply(amendment, &chunks));
        }

        let every: Vec<usize> = (0..chunks.len()).collect();
        let hunks = hunks(&texts, &every);
        let draft = self
            .asking(writing, &hunks, &[])
            .write()
            .await
            .map_err(unwritten)?;
        let story = Story::from_draft(draft, &chunks);
        if story.chapters.is_empty() {
            return Err(ReviewError::Unavailable(
                "The model's story had none of the changes in it".into(),
            ));
        }

        Ok(story)
    }

    /// What to fit; `None` when the story is to be written from nothing.
    async fn fit(
        &self,
        writing: &Writing,
        now: Vec<ChangeChunk>,
    ) -> Result<Option<Fit>, ReviewError> {
        if writing.mode == StoryMode::Rewrite {
            return Ok(None);
        }
        let (store, id) = (self.store.clone(), writing.review.id.clone());
        blocking(move || {
            let Some(kept) = store.review_story(&id)? else {
                return Ok(None);
            };
            let placement = place(&store, &kept, &now)?;

            Ok::<_, ReviewError>(Some(Fit::new(kept.story, placement)))
        })
        .await
    }

    fn asking<'a>(
        &'a self,
        writing: &'a Writing,
        hunks: &'a [StoryHunk],
        told: &'a [ToldHunk],
    ) -> Asking<'a, RunActivity, impl Fn(Question<RunActivity>) -> Answer + 'a> {
        Asking {
            brief: Brief {
                subject: Subject::Branch {
                    name: &writing.review.branch,
                    base: &writing.review.base,
                },
                told,
                hunks,
                scores: None,
                ticket: None,
            },
            limits: LIMITS,
            ask: |question| {
                (self.sessions.ask)(ModelRun {
                    working_dir: writing.working_dir.clone(),
                    model: writing.model.clone(),
                    question,
                    stop: writing.stop.clone(),
                })
            },
            stop: &writing.stop,
            progress: Progress::new(RunActivity::Starting, |_, _| {}),
        }
    }
}

fn unwritten(error: StoryError) -> ReviewError {
    ReviewError::Unavailable(error.message)
}
