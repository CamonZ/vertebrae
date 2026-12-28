//! Surface-agnostic review anchors: reading a file's text from a commit or
//! the working tree, retaining/releasing thread Git blob refs, and following
//! a line range across an edit. Local review threads and published (GitHub)
//! threads both build on these.

pub mod git_source;
pub mod line_map;
pub mod revisions;

use git2::{ErrorCode, Oid, Repository};
use std::{collections::BTreeMap, rc::Rc};
use uuid::Uuid;

pub use git_source::{commit_file, open_head, read_text, working_file, Source};
pub use line_map::{map_range, numbered_lines, LineMap, ReviewLineRange};
pub use revisions::{file_at, follow, text_at, DiscussedLines};

/// Why an anchor could not be read or followed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorError {
    NotRepository,
    UnbornHead,
    /// The commit is not in the local object database (fetch to verify).
    MissingCommit,
    InvalidPath,
    /// The range is empty, starts at 0, or reaches past the content; also a
    /// published anchor on a file its commit does not have.
    InvalidRange,
    /// Not a text blob within the size limit.
    Unreadable,
    Git,
}

impl From<git2::Error> for AnchorError {
    fn from(error: git2::Error) -> Self {
        tracing::warn!(code = ?error.code(), class = ?error.class(), "review_anchor_git_failed");
        Self::Git
    }
}

/// The Git reference retaining a local review thread's original file blob.
pub fn ref_name(thread: Uuid) -> String {
    format!("refs/vertebrae/threads/{thread}")
}

/// Retain `bytes` as a Git blob pinned by `refs/vertebrae/threads/<thread>`.
/// Fails if the reference already exists.
pub fn capture_blob_ref(repo: &Repository, thread: Uuid, bytes: &[u8]) -> Result<Oid, AnchorError> {
    let blob = repo.blob(bytes)?;
    repo.reference(
        &ref_name(thread),
        blob,
        false,
        "retain review thread anchor",
    )?;
    Ok(blob)
}

/// Update `refs/vertebrae/threads/<thread>` to point at a newly written blob
/// for `bytes` (force-updating the ref when following a discussion edit).
pub fn update_blob_ref(repo: &Repository, thread: Uuid, bytes: &[u8]) -> Result<Oid, AnchorError> {
    let blob = repo.blob(bytes)?;
    repo.reference(&ref_name(thread), blob, true, "follow discussion edit")?;
    Ok(blob)
}

/// Restore `refs/vertebrae/threads/<thread>` to point at an existing `blob`.
pub fn restore_blob_ref(repo: &Repository, thread: Uuid, blob: Oid) -> Result<(), AnchorError> {
    repo.reference(
        &ref_name(thread),
        blob,
        true,
        "restore review thread anchor",
    )?;
    Ok(())
}

/// Delete `refs/vertebrae/threads/<thread>` if present; idempotent when absent.
pub fn release_ref(repo: &Repository, thread: Uuid) -> Result<(), git2::Error> {
    match repo.find_reference(&ref_name(thread)) {
        Ok(mut reference) => reference.delete(),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Whether `actual` (the captured file snippet) matches the renderer's `selected` text.
pub fn selected_text_matches(actual: &str, selected: &str) -> bool {
    let snippet = actual.strip_suffix('\n').unwrap_or(actual);
    // The renderer may normalize CRLF, but the Git blob preserves exact bytes.
    let normalized = actual.replace("\r\n", "\n");
    snippet == selected || normalized.strip_suffix('\n').unwrap_or(&normalized) == selected
}

/// Where a published anchor lands on the shown side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublishedPlacement {
    /// The anchored lines are unchanged; they now sit at this range.
    Mapped(ReviewLineRange),
    /// Edits changed the anchored lines: `lines` are the published lines
    /// changed or removed (empty when lines were only inserted inside).
    Edited { lines: Vec<u32> },
    /// The file is absent from the shown side.
    Missing,
}

/// Lines `range` of `path` as published at `published`, to follow onto
/// `shown`.
#[derive(Clone, Copy, Debug)]
pub struct PublishedAnchor<'a> {
    pub published: Oid,
    pub shown: Source,
    pub path: &'a str,
    pub range: ReviewLineRange,
}

/// Place many published anchors at once. Anchors sharing a file and a pair
/// of sides read and diff that file once. Results keep the input order.
pub fn place_published_anchors(
    repo: &Repository,
    anchors: &[PublishedAnchor<'_>],
) -> Vec<Result<PublishedPlacement, AnchorError>> {
    let mut groups: BTreeMap<(Oid, Source, &str), Vec<usize>> = BTreeMap::new();
    for (index, anchor) in anchors.iter().enumerate() {
        groups
            .entry((anchor.published, anchor.shown, anchor.path))
            .or_default()
            .push(index);
    }
    let mut texts = Texts::new(repo);
    let mut placed = vec![Err(AnchorError::Git); anchors.len()];
    for ((published, shown, path), indices) in groups {
        let pair = texts
            .text(Source::Commit(published), path)
            .and_then(|original| original.ok_or(AnchorError::InvalidRange))
            .and_then(|original| Ok((original, texts.text(shown, path)?)));
        let map = match &pair {
            Err(error) => Err(*error),
            Ok((_, None)) => Ok(None),
            Ok((original, Some(current))) => LineMap::new(original, current).map(Some),
        };
        for index in indices {
            placed[index] = match &map {
                Err(error) => Err(*error),
                // Still an anchor on the published file, even when the shown
                // side lacks the file.
                Ok(None) => pair
                    .as_ref()
                    .map_err(|error| *error)
                    .and_then(|(original, _)| anchors[index].range.slice(original))
                    .map(|_| PublishedPlacement::Missing),
                Ok(Some(map)) => {
                    let range = anchors[index].range;
                    match map.map(range) {
                        Ok(Some(mapped)) => Ok(PublishedPlacement::Mapped(mapped)),
                        Ok(None) => map
                            .edited_lines(range)
                            .map(|lines| PublishedPlacement::Edited { lines }),
                        Err(error) => Err(error),
                    }
                }
            };
        }
    }
    placed
}

/// A file's text, `None` when absent.
type Text = Result<Option<Rc<[u8]>>, AnchorError>;

/// File texts, read at most once per source and path; failures included.
pub struct Texts<'r> {
    repo: &'r Repository,
    read: BTreeMap<(Source, String), Text>,
}

impl<'r> Texts<'r> {
    pub fn new(repo: &'r Repository) -> Self {
        Self {
            repo,
            read: BTreeMap::new(),
        }
    }

    /// The text of `path` at `source`; `None` when the file is absent.
    pub fn text(&mut self, source: Source, path: &str) -> Text {
        let repo = self.repo;
        self.read
            .entry((source, path.to_owned()))
            .or_insert_with(|| Ok(read_text(repo, source, path)?.map(Rc::from)))
            .clone()
    }
}

#[cfg(test)]
mod tests;
