//! Edits of a branch's files asked for in its review's discussions, and
//! taking one back.
//!
//! An edit has the branch's files to itself (`WorktreeTurns`), so what it
//! changed is what differs between the revision made just before it and the
//! one made just after. No other revision is made meanwhile.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;
use vertebrae_chat_runtime::store::{
    LocalChatStore, NewReviewDiscussion, ReviewDiscussionAnchor, ReviewDiscussionRecord,
    ReviewEditRecord, ReviewEditStatus, ReviewRecord, RevisionStep, new_review_discussion_id,
};
use vertebrae_chat_runtime::worktree_turns::{EditOutcome, ReviewEdits};
use vertebrae_review_engine::review_anchors::{DiscussedLines, ReviewLineRange, text_at};
use vertebrae_review_engine::review_findings::{Finding, FindingPlacement, FindingStatus};
use vertebrae_review_engine::review_threads::ReviewThreadSide;
use vertebrae_worktree_changes::checkouts::Checkouts;
use vertebrae_worktree_changes::chunks::{ChangeChunk, between};
use vertebrae_worktree_changes::comparison::WorktreeChanges;
use vertebrae_worktree_changes::git::changed_between;
use vertebrae_worktree_changes::undo::undo;

use super::error::blocking;
use super::{
    BranchReviewChange, ReviewDiscussion, ReviewError, ReviewService, discussions, findings, known,
    refresh, timestamp, to_the_end,
};

/// Who closed a finding, as it is shown: "Fixed by …".
const EDIT: &str = "an edit in its discussion";
const NEVER_BEGAN: &str = "Vertebrae stopped before it began.";
const INTERRUPTED: &str = "Vertebrae stopped while it ran.";

/// An edit asked for in a discussion, and what became of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReviewEdit {
    pub id: String,
    pub request: String,
    pub status: ReviewEditStatus,
    /// The files it changed, also when it failed or was stopped.
    pub files: Vec<String>,
    pub undone: bool,
    /// Some of what it changed is in no commit yet.
    pub uncommitted: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EditUndo {
    Undone,
    /// Nothing was changed.
    Refused {
        reason: String,
    },
}

/// The review's edits, oldest first, by discussion.
pub(super) fn listed(
    store: &LocalChatStore,
    main: Option<&Path>,
    review: &ReviewRecord,
) -> Result<HashMap<String, Vec<ReviewEdit>>, ReviewError> {
    let edits = store.review_edits(&review.id)?;
    let capture = &review.revision.capture;
    let changed = edits.iter().any(|edit| !edit.files.is_empty());
    let uncommitted = main
        .zip(capture.snapshot.as_deref())
        .filter(|_| changed)
        .map(|(main, snapshot)| changed_between(main, Some(&capture.head), snapshot))
        .transpose()
        .unwrap_or_else(|error| {
            tracing::warn!(%error, review = review.id, "uncommitted files not read");
            None
        })
        .unwrap_or_default();

    let mut listed: HashMap<String, Vec<ReviewEdit>> = HashMap::new();
    for edit in edits {
        let undone = edit.undone.is_some();
        let shown = ReviewEdit {
            id: edit.id,
            request: edit.request,
            status: edit.status,
            uncommitted: !undone && edit.files.iter().any(|file| uncommitted.contains(file)),
            files: edit.files,
            undone,
            created_at: edit.created_at,
        };
        listed.entry(edit.discussion_id).or_default().push(shown);
    }

    Ok(listed)
}

/// Tells the reviews of edits, for as long as there are any.
pub(super) struct Keeper(pub(super) Weak<ReviewService>);

#[async_trait::async_trait]
impl ReviewEdits for Keeper {
    async fn asked(
        &self,
        discussion_id: &str,
        worktree: &Path,
        request: &str,
    ) -> Result<String, String> {
        let service = self.service()?;
        let asked = service.edit_asked(discussion_id, worktree, request).await;

        asked.map_err(|error| error.to_string())
    }

    async fn began(&self, edit_id: &str, worktree: &Path) -> Result<(), String> {
        let service = self.service()?;
        let began = service.edit_began(edit_id, worktree).await;

        began.map_err(|error| error.to_string())
    }

    async fn ended(&self, edit_id: &str, outcome: EditOutcome) {
        let Ok(service) = self.service() else {
            return;
        };
        if let Err(error) = service.edit_ended(edit_id, outcome).await {
            tracing::warn!(%error, edit_id, "edit's end not recorded");
        }
    }
}

