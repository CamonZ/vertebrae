//! What the model is asked: its instructions, the answer's shape, and the
//! prompt of the PR, its ticket and its hunks.

use serde_json::{json, Value};

use super::{
    invalid, ReviewStoryRequest, StoryOutline, MAX_HUNKS, MAX_PATCH_BYTES, MAX_PROMPT_BYTES,
};
use crate::commands::CommandError;

pub(super) const INSTRUCTIONS: &str = "You write review stories for pull requests. A review story lets a reviewer read a PR's hunks in an order that makes sense of them. You may read files in the working directory for context. Do not modify files or run commands that change anything.";

pub(super) const STORY_RULES: &str = "Write the review story.
- explanation: two to five plain sentences on what the PR does and why, for someone who has not read it.
- chapters: in reading order. A title says what the reader learns, in sentence case. A summary is one or two sentences.
- refs: each chapter's hunks in reading order, named by their id exactly as given. Place every hunk exactly once.
- why: one line on what this hunk adds to its chapter, checkable in the code. No guesses about intent.
Put plumbing (imports, re-exports, defaults) in a last chapter of its own.";

pub(super) const AMEND_RULES: &str = "The PR changed since its story was written. Place each hunk below in the story without rewriting it.
- refs: every hunk below exactly once, named by its id exactly as given, with the chapter it belongs to and one line on what it adds there, checkable in the code.
- chapter: the number of an existing chapter (0 is the first), or of a new one: new chapters are numbered after the existing ones, in the order you list them.
- chapters: only the new chapters, if a hunk fits no existing one; a title says what the reader learns, a summary is one or two sentences.";

pub(super) fn story_schema() -> Value {
    let text = json!({ "type": "string" });
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["explanation", "chapters"],
        "properties": {
            "explanation": text,
            "chapters": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["title", "summary", "refs"],
                    "properties": {
                        "title": text,
                        "summary": text,
                        "refs": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "additionalProperties": false,
                                "required": ["hunk", "why"],
                                "properties": { "hunk": text, "why": text }
                            }
                        }
                    }
                }
            }
        }
    })
}

pub(super) fn amend_schema() -> Value {
    let text = json!({ "type": "string" });
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["chapters", "refs"],
        "properties": {
            "chapters": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["title", "summary"],
                    "properties": { "title": text, "summary": text }
                }
            },
            "refs": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["hunk", "chapter", "why"],
                    "properties": {
                        "hunk": text,
                        "chapter": { "type": "integer", "minimum": 0 },
                        "why": text
                    }
                }
            }
        }
    })
}

/// `text` cut to at most `max` bytes, on a character boundary.
pub(super) fn cut(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], true)
}

/// The ticket's title and description, for context.
pub struct TicketContext {
    pub title: String,
    pub description: Option<String>,
}

/// The prompt: the PR, its ticket, the story so far when amending, then
/// the hunks. Refused past [`MAX_HUNKS`] hunks or [`MAX_PROMPT_BYTES`].
pub(super) fn prompt(
    request: &ReviewStoryRequest,
    scores: Option<&crate::comparison_scoring::artifact::Index>,
    ticket: Option<&TicketContext>,
    outline: Option<&StoryOutline>,
) -> Result<String, CommandError> {
    if request.hunks.is_empty() {
        return Err(invalid("A story needs at least one hunk."));
    }
    if request.hunks.len() > MAX_HUNKS {
        return Err(invalid(&format!(
            "This PR has {} hunks; a story can be written for at most {MAX_HUNKS}.",
            request.hunks.len()
        )));
    }
    let pr = &request.pr;
    let mut out = String::new();
    out.push_str(if outline.is_some() {
        AMEND_RULES
    } else {
        STORY_RULES
    });
    out.push_str(&format!(
        "\n\n# Pull request\n{}/{}#{}",
        pr.owner, pr.repo, pr.number
    ));
    if let Some(title) = request.pr_title.as_deref().filter(|t| !t.trim().is_empty()) {
        out.push_str(&format!(": {title}"));
    }
    if let Some(ticket) = ticket {
        out.push_str(&format!("\n\n# Ticket\n{}", ticket.title));
        if let Some(description) = ticket
            .description
            .as_deref()
            .filter(|d| !d.trim().is_empty())
        {
            out.push_str(&format!("\n\n{description}"));
        }
    }
    if let Some(outline) = outline {
        out.push_str(&format!(
            "\n\n# The story so far\n{}\n",
            outline.explanation
        ));
        for (index, chapter) in outline.chapters.iter().enumerate() {
            out.push_str(&format!(
                "\nChapter {index}: {}\n{}\n",
                chapter.title, chapter.summary
            ));
        }
    }
    out.push_str("\n\n# Hunks\n");
    for hunk in &request.hunks {
        let (patch, cut_short) = cut(&hunk.patch, MAX_PATCH_BYTES);
        out.push_str(&format!("\n## Hunk {}\nFile: {}\n", hunk.id, hunk.path));
        if !hunk.scope.is_empty() {
            out.push_str(&format!("In: {}\n", hunk.scope));
        }
        if let Some(hints) = scores
            .and_then(|files| files.get(&hunk.path))
            .and_then(|file| file.hints(hunk.walk_id.as_deref()?))
        {
            out.push_str(&format!(
                "Classifier hints (group plumbing last and check flagged concerns): {hints}\n"
            ));
        }
        out.push_str(&format!("```diff\n{patch}\n```\n"));
        if cut_short {
            out.push_str("(This hunk is longer; read the file for the rest.)\n");
        }
    }
    if out.len() > MAX_PROMPT_BYTES {
        return Err(invalid(
            "This PR is too large to write a story for in one pass.",
        ));
    }
    Ok(out)
}
