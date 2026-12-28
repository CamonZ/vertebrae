//! Tauri-free review-story orchestration: hunk partitioning, prompting,
//! multi-part composition, and the stories told.

pub mod diagrams;
pub mod parts;
pub mod prompt;
pub mod told;

use serde::{Deserialize, Serialize};
use std::time::Duration;

pub use diagrams::Diagram;
pub use parts::{
    joined, merged, partition, plan, Asking, Limits, Progress, Question, ReviewStoryPhase,
    StoryRunFailure, StoryRunProgress, StoryRunProgressSink, StoryStop, LIMITS,
};
pub use prompt::{
    amend_schema, compose_prompt, compose_schema, preamble, Ask, Brief, ComposePart,
    ComposeSection, Subject, ToldHunk, COMPOSE_RULES, INSTRUCTIONS, WHY_RULE,
};

/// A hunk's patch is cut to this many bytes in the prompt.
pub const MAX_PATCH_BYTES: usize = 8_000;
/// The model reads the PR and may open files; it gets this long.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(600);

/// Error returned by review-story operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryError {
    pub message: String,
}

impl std::fmt::Display for StoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StoryError {}

pub fn invalid(message: &str) -> StoryError {
    StoryError {
        message: message.into(),
    }
}

/// The PR of a reviewed branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ReviewStoryPr {
    pub owner: String,
    pub repo: String,
    pub number: u32,
}

/// A hunk as the model reads it: `id` is what its answer names it by.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct StoryHunk {
    pub id: String,
    pub path: String,
    /// The enclosing declarations (`impl GhCliAuth > fn resolve`); empty at
    /// a file's top level or when unknown.
    pub scope: String,
    pub patch: String,
}

/// A chapter as the model wrote it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct DraftChapter {
    pub title: String,
    pub summary: String,
    pub refs: Vec<DraftRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct DraftRef {
    /// A hunk id from the request, if the model kept to them.
    pub hunk: String,
    pub why: String,
}

/// The story as the model wrote it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ReviewStoryDraft {
    /// What the change does, in a few words.
    pub title: String,
    pub explanation: String,
    pub chapters: Vec<DraftChapter>,
    /// What nobody has shown to work. Only a review's page asks for this and
    /// for diagrams, whose parts name hunks as `refs` do.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(skip))]
    pub unverified: Vec<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(skip))]
    pub diagrams: Vec<Diagram<String>>,
}

/// An existing chapter an amendment may add hunks to.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ChapterOutline {
    pub title: String,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct StoryOutline {
    pub explanation: String,
    pub chapters: Vec<ChapterOutline>,
}

/// New chapters, if any, then where each hunk goes: `chapter` counts the
/// existing chapters first, then the new ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ReviewStoryAmendment {
    pub chapters: Vec<NewChapter>,
    pub refs: Vec<PlacedRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct NewChapter {
    pub title: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PlacedRef {
    pub hunk: String,
    pub chapter: u32,
    pub why: String,
}