impl Keeper {
    fn service(&self) -> Result<Arc<ReviewService>, String> {
        self.0
            .upgrade()
            .ok_or_else(|| "Vertebrae is stopping".to_owned())
    }
}

fn is_same(path: &Path, other: &Path) -> bool {
    match (path.canonicalize(), other.canonicalize()) {
        (Ok(path), Ok(other)) => path == other,
        _ => path == other,
    }
}

/// Where the review's branch can be edited now.
fn editable(main: &Path, review: &ReviewRecord) -> Result<PathBuf, ReviewError> {
    let branch = &review.branch;
    let checkouts = Checkouts::read(main)?;
    let checkout = checkouts
        .of(branch)
        .ok_or_else(|| ReviewError::Unavailable(format!("{branch} is not checked out")))?;
    if checkout.rebasing {
        return Err(ReviewError::Unavailable(format!(
            "{branch} is being rebased"
        )));
    }

    Ok(checkout.path.clone())
}

/// Fails unless `worktree` is where the review's branch can be edited.
fn check_worktree(main: &Path, review: &ReviewRecord, worktree: &Path) -> Result<(), ReviewError> {
    if is_same(&editable(main, review)?, worktree) {
        return Ok(());
    }

    Err(ReviewError::Unavailable(format!(
        "{} was checked out somewhere else meanwhile",
        review.branch
    )))
}

fn known_edit(
    store: &LocalChatStore,
    edit_id: &str,
) -> Result<(ReviewEditRecord, ReviewDiscussionRecord), ReviewError> {
    let gone = || ReviewError::NotFound("This edit's discussion was deleted".into());
    let edit = store.review_edit(edit_id)?.ok_or_else(gone)?;
    let discussion = store
        .review_discussion(&edit.discussion_id)?
        .ok_or_else(gone)?;

    Ok((edit, discussion))
}

/// Bring the review's story along with every edit and undo since the revision
/// it is of. One that was stale before an edit stays as it is.
pub(super) fn carry_story(store: &LocalChatStore, review_id: &str) -> Result<(), ReviewError> {
    let mut steps = Vec::new();
    for edit in store.review_edits(review_id)? {
        let undone = edit
            .undone
            .map(|step| (step, format!("Undone: {}", edit.request)));
        let made = edit.made.map(|step| (step, edit.request));
        for (step, reason) in made.into_iter().chain(undone) {
            if let Some(after) = store.review_revision(&step.after)? {
                steps.push((after.number, step, reason));
            }
        }
    }
    steps.sort_by_key(|(number, ..)| *number);

    for (number, RevisionStep { before, after }, reason) in steps {
        let Some(kept) = store.review_story(review_id)? else {
            return Ok(());
        };
        let of = store.review_revision(&kept.revision_id)?;
        if of.is_none_or(|of| of.number >= number) {
            continue;
        }
        let chunks = |id: &str| store.review_chunks(id);
        let carried = kept.story.after_edit(
            &chunks(&kept.revision_id)?,
            &chunks(&before)?,
            &chunks(&after)?,
            &reason,
        );
        let Some(story) = carried else {
            return Ok(());
        };
        store.move_review_story(review_id, (&kept.revision_id, &after), &story)?;
    }

    Ok(())
}

/// Close the finding `discussion` was started to fix, or have it open again.
fn settle_finding(
    store: &LocalChatStore,
    discussion: &ReviewDiscussionRecord,
    fixed: bool,
) -> Result<(), ReviewError> {
    let Some(finding_id) = &discussion.finding_id else {
        return Ok(());
    };
    let settle = |finding: &mut Finding| {
        let ours = matches!(&finding.status, FindingStatus::Fixed { by, .. } if by == EDIT);
        if fixed {
            finding.fix(EDIT, None);
        } else if ours {
            finding.reopen();
        }
        Ok::<_, std::convert::Infallible>(())
    };
    let _ = store.change_review_finding(&discussion.review_id, finding_id, settle)?;

    Ok(())
}

