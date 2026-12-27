//! Tauri-free PR review-story orchestration: hunk partitioning, prompting,
//! multi-part composition, a review's stories, and the older per-PR ones in
//! files and Sacrum artifacts.

pub mod diagrams;
pub mod local;
pub mod parts;
pub mod prompt;
pub mod told;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;
use vertebrae_core::{ArtifactLinkMetadata, GetArtifactByLogicalNameInput};

pub use diagrams::Diagram;
pub use parts::{
    joined, merged, partition, plan, Asking, Limits, Progress, Question, ReviewStoryPhase,
    StoryRunFailure, StoryRunProgress, StoryRunProgressSink, StoryStop, LIMITS,
};
pub use prompt::{
    amend_schema, compose_prompt, compose_schema, preamble, story_schema, Ask, Brief, ComposePart,
    ComposeSection, Subject, Telling, TicketContext, ToldHunk, COMPOSE_RULES, INSTRUCTIONS,
    WHY_RULE,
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

/// The PR a story is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ReviewStoryPr {
    pub owner: String,
    pub repo: String,
    pub number: u32,
}

impl ReviewStoryPr {
    /// The one name a ticket keeps the PR's story under.
    pub fn logical_name(&self) -> String {
        format!("review-story/{}/{}#{}", self.owner, self.repo, self.number)
    }

    pub fn filename(&self) -> String {
        format!(
            "review-story-{}-{}-{}.json",
            self.owner, self.repo, self.number
        )
    }

    pub fn validate(&self) -> Result<(), StoryError> {
        // A name of dots alone ("." or "..") is a path step, never a name.
        let part = |value: &str| {
            value.chars().any(|c| c != '.')
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        if part(&self.owner) && part(&self.repo) && self.number > 0 {
            Ok(())
        } else {
            Err(invalid(
                "Expected a GitHub owner, repository and PR number.",
            ))
        }
    }
}

/// A hunk as the model reads it: `id` is what its answer names it by.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct StoryHunk {
    #[cfg_attr(feature = "specta", specta(optional))]
    pub walk_id: Option<String>,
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

/// What a saved story records about itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ReviewStoryMeta {
    pub base: String,
    pub head: String,
    pub model: String,
}

pub fn address(ticket_id: String, pr: &ReviewStoryPr) -> GetArtifactByLogicalNameInput {
    GetArtifactByLogicalNameInput::new("task", ticket_id, pr.logical_name())
}

/// The metadata a saved story carries: the PR, the commits it was written
/// for, and the model that wrote it.
pub fn story_metadata(pr: &ReviewStoryPr, meta: &ReviewStoryMeta) -> ArtifactLinkMetadata {
    ArtifactLinkMetadata::new("review_story", "json", "discussion_model", "raw")
        .with_extension("pr", json!(pr))
        .with_extension("base", json!(meta.base))
        .with_extension("head", json!(meta.head))
        .with_extension("model", json!(meta.model))
}

/// Validate that a review story body is a JSON object.
pub fn validate_story_body(body: &str) -> Result<(), StoryError> {
    if serde_json::from_str::<Value>(body).is_ok_and(|value| value.is_object()) {
        Ok(())
    } else {
        Err(invalid("A review story is a JSON object."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr() -> ReviewStoryPr {
        ReviewStoryPr {
            owner: "acme".into(),
            repo: "widgets".into(),
            number: 42,
        }
    }

    #[test]
    fn a_pr_keeps_one_story_name_on_its_ticket() {
        assert_eq!(pr().logical_name(), "review-story/acme/widgets#42");
        assert_eq!(
            address("t-1".into(), &pr()),
            GetArtifactByLogicalNameInput::new("task", "t-1", "review-story/acme/widgets#42")
        );
    }

    #[test]
    fn a_pr_names_a_github_repository() {
        assert!(pr().validate().is_ok());
        assert!(ReviewStoryPr {
            repo: ".github".into(),
            ..pr()
        }
        .validate()
        .is_ok());
        for bad in [
            ReviewStoryPr {
                owner: "".into(),
                ..pr()
            },
            ReviewStoryPr {
                repo: "a/b".into(),
                ..pr()
            },
            ReviewStoryPr { number: 0, ..pr() },
            ReviewStoryPr {
                owner: "..".into(),
                ..pr()
            },
            ReviewStoryPr {
                repo: ".".into(),
                ..pr()
            },
            ReviewStoryPr {
                repo: "...".into(),
                ..pr()
            },
        ] {
            assert!(bad.validate().is_err());
        }
    }

    #[test]
    fn saved_stories_record_the_pr_commits_and_model() {
        let metadata = story_metadata(
            &pr(),
            &ReviewStoryMeta {
                base: "b1".into(),
                head: "h1".into(),
                model: "claude-sonnet-5-5".into(),
            },
        );
        assert_eq!(metadata.content_kind, "review_story");
        assert_eq!(
            metadata.extensions["pr"],
            json!({ "owner": "acme", "repo": "widgets", "number": 42 })
        );
    }
}
