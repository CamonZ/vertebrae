//! Discussions a review owns: starting one on lines of a revision, and where
//! those lines are now.

use std::path::Path;

use serde::{Deserialize, Serialize};
use specta::Type;
use vertebrae_chat_runtime::store::{
    LocalChatStore, ReviewDiscussionAnchor, ReviewDiscussionRecord, ReviewRecord, ReviewRevision,
};
use vertebrae_review_engine::review_anchors::{
    AnchorError, DiscussedLines, ReviewLineRange, follow, selected_text_matches, text_at,
};
use vertebrae_review_engine::review_threads::ReviewThreadSide;
use vertebrae_worktree_changes::capture::Capture;
use vertebrae_worktree_changes::chunks::ChangeChunk;

use super::ReviewError;
use super::edits::{self, ReviewEdit};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReviewDiscussion {
    pub discussion: ReviewDiscussionRecord,
    /// `None` once the lines were changed or removed.
    pub lines: Option<DiscussedLines>,
    /// What it was asked to change, oldest first.
    pub edits: Vec<ReviewEdit>,
}

impl From<AnchorError> for ReviewError {
    fn from(error: AnchorError) -> Self {
        match error {
            AnchorError::InvalidPath | AnchorError::InvalidRange => {
                Self::Invalid("These lines are not in the file".into())
            }
            AnchorError::Unreadable => Self::Invalid("The file is not readable as text".into()),
            AnchorError::NotRepository
            | AnchorError::UnbornHead
            | AnchorError::MissingCommit
            | AnchorError::Git => Self::Unavailable("The repository could not be read".into()),
        }
    }
}

fn side_of(capture: &Capture, side: ReviewThreadSide) -> &str {
    match side {
        ReviewThreadSide::Left => &capture.merge_base,
        ReviewThreadSide::Right => capture.tip(),
    }
}

/// The lines `anchor` was read on.
pub(super) fn read_on(anchor: &ReviewDiscussionAnchor) -> DiscussedLines {
    DiscussedLines {
        path: anchor.path.clone(),
        range: anchor.range,
    }
}

/// Fails unless `anchor` is text of `revision`.
pub(super) fn check(
    main: &Path,
    revision: &ReviewRevision,
    anchor: &ReviewDiscussionAnchor,
) -> Result<(), ReviewError> {
    let commit = side_of(&revision.capture, anchor.side);
    let lines = text_at(main, commit, &read_on(anchor))?;
    if !selected_text_matches(&lines, &anchor.code) {
        return Err(ReviewError::Invalid(
            "The code changed since it was selected".into(),
        ));
    }

    Ok(())
}

/// The review's discussions, oldest first, with where each is now. One whose
/// lines cannot be found is listed all the same.
pub(super) fn placed(
    store: &LocalChatStore,
    main: Option<&Path>,
    review: &ReviewRecord,
    chunks: &[ChangeChunk],
) -> Result<Vec<ReviewDiscussion>, ReviewError> {
    let mut edits = edits::listed(store, main, review)?;
    store
        .review_discussions(&review.id)?
        .into_iter()
        .map(|discussion| {
            let anchor = &discussion.anchor;
            let lines = match store.review_revision(&anchor.revision_id)? {
                Some(read) if read.id == review.revision.id => Some(read_on(anchor)),
                Some(read) => main.and_then(|main| {
                    now(
                        main,
                        anchor,
                        &read.capture,
                        &review.revision.capture,
                        chunks,
                    )
                }),
                None => None,
            };

            Ok(ReviewDiscussion {
                edits: edits.remove(&discussion.id).unwrap_or_default(),
                discussion,
                lines,
            })
        })
        .collect()
}

/// Where `anchor`, read in `read`, is in `current`, whose chunks are `chunks`.
fn now(
    main: &Path,
    anchor: &ReviewDiscussionAnchor,
    read: &Capture,
    current: &Capture,
    chunks: &[ChangeChunk],
) -> Option<DiscussedLines> {
    let shown = chunks
        .iter()
        .filter(|_| anchor.side == ReviewThreadSide::Right)
        .find(|chunk| chunk.path == anchor.path && chunk.fingerprint == anchor.chunk)
        .and_then(|chunk| chunk.lines)
        .map(|lines| ReviewLineRange {
            start_line: lines.start,
            line: lines.end,
        });
    let sides = (side_of(read, anchor.side), side_of(current, anchor.side));

    follow(main, sides, &read_on(anchor), shown).unwrap_or_else(|error| {
        tracing::warn!(?error, path = anchor.path, "discussion not placed");
        None
    })
}