/// The lines of a finding on the review's current revision, to discuss there.
fn anchor_of(
    main: &Path,
    review: &ReviewRecord,
    chunks: &[ChangeChunk],
    finding: &Finding,
    placement: FindingPlacement,
) -> Result<ReviewDiscussionAnchor, ReviewError> {
    let not_there =
        || ReviewError::Invalid("The changes no longer show this finding's code".into());
    let line = match placement {
        FindingPlacement::InPlace { line } | FindingPlacement::Changed { line } => line,
        FindingPlacement::WholeChange | FindingPlacement::Gone => return Err(not_there()),
    };
    let on = finding.anchor.as_ref().ok_or_else(not_there)?;
    let (chunk, shown) = chunks
        .iter()
        .filter(|chunk| chunk.path == on.path)
        .filter_map(|chunk| Some((chunk, chunk.lines?)))
        .find(|(_, shown)| (shown.start..=shown.end).contains(&line))
        .ok_or_else(not_there)?;
    // All it names while they are as reported; else the one line found again.
    let (start, end) = match (placement, finding.reported.lines) {
        (FindingPlacement::InPlace { .. }, Some(lines)) => {
            let moved = |at: u32| (at + line).saturating_sub(on.line);
            (
                moved(lines.start).clamp(shown.start, line),
                moved(lines.end).clamp(line, shown.end),
            )
        }
        _ => (line, line),
    };
    let lines = DiscussedLines {
        path: on.path.clone(),
        range: ReviewLineRange {
            start_line: start,
            line: end,
        },
    };
    let reported = &finding.reported;
    let said = [
        Some(&reported.title),
        Some(&reported.problem),
        reported.evidence.as_ref(),
    ];

    Ok(ReviewDiscussionAnchor {
        revision_id: review.revision.id.clone(),
        code: text_at(main, review.revision.capture.tip(), &lines)?
            .trim_end_matches(['\r', '\n'])
            .to_owned(),
        path: lines.path,
        side: ReviewThreadSide::Right,
        range: lines.range,
        chunk: chunk.fingerprint.clone(),
        reason: None,
        finding: Some(
            said.into_iter()
                .flatten()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("\n\n"),
        ),
    })
}

impl ReviewService {
    /// Keeps the record of edits for the sessions that make them.
    pub fn edits(self: &Arc<Self>) -> Arc<dyn ReviewEdits> {
        Arc::new(Keeper(Arc::downgrade(self)))
    }

