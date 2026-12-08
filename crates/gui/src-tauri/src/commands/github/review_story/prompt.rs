use serde_json::{json, Value};

use super::{ReviewStoryRequest, StoryHunk, StoryOutline, MAX_PATCH_BYTES};

pub(super) const INSTRUCTIONS: &str = "You write review stories for pull requests. A review story lets a reviewer read a PR's hunks in an order that makes sense of them. You may read files in the working directory for context. Do not modify files or run commands that change anything.";

pub(super) const WHY_RULE: &str = "- why: what this hunk adds to its chapter, checkable in the code, no guesses about intent. Every hunk has one. As long as it needs to be: a few words for plumbing or a hunk the chapter's summary already explains, a few sentences for a hunk whose reason is not obvious. Never repeat one explanation across hunks.";

const CHAPTER_RULES: &str = "- chapters: in reading order. A title says what the reader learns, in sentence case. A summary is one or two sentences.
- refs: each chapter's hunks in reading order, named by their id exactly as given. Place every hunk exactly once.";

const PLUMBING_RULE: &str =
    "Put plumbing (imports, re-exports, defaults) in a last chapter of its own.";

pub(super) const COMPOSE_RULES: &str = "This PR was too large to read at once, so it was read in parts, each written as sections. Join the sections into one review story without rewriting them.
- explanation: two to five plain sentences on what the PR does and why, for someone who has not read it.
- chapters: in reading order. A title says what the reader learns, in sentence case. A summary is one or two sentences.
- sections: each chapter's sections in reading order, named by their id exactly as given. Place every section exactly once; sections from different parts that tell one thing belong in one chapter.
Put plumbing (imports, re-exports, defaults) in a last chapter of its own.";

#[derive(Debug, Clone, Copy)]
pub(super) enum Ask<'a> {
    Story,
    Part { number: usize, of: usize },
    Amend(&'a StoryOutline),
}

impl Ask<'_> {
    fn rules(&self) -> String {
        match self {
            Ask::Story => format!(
                "Write the review story.
- explanation: two to five plain sentences on what the PR does and why, for someone who has not read it.
{CHAPTER_RULES}
{WHY_RULE}
{PLUMBING_RULE}"
            ),
            Ask::Part { number, of } => format!(
                "This PR is too large to read at once, so it is read in parts: this is part {number} of {of}. Write the story of this part's hunks only; its chapters are joined with the other parts' afterwards.
- explanation: one to three plain sentences on what this part's hunks do.
{CHAPTER_RULES}
{WHY_RULE}
{PLUMBING_RULE}"
            ),
            Ask::Amend(_) => format!(
                "The PR changed since its story was written. Place each hunk below in the story without rewriting it.
- refs: every hunk below exactly once, named by its id exactly as given, with the chapter it belongs to.
- chapter: the number of an existing chapter (0 is the first), or of a new one: new chapters are numbered after the existing ones, in the order you list them.
- chapters: only the new chapters, if a hunk fits no existing one; a title says what the reader learns, a summary is one or two sentences.
{WHY_RULE}"
            ),
        }
    }

    pub(super) fn schema(&self) -> Value {
        match self {
            Ask::Story | Ask::Part { .. } => story_schema(),
            Ask::Amend(_) => amend_schema(),
        }
    }
}

fn closed(properties: Value) -> Value {
    let required: Vec<&String> = properties
        .as_object()
        .map_or(Vec::new(), |p| p.keys().collect());
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": required,
        "properties": properties,
    })
}

fn list(items: Value) -> Value {
    json!({ "type": "array", "items": items })
}

pub(super) fn story_schema() -> Value {
    let text = json!({ "type": "string" });
    closed(json!({
        "explanation": text,
        "chapters": list(closed(json!({
            "title": text,
            "summary": text,
            "refs": list(closed(json!({ "hunk": text, "why": text }))),
        }))),
    }))
}

pub(super) fn amend_schema() -> Value {
    let text = json!({ "type": "string" });
    closed(json!({
        "chapters": list(closed(json!({ "title": text, "summary": text }))),
        "refs": list(closed(json!({
            "hunk": text,
            "chapter": { "type": "integer", "minimum": 0 },
            "why": text,
        }))),
    }))
}

#[expect(
    clippy::redundant_clone,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(super) fn compose_schema() -> Value {
    let text = json!({ "type": "string" });
    closed(json!({
        "explanation": text,
        "chapters": list(closed(json!({
            "title": text,
            "summary": text,
            "sections": list(text.clone()),
        }))),
    }))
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

pub(super) struct Brief<'a> {
    pub(super) request: &'a ReviewStoryRequest,
    pub(super) scores: Option<&'a vertebrae_worktree_changes::scores::Document>,
    pub(super) ticket: Option<&'a TicketContext>,
}

impl Brief<'_> {
    pub(super) fn about(&self) -> String {
        let pr = &self.request.pr;
        let mut out = format!("# Pull request\n{}/{}#{}", pr.owner, pr.repo, pr.number);
        if let Some(title) = self
            .request
            .pr_title
            .as_deref()
            .filter(|t| !t.trim().is_empty())
        {
            out.push_str(&format!(": {title}"));
        }
        if let Some(ticket) = self.ticket {
            out.push_str(&format!("\n\n# Ticket\n{}", ticket.title));
            if let Some(description) = ticket
                .description
                .as_deref()
                .filter(|d| !d.trim().is_empty())
            {
                out.push_str(&format!("\n\n{description}"));
            }
        }
        out
    }

    pub(super) fn hunk(&self, hunk: &StoryHunk) -> String {
        let (patch, cut_short) = cut(&hunk.patch, MAX_PATCH_BYTES);
        let mut out = format!("\n## Hunk {}\nFile: {}\n", hunk.id, hunk.path);
        if !hunk.scope.is_empty() {
            out.push_str(&format!("In: {}\n", hunk.scope));
        }
        if let Some(hints) = self
            .scores
            .and_then(|document| document.hints(&hunk.path, hunk.walk_id.as_deref()?))
        {
            out.push_str(&format!(
                "Classifier hints (group plumbing last and check flagged concerns): {hints}\n"
            ));
        }
        out.push_str(&format!("```diff\n{patch}\n```\n"));
        if cut_short {
            out.push_str("(This hunk is longer; read the file for the rest.)\n");
        }
        out
    }
}

pub(super) fn preamble(ask: Ask<'_>, about: &str) -> String {
    let mut out = format!("{}\n\n{about}", ask.rules());
    if let Ask::Amend(outline) = ask {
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
    out
}

pub(super) struct ComposeSection<'a> {
    pub(super) id: &'a str,
    pub(super) title: &'a str,
    pub(super) summary: &'a str,
    pub(super) hunks: usize,
    pub(super) files: Vec<&'a str>,
}

pub(super) struct ComposePart<'a> {
    pub(super) explanation: &'a str,
    pub(super) sections: Vec<ComposeSection<'a>>,
}

pub(super) fn compose_prompt(about: &str, parts: &[ComposePart<'_>]) -> String {
    let mut out = format!("{COMPOSE_RULES}\n\n{about}\n\n# Parts\n");
    for (index, part) in parts.iter().enumerate() {
        out.push_str(&format!("\n## Part {}\n{}\n", index + 1, part.explanation));
        for section in &part.sections {
            out.push_str(&format!(
                "\n### Section {}: {}\n{}\n{} hunks in {}\n",
                section.id,
                section.title,
                section.summary,
                section.hunks,
                section.files.join(", ")
            ));
        }
    }
    out
}
