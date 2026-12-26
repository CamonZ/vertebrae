//! Tauri-free review-thread data models, link validation, and anchor catalog
//! home classification.

pub mod links;
pub use links::*;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::review_anchors::{selected_text_matches, AnchorError, ReviewLineRange};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "UPPERCASE")]
pub enum ReviewThreadSide {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum ReviewThreadHome {
    Worktree,
    ToolCall,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum ReviewThreadStatus {
    Open,
    Outdated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum ReviewThreadOrigin {
    Local,
}

/// Complete anchor and current position. Snake-case aliases decode Sacrum rows;
/// the desktop IPC contract uses camelCase.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ReviewThreadInput {
    #[serde(alias = "parent_chat_id")]
    pub parent_chat_id: String,
    pub path: String,
    pub side: ReviewThreadSide,
    #[serde(alias = "home_kind")]
    pub home_kind: ReviewThreadHome,
    #[serde(alias = "tool_use_id")]
    pub tool_use_id: Option<String>,
    #[serde(alias = "original_commit_id")]
    pub original_commit_id: String,
    #[serde(alias = "original_blob_id")]
    pub original_blob_id: String,
    #[serde(alias = "original_start_line")]
    pub original_start_line: u32,
    #[serde(alias = "original_line")]
    pub original_line: u32,
    #[serde(alias = "start_line")]
    pub start_line: Option<u32>,
    pub line: Option<u32>,
    pub status: ReviewThreadStatus,
    #[serde(alias = "outdated_noted")]
    pub outdated_noted: bool,
    #[serde(alias = "origin_kind")]
    pub origin_kind: ReviewThreadOrigin,
    /// A local origin identity (a full-file discussion's `full-file:` key);
    /// never a GitHub thread, which is a link.
    #[serde(alias = "origin_ref")]
    pub origin_ref: Option<String>,
    #[serde(default)]
    pub links: Vec<ReviewThreadLink>,
}

impl ReviewThreadInput {
    pub fn into_wire(self) -> Value {
        json!({
            "parent_chat_id": self.parent_chat_id,
            "path": self.path,
            "side": self.side,
            "home_kind": self.home_kind,
            "tool_use_id": self.tool_use_id,
            "original_commit_id": self.original_commit_id,
            "original_blob_id": self.original_blob_id,
            "original_start_line": self.original_start_line,
            "original_line": self.original_line,
            "start_line": self.start_line,
            "line": self.line,
            "status": self.status,
            "outdated_noted": self.outdated_noted,
            "origin_kind": self.origin_kind,
            "origin_ref": self.origin_ref,
            "links": self.links.into_iter().map(ReviewThreadLink::into_wire).collect::<Vec<_>>(),
            "deleted": false,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ReviewThread {
    pub thread_id: Uuid,
    pub revision: u32,
    pub checkout_path: Option<String>,
    pub payload: ReviewThreadInput,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ReviewThreadChange {
    pub project_id: String,
    pub installation_id: String,
    pub thread_id: Uuid,
    pub revision: u64,
    pub payload: Value,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum ReviewAnchorError {
    NotRepository,
    UnbornHead,
    InvalidPath,
    InvalidRange,
    ContentUnavailable,
    CatalogUnavailable,
    ParentUnavailable,
    Git,
}

impl From<git2::Error> for ReviewAnchorError {
    fn from(error: git2::Error) -> Self {
        tracing::warn!(code = ?error.code(), class = ?error.class(), "review_anchor_git_failed");
        Self::Git
    }
}

/// Core reads keep their own detail; the wire keeps its coarse kinds.
impl From<AnchorError> for ReviewAnchorError {
    fn from(error: AnchorError) -> Self {
        match error {
            AnchorError::NotRepository => Self::NotRepository,
            AnchorError::UnbornHead => Self::UnbornHead,
            AnchorError::InvalidPath => Self::InvalidPath,
            AnchorError::InvalidRange => Self::InvalidRange,
            AnchorError::Unreadable => Self::ContentUnavailable,
            AnchorError::MissingCommit | AnchorError::Git => Self::Git,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReviewAnchorSource {
    Worktree {
        commit: Option<String>,
    },
    FullFile {
        turn: Option<ReviewAnchorTurn>,
    },
    ToolCall {
        #[serde(rename = "chatId")]
        chat_id: String,
        #[serde(rename = "toolUseId")]
        tool_use_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ReviewAnchorTurn {
    pub session_id: String,
    pub turn_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ReviewAnchorLocation {
    pub path: String,
    pub side: ReviewThreadSide,
    pub source: ReviewAnchorSource,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct CapturedReviewAnchor {
    pub original_commit_id: String,
    pub original_blob_id: String,
    /// The captured lines, as the retained blob has them.
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ReviewAnchorParent {
    pub chat_id: String,
    pub project_path: Option<String>,
}

/// What a discussion is about: code the user selected (checked against what
/// is captured), a scored code entity anchored on the lines of it the diff
/// shows (checked the same way), or the lines a GitHub review thread is on,
/// whose anchor GitHub owns, so the captured lines are read here rather than
/// sent.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReviewAnchorSubject {
    Selection {
        #[serde(rename = "selectedText")]
        selected_text: String,
    },
    CodeEntity {
        #[serde(rename = "selectedText")]
        selected_text: String,
        entity: ReviewCodeEntity,
    },
    GithubThread {
        #[serde(rename = "githubThreadId")]
        github_thread_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReviewCodeEntity {
    Function {
        path: String,
        name: Option<String>,
        start: u32,
        end: u32,
    },
    Block {
        path: String,
        start: u32,
        end: u32,
    },
    File {
        path: String,
    },
    Diff {
        path: String,
    },
}

const ENTITY_ORIGIN: &str = "entity:";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ReviewAnchorRequest {
    pub worktree: String,
    pub thread_id: Uuid,
    pub location: ReviewAnchorLocation,
    pub range: ReviewLineRange,
    pub subject: ReviewAnchorSubject,
    pub parent: Option<ReviewAnchorParent>,
    /// GitHub threads the new discussion reads from its first turn (the
    /// selection box's "Include thread" chips).
    #[serde(default)]
    pub links: Vec<ReviewThreadLink>,
}

/// Where a new thread lives in the catalog: its home kind, tool call, local
/// origin identity and links. The origin identity and the links are apart:
/// a full-file discussion keeps its `full-file:` key in `origin_ref`, and a
/// GitHub thread is only ever a link.
#[derive(Debug, PartialEq, Eq)]
pub struct CatalogHome {
    pub home_kind: ReviewThreadHome,
    pub tool_use_id: Option<String>,
    pub origin_ref: Option<String>,
    pub links: Vec<ReviewThreadLink>,
}

/// The catalog home of a new thread. A GitHub thread's discussion is
/// anchored only on worktree content and reads that thread; every link
/// names GitHub nodes.
pub fn catalog_home(
    source: &ReviewAnchorSource,
    subject: &ReviewAnchorSubject,
    requested: Vec<ReviewThreadLink>,
) -> Result<CatalogHome, ReviewAnchorError> {
    let home = |home_kind, tool_use_id, origin_ref| CatalogHome {
        home_kind,
        tool_use_id,
        origin_ref,
        links: Vec::new(),
    };
    let mut catalog = match source {
        ReviewAnchorSource::ToolCall { tool_use_id, .. } => {
            home(ReviewThreadHome::ToolCall, Some(tool_use_id.clone()), None)
        }
        ReviewAnchorSource::Worktree { .. } => home(ReviewThreadHome::Worktree, None, None),
        // The catalog's worktree home supports local origin references. Keep
        // the full-file identity alongside its retained blob and checkout.
        ReviewAnchorSource::FullFile { turn } => {
            let identity = match turn {
                Some(turn) => serde_json::json!([turn.session_id, turn.turn_id]).to_string(),
                None => "null".into(),
            };
            home(
                ReviewThreadHome::Worktree,
                None,
                Some(format!("full-file:{identity}")),
            )
        }
    };
    let worktree = matches!(source, ReviewAnchorSource::Worktree { .. });
    let own = match subject {
        ReviewAnchorSubject::GithubThread { github_thread_id } => {
            if !worktree || !vertebrae_github::is_valid_node_id(github_thread_id) {
                return Err(ReviewAnchorError::ContentUnavailable);
            }
            Some(ReviewThreadLink::context(github_thread_id.clone()))
        }
        ReviewAnchorSubject::CodeEntity { entity, .. } => {
            if !worktree {
                return Err(ReviewAnchorError::ContentUnavailable);
            }
            let entity =
                serde_json::to_string(entity).map_err(|_| ReviewAnchorError::ContentUnavailable)?;
            catalog.origin_ref = Some(format!("{ENTITY_ORIGIN}{entity}"));
            None
        }
        ReviewAnchorSubject::Selection { .. } => None,
    };
    catalog.links = merged_links(&[], own.into_iter().chain(requested))
        .map_err(|_| ReviewAnchorError::ContentUnavailable)?;
    Ok(catalog)
}

/// Whether the captured lines are what the discussion is about.
pub fn subject_matches(snippet: &str, subject: &ReviewAnchorSubject) -> bool {
    match subject {
        ReviewAnchorSubject::Selection { selected_text }
        | ReviewAnchorSubject::CodeEntity { selected_text, .. } => {
            selected_text_matches(snippet, selected_text)
        }
        ReviewAnchorSubject::GithubThread { .. } => true,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ReviewMappingRequest {
    pub thread_id: Uuid,
    pub original_blob_id: String,
    pub range: ReviewLineRange,
    pub location: ReviewAnchorLocation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum ReviewMappingStatus {
    Open,
    Outdated,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct MappedReviewThread {
    pub thread_id: Uuid,
    pub start_line: Option<u32>,
    pub line: Option<u32>,
    pub status: ReviewMappingStatus,
}

/// Where a selection's lines are in another version of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct MappedReviewRange {
    pub start_line: Option<u32>,
    pub line: Option<u32>,
    pub status: ReviewMappingStatus,
}

/// A discussion (chat session `session_id`) on `thread`, in `worktree`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct DiscussionEditRequest {
    pub project_id: String,
    pub worktree: String,
    pub session_id: String,
    pub thread: ReviewMappingRequest,
}