    /// End what the last daemon left waiting or running. What a running one
    /// had changed by now is its.
    pub(super) async fn settle_edits(&self) {
        let left = std::mem::take(
            &mut *self
                .unsettled
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for ReviewEditRecord { id, status, .. } in left {
            let reason = if status == ReviewEditStatus::Running {
                INTERRUPTED
            } else {
                NEVER_BEGAN
            };
            let ended = self.edit_ended(&id, EditOutcome::Failed(reason.into()));
            if let Err(error) = ended.await {
                tracing::warn!(%error, edit_id = id, "interrupted edit not settled");
            }
        }
    }

    async fn edit_asked(
        &self,
        discussion_id: &str,
        worktree: &Path,
        request: &str,
    ) -> Result<String, ReviewError> {
        let (store, id) = (self.store.clone(), discussion_id.to_owned());
        let review = blocking(move || {
            let discussion = store
                .review_discussion(&id)?
                .ok_or_else(|| ReviewError::NotFound("This discussion was deleted".into()))?;
            known(&store, &discussion.review_id)
        })
        .await?;
        let main = self.main_checkout(&review.project_id).await?;
        let (store, discussion_id) = (self.store.clone(), discussion_id.to_owned());
        let (worktree, request) = (worktree.to_owned(), request.to_owned());
        let (review, id) = blocking(move || {
            check_worktree(&main, &review, &worktree)?;
            let id = Uuid::new_v4().to_string();
            let now = timestamp(Utc::now());
            store.create_review_edit(&id, &discussion_id, &request, &now)?;
            Ok::<_, ReviewError>((review, id))
        })
        .await?;
        self.changed(&review, BranchReviewChange::Updated);

        Ok(id)
    }

    /// The review an edit is of, once it is the caller's turn to change it.
    async fn edited(
        &self,
        edit_id: &str,
    ) -> Result<
        (
            ReviewEditRecord,
            ReviewDiscussionRecord,
            ReviewRecord,
            super::Turn,
        ),
        ReviewError,
    > {
        let (store, id) = (self.store.clone(), edit_id.to_owned());
        let (_, discussion) = blocking(move || known_edit(&store, &id)).await?;
        let (review, turn) = self.in_turn(discussion.review_id).await?;
        let (store, id) = (self.store.clone(), edit_id.to_owned());
        let (edit, discussion) = blocking(move || known_edit(&store, &id)).await?;

        Ok((edit, discussion, review, turn))
    }

    async fn edit_began(&self, edit_id: &str, worktree: &Path) -> Result<(), ReviewError> {
        let (edit, _, review, _turn) = self.edited(edit_id).await?;
        let main = self.main_checkout(&review.project_id).await?;
        let (store, worktree) = (self.store.clone(), worktree.to_owned());
        let review = blocking(move || {
            check_worktree(&main, &review, &worktree)?;
            let review = refresh(&store, &main, review)?;
            if !store.begin_review_edit(&edit.id, &review.revision.id)? {
                return Err(ReviewError::Unavailable("This edit is over".into()));
            }
            Ok(review)
        })
        .await?;
        self.changed(&review, BranchReviewChange::Updated);

        Ok(())
    }

    async fn edit_ended(&self, edit_id: &str, outcome: EditOutcome) -> Result<(), ReviewError> {
        let (edit, discussion, review, _turn) = self.edited(edit_id).await?;
        let status = match outcome {
            EditOutcome::Done => ReviewEditStatus::Done,
            EditOutcome::Failed(error) => ReviewEditStatus::Failed { error },
            EditOutcome::Stopped => ReviewEditStatus::Stopped,
        };
        let main = self.main_checkout(&review.project_id).await;
        let store = self.store.clone();
        let review = blocking(move || {
            let left = match &edit.before {
                Some(before) => main.and_then(|main| left(&store, &main, &review, before)),
                None => Ok(None),
            };
            match left {
                Ok(None) => store.finish_review_edit(&edit.id, &status, None)?,
                Ok(Some((after, files))) => {
                    let fixed = status == ReviewEditStatus::Done;
                    store.finish_review_edit(&edit.id, &status, Some((&after, &files)))?;
                    if fixed {
                        settle_finding(&store, &discussion, true)?;
                    }
                    carry_story(&store, &review.id)?;
                    true
                }
                // It ends all the same: nothing else may run until it does.
                Err(error) => {
                    let unread = format!("What it left in the files could not be read: {error}");
                    let error = if let ReviewEditStatus::Failed { error } = status {
                        format!("{error}\n{unread}")
                    } else {
                        unread
                    };
                    let status = ReviewEditStatus::Failed { error };
                    store.finish_review_edit(&edit.id, &status, None)?
                }
            };
            Ok::<_, ReviewError>(review)
        })
        .await?;
        self.changed(&review, BranchReviewChange::Updated);

        Ok(())
    }

    /// What an edit changed. Never changes.
    pub async fn edit_changes(&self, edit_id: String) -> Result<WorktreeChanges, ReviewError> {
        let store = self.store.clone();
        let (review, before, after) = blocking(move || {
            let (edit, discussion) = known_edit(&store, &edit_id)?;
            let step = edit
                .made
                .ok_or_else(|| ReviewError::NotFound("This edit changed nothing".into()))?;
            let read = |id: &str| {
                store
                    .review_revision(id)?
                    .ok_or_else(|| ReviewError::NotFound(format!("No revision {id}")))
            };
            Ok::<_, ReviewError>((
                known(&store, &discussion.review_id)?,
                read(&step.before)?,
                read(&step.after)?,
            ))
        })
        .await?;
        let main = self.main_checkout(&review.project_id).await?;

        blocking(move || between(&main, &before.capture, &after.capture)).await
    }

    /// Take back what an edit changed, and nothing else. Refused, with nothing
    /// changed, when that is not as the edit left it.
    pub async fn undo_edit(self: &Arc<Self>, edit_id: String) -> Result<EditUndo, ReviewError> {
        let service = Arc::clone(self);
        to_the_end(async move { service.undo_edit_now(&edit_id).await }).await
    }

    async fn undo_edit_now(&self, edit_id: &str) -> Result<EditUndo, ReviewError> {
        let refused = |reason: String| Ok(EditUndo::Refused { reason });
        let (store, id) = (self.store.clone(), edit_id.to_owned());
        let review = blocking(move || known(&store, &known_edit(&store, &id)?.1.review_id)).await?;
        let main = self.main_checkout(&review.project_id).await?;

        // The files first, then the review, as an edit takes them.
        let (root, of) = (main.clone(), review.clone());
        let worktree = match blocking(move || editable(&root, &of)).await {
            Ok(worktree) => worktree,
            Err(error) => return refused(error.to_string()),
        };
        let (turns, at) = (self.sessions.turns.clone(), worktree.clone());
        let hold = blocking(move || Ok::<_, ReviewError>(turns.try_edit(&at))).await?;
        let Some(_hold) = hold else {
            let reason = "An agent is changing the branch's files. Undo once it is done.";
            return refused(reason.into());
        };
        let (edit, discussion, review, _turn) = self.edited(edit_id).await?;
        let Some(made) = edit.made.clone().filter(|_| edit.undone.is_none()) else {
            return refused("There is nothing to undo".into());
        };

        let store = self.store.clone();
        let (review, outcome) = blocking(move || {
            let read = |id: &str| {
                store
                    .review_revision(id)?
                    .ok_or_else(|| ReviewError::NotFound(format!("No revision {id}")))
            };
            let (before, after) = (read(&made.before)?, read(&made.after)?);
            let review = refresh(&store, &main, review)?;
            if let Err(refusal) = undo(&worktree, &before.capture, &after.capture)? {
                let reason = refusal.to_string();
                return Ok((review, EditUndo::Refused { reason }));
            }
            let from = review.revision.id.clone();
            let review = refresh(&store, &main, review)?;
            let step = RevisionStep {
                before: from,
                after: review.revision.id.clone(),
            };
            store.undo_review_edit(&edit.id, &step)?;
            let others = store.review_edits(&review.id)?;
            let still_fixed = others.iter().any(|other| {
                other.discussion_id == discussion.id
                    && other.status == ReviewEditStatus::Done
                    && other.made.is_some()
                    && other.undone.is_none()
            });
            if !still_fixed {
                settle_finding(&store, &discussion, false)?;
            }
            carry_story(&store, &review.id)?;
            Ok::<_, ReviewError>((review, EditUndo::Undone))
        })
        .await?;
        self.changed(&review, BranchReviewChange::Updated);

        Ok(outcome)
    }

    /// Start a discussion on a finding's code, to fix it there. The finding is
    /// fixed once an edit in it has changed something.
    pub async fn fix_finding(
        &self,
        review_id: String,
        finding_id: String,
    ) -> Result<ReviewDiscussion, ReviewError> {
        let (store, id) = (self.store.clone(), review_id);
        let review = blocking(move || known(&store, &id)).await?;
        let main = self.main_checkout(&review.project_id).await?;
        let store = self.store.clone();
        let (review, started) = blocking(move || {
            let chunks = store.review_chunks(&review.revision.id)?;
            let placed = findings::placed(&store, Some(&main), &review, &chunks)?
                .into_iter()
                .find(|placed| placed.finding.id == finding_id)
                .ok_or_else(|| ReviewError::NotFound(format!("No finding {finding_id}")))?;
            let finding = &placed.finding;
            if finding.status != FindingStatus::Open {
                return Err(ReviewError::Invalid("This finding is closed by now".into()));
            }
            let anchor = anchor_of(&main, &review, &chunks, finding, placed.placement)?;
            let discussion = store.create_review_discussion(
                NewReviewDiscussion {
                    id: &new_review_discussion_id(),
                    review_id: &review.id,
                    anchor: &anchor,
                    question: &format!("Fix this: {}", finding.reported.title),
                    finding_id: Some(&finding.id),
                },
                &timestamp(Utc::now()),
            )?;
            let lines = Some(discussions::read_on(&anchor));
            let edits = Vec::new();
            Ok((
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

    /// Whether an edit is changing the review's files, or is about to.
    pub(super) async fn edit_runs(&self, review_id: &str) -> Result<bool, ReviewError> {
        let (store, id) = (self.store.clone(), review_id.to_owned());

        blocking(move || store.review_edit_runs(&id)).await
    }
}

/// The revision an edit that began on `before` made, and the files that differ;
/// `None` when it changed nothing.
fn left(
    store: &LocalChatStore,
    main: &Path,
    review: &ReviewRecord,
    before: &str,
) -> Result<Option<(String, Vec<String>)>, ReviewError> {
    let began = store
        .review_revision(before)?
        .ok_or_else(|| ReviewError::NotFound(format!("No revision {before}")))?;
    // `refresh` makes nothing of a branch it cannot see, which is not nothing.
    editable(main, review)?;
    let review = refresh(store, main, review.clone())?;
    let (before, after) = (&began.capture, &review.revision.capture);
    let mut files = changed_between(main, Some(before.tip()), after.tip())?;
    let kept =
        |file: &&vertebrae_worktree_changes::capture::OmittedFile| !before.omitted.contains(file);
    files.extend(
        after
            .omitted
            .iter()
            .filter(kept)
            .map(|file| file.path.clone()),
    );

    Ok((!files.is_empty()).then(|| (review.revision.id, files.into_iter().collect())))
}
