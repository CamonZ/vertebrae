//! Typed links from a private discussion to GitHub review threads and
//! comments. Every entry point that stores links (capturing an anchor,
//! writing a new anchor, adding links) goes through [`merged_links`], so the
//! catalog holds the same invariants whichever command wrote them.

use super::super::valid_github_node_id;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The most links one discussion keeps, as Sacrum's payload accepts.
pub const MAX_REVIEW_THREAD_LINKS: usize = 100;

/// What a discussion's link to a GitHub review thread means: `context`, the
/// thread's comments go into its turns; `posted`, the discussion wrote that
/// thread (or, with `commentId`, that reply). Provenance only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ReviewThreadLinkKind {
    Context,
    Posted,
}

/// A typed link from a private discussion to a GitHub thread or comment, by
/// GitHub node ID. Discussions and threads are peers on a line; the links
/// are what join them. Only a `posted` link names a comment (the reply the
/// discussion posted); a `context` link reads a whole thread.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThreadLink {
    pub kind: ReviewThreadLinkKind,
    #[serde(alias = "thread_id")]
    pub thread_id: String,
    #[serde(alias = "comment_id", default)]
    pub comment_id: Option<String>,
}

/// Why links were refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewThreadLinkError {
    /// A thread or comment ID is not a GitHub node ID.
    InvalidNodeId,
    /// A `context` link names a comment.
    CommentOnContext,
    /// More than [`MAX_REVIEW_THREAD_LINKS`] links.
    TooMany,
}

impl ReviewThreadLinkError {
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidNodeId => "That is not a GitHub review thread or comment ID.",
            Self::CommentOnContext => "A thread read as context names no comment.",
            Self::TooMany => "A discussion links at most 100 GitHub threads and comments.",
        }
    }
}

impl ReviewThreadLink {
    pub(in super::super) fn context(thread_id: String) -> Self {
        Self {
            kind: ReviewThreadLinkKind::Context,
            thread_id,
            comment_id: None,
        }
    }

    /// Both IDs are GitHub node IDs, checked as the adapter checks the
    /// threads it writes to, and only a posted link names a comment.
    pub(in super::super) fn check(&self) -> Result<(), ReviewThreadLinkError> {
        if !valid_github_node_id(&self.thread_id)
            || !self.comment_id.as_deref().is_none_or(valid_github_node_id)
        {
            return Err(ReviewThreadLinkError::InvalidNodeId);
        }
        if self.kind == ReviewThreadLinkKind::Context && self.comment_id.is_some() {
            return Err(ReviewThreadLinkError::CommentOnContext);
        }
        Ok(())
    }

    pub(super) fn into_wire(self) -> Value {
        json!({
            "kind": self.kind,
            "thread_id": self.thread_id,
            "comment_id": self.comment_id,
        })
    }
}

/// `links` with `added` appended, each link at most once, in first-seen
/// order. Every added link must be valid, and the result within
/// [`MAX_REVIEW_THREAD_LINKS`].
pub(in super::super) fn merged_links(
    links: &[ReviewThreadLink],
    added: impl IntoIterator<Item = ReviewThreadLink>,
) -> Result<Vec<ReviewThreadLink>, ReviewThreadLinkError> {
    let mut merged = links.to_vec();
    for link in added {
        link.check()?;
        if !merged.contains(&link) {
            merged.push(link);
        }
    }
    if merged.len() > MAX_REVIEW_THREAD_LINKS {
        return Err(ReviewThreadLinkError::TooMany);
    }
    Ok(merged)
}

/// A generated link: valid or not, of either kind, with or without a
/// comment; and whether it is valid, by an oracle apart from
/// [`ReviewThreadLink::check`].
#[cfg(test)]
pub(in super::super) fn draw_link(tc: &hegel::TestCase) -> (ReviewThreadLink, bool) {
    use hegel::generators as gs;
    let thread_id: String = tc.draw(gs::sampled_from(vec![
        "PRRT_a".to_string(),
        "PRRT_b".to_string(),
        "not an id".to_string(),
    ]));
    let comment_id: Option<String> = tc.draw(gs::sampled_from(vec![
        None,
        Some("PRRC_a".to_string()),
        Some("PRRC_b".to_string()),
        Some("bad id".to_string()),
    ]));
    let kind = if tc.draw(gs::booleans()) {
        ReviewThreadLinkKind::Context
    } else {
        ReviewThreadLinkKind::Posted
    };
    let valid = thread_id != "not an id"
        && comment_id.as_deref() != Some("bad id")
        && (kind == ReviewThreadLinkKind::Posted || comment_id.is_none());
    (
        ReviewThreadLink {
            kind,
            thread_id,
            comment_id,
        },
        valid,
    )
}
