//! Re-exports typed review-thread links from `vertebrae-review-engine`.

pub use vertebrae_review_engine::review_threads::links::{
    merged_links, ReviewThreadLink, ReviewThreadLinkError,
};
#[cfg(test)]
pub use vertebrae_review_engine::review_threads::links::{
    ReviewThreadLinkKind, MAX_REVIEW_THREAD_LINKS,
};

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
