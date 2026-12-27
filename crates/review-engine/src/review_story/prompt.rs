use serde_json::{json, Value};

use super::{ReviewStoryPr, StoryHunk, StoryOutline, MAX_PATCH_BYTES};
use vertebrae_worktree_changes::excerpt::cut;

pub const INSTRUCTIONS: &str = "You write review stories for code changes. A review story lets a reviewer read a change's hunks in an order that makes sense of them. You may read files in the working directory for context. Do not modify files or run commands that change anything.";

pub const WHY_RULE: &str = "- why: what this hunk adds to its chapter, checkable in the code, no guesses about intent. Every hunk has one. As long as it needs to be: a few words for plumbing or a hunk the chapter's summary already explains, a few sentences for a hunk whose reason is not obvious. Never repeat one explanation across hunks.";

const CHAPTER_RULES: &str = "- chapters: in reading order. A title says what the reader learns, in sentence case. A summary is one or two sentences.
- refs: each chapter's hunks in reading order, named by their id exactly as given. Place every hunk exactly once.";

const PLUMBING_RULE: &str =
    "Put plumbing (imports, re-exports, defaults) in a last chapter of its own.";

/// More names than this would crowd out the story they are for.
const MAX_HUNK_NAMES_BYTES: usize = 100_000;

pub const COMPOSE_RULES: &str = "This change was too large to read at once, so it was read in parts, each written as sections. Join the sections into one review story without rewriting them.
- title: what the change does, in at most ten words, in sentence case, without a full stop.
- explanation: two to five plain sentences on what the change does and why, for someone who has not read it.
- chapters: in reading order. A title says what the reader learns, in sentence case. A summary is one or two sentences.
- sections: each chapter's sections in reading order, named by their id exactly as given. Place every section exactly once; sections from different parts that tell one thing belong in one chapter.
Put plumbing (imports, re-exports, defaults) in a last chapter of its own.";

const UNVERIFIED_RULE: &str = "- unverified: what a reviewer should know nobody has shown to work: behaviour this change adds or relies on that no test in it covers, or that only running it would show. One plain sentence each, the riskiest first, at most five. An empty list if there is nothing.";

const DIAGRAM_RULES: &str = "- diagrams: one to three, the most telling first, each answering one question about how the change works. For a change with nothing moving in it, an empty list.
  - title: what it shows, in at most six words.
  - source: the flow spec, as described under Flow specs. Follow one input through the code, then one that fails or takes the other way.
  - shows: chapter is the number of the chapter the diagram shows, counting your chapters from 0. beats lists only the beats that show another chapter, by beat id; it may be empty.
  - parts: for each part that stands for changed code, its id and, as code, the id of the hunk to open for it.";

const FLOW_GUIDE: &str = include_str!("flow_guide.md");

/// What the story is written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Telling {
    /// Beside the hunks only.
    Walk,
    /// A page of its own too, with diagrams and what nobody verified.
    Page,
}

#[derive(Debug, Clone, Copy)]
pub enum Ask<'a> {
    Story(Telling),
    Part {
        number: usize,
        of: usize,
        telling: Telling,
    },
    Amend(&'a StoryOutline),
}

impl Ask<'_> {
    fn rules(&self) -> String {
        match self {
            Ask::Story(Telling::Page) => format!(
                "{}\n{UNVERIFIED_RULE}\n{DIAGRAM_RULES}\n\n# Flow specs\n{FLOW_GUIDE}",
                Ask::Story(Telling::Walk).rules()
            ),
            Ask::Part {
                number,
                of,
                telling: Telling::Page,
            } => {
                let telling = Telling::Walk;
                let part = Ask::Part {
                    number: *number,
                    of: *of,
                    telling,
                };
                format!("{}\n{UNVERIFIED_RULE}", part.rules())
            }
            Ask::Story(Telling::Walk) => format!(
                "Write the review story.
- title: what the change does, in at most ten words, in sentence case, without a full stop.
- explanation: two to five plain sentences on what the change does and why, for someone who has not read it.
{CHAPTER_RULES}
{WHY_RULE}
{PLUMBING_RULE}"
            ),
            Ask::Part { number, of, .. } => format!(
                "This change is too large to read at once, so it is read in parts: this is part {number} of {of}. Write the story of this part's hunks only; its chapters are joined with the other parts' afterwards.
- title: what this part's hunks do, in at most ten words.
- explanation: one to three plain sentences on what this part's hunks do.
{CHAPTER_RULES}
{WHY_RULE}
{PLUMBING_RULE}"
            ),
            Ask::Amend(_) => format!(
                "The code changed since its story was written. Place each hunk below in the story without rewriting the rest of it.
- refs: every hunk below exactly once, named by its id exactly as given, with the chapter it belongs to.
- chapter: the number of an existing chapter (0 is the first), or of a new one: new chapters are numbered after the existing ones, in the order you list them.
- chapters: only the new chapters, if a hunk fits no existing one; a title says what the reader learns, a summary is one or two sentences.
- A hunk that says it is already told has changed since. It stays in its chapter: give that chapter's number, and write its reason again from the code as it is now.
{WHY_RULE}"
            ),
        }
    }

    pub fn schema(&self) -> Value {
        match self {
            Ask::Story(telling) => story_schema(*telling),
            // Its diagrams would show a part of the change.
            Ask::Part { telling, .. } => {
                let mut asked = story_properties();
                if *telling == Telling::Page {
                    asked["unverified"] = unverified_schema();
                }
                closed(asked)
            }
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

fn unverified_schema() -> Value {
    list(json!({ "type": "string" }))
}

/// `asked`, and what a page needs beside it.
fn told_for(telling: Telling, mut asked: Value) -> Value {
    if telling == Telling::Page {
        let text = json!({ "type": "string" });
        let chapter = json!({ "type": "integer", "minimum": 0 });
        asked["unverified"] = unverified_schema();
        asked["diagrams"] = list(closed(json!({
            "title": text,
            "source": text,
            "shows": closed(json!({
                "chapter": chapter,
                "beats": list(closed(json!({ "beat": text, "chapter": chapter }))),
            })),
            "parts": list(closed(json!({ "part": text, "code": text }))),
        })));
    }
    closed(asked)
}

pub fn story_schema(telling: Telling) -> Value {
    told_for(telling, story_properties())
}

fn story_properties() -> Value {
    let text = json!({ "type": "string" });
    json!({
        "title": text,
        "explanation": text,
        "chapters": list(closed(json!({
            "title": text,
            "summary": text,
            "refs": list(closed(json!({ "hunk": text, "why": text }))),
        }))),
    })
}

pub fn amend_schema() -> Value {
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

pub fn compose_schema(telling: Telling) -> Value {
    let text = json!({ "type": "string" });
    told_for(
        telling,
        json!({
            "title": text,
            "explanation": text,
            "chapters": list(closed(json!({
                "title": text,
                "summary": text,
                "sections": list(text),
            }))),
        }),
    )
}

/// The ticket's title and description, for context.
pub struct TicketContext {
    pub title: String,
    pub description: Option<String>,
}

/// What the hunks are the changes of.
#[derive(Debug, Clone, Copy)]
pub enum Subject<'a> {
    PullRequest {
        pr: &'a ReviewStoryPr,
        title: Option<&'a str>,
    },
    /// A branch and the ref it is compared with.
    Branch { name: &'a str, base: &'a str },
}

impl Subject<'_> {
    /// Only a branch's review has a page.
    pub fn telling(&self) -> Telling {
        match self {
            Self::PullRequest { .. } => Telling::Walk,
            Self::Branch { .. } => Telling::Page,
        }
    }

    fn heading(&self) -> String {
        match self {
            Self::PullRequest { pr, title } => {
                let title = title.filter(|title| !title.trim().is_empty());
                let title = title.map(|title| format!(": {title}")).unwrap_or_default();
                format!(
                    "# Pull request\n{}/{}#{}{title}",
                    pr.owner, pr.repo, pr.number
                )
            }
            Self::Branch { name, base } => format!("# Branch\n{name}, compared with {base}"),
        }
    }
}

/// A hunk the story tells already, whose code changed since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToldHunk {
    /// The hunk's id in the request.
    pub hunk: String,
    pub chapter: usize,
    pub why: String,
}

pub struct Brief<'a> {
    pub subject: Subject<'a>,
    /// Of `hunks`, those only in need of a new reason.
    pub told: &'a [ToldHunk],
    pub hunks: &'a [StoryHunk],
    pub scores: Option<&'a vertebrae_worktree_changes::scores::Document>,
    pub ticket: Option<&'a TicketContext>,
}

impl Brief<'_> {
    pub fn about(&self) -> String {
        let mut out = self.subject.heading();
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

    pub fn hunk(&self, hunk: &StoryHunk) -> String {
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
        if let Some(told) = self.told.iter().find(|told| told.hunk == hunk.id) {
            out.push_str(&format!(
                "Already told in chapter {}. Its reason, written for older code: {}\n",
                told.chapter, told.why
            ));
        }
        out.push_str(&format!("```diff\n{patch}\n```\n"));
        if cut_short {
            out.push_str("(This hunk is longer; read the file for the rest.)\n");
        }
        out
    }
}

pub fn preamble(ask: Ask<'_>, about: &str) -> String {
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

pub struct ComposeSection<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub summary: &'a str,
    pub hunks: Vec<&'a StoryHunk>,
}

impl ComposeSection<'_> {
    fn files(&self) -> String {
        let mut files: Vec<&str> = Vec::new();
        for hunk in &self.hunks {
            if !files.contains(&hunk.path.as_str()) {
                files.push(&hunk.path);
            }
        }
        files.join(", ")
    }
}

/// The hunks by ID, for a diagram's parts to name; empty when there are too
/// many to list.
fn hunk_names(parts: &[ComposePart<'_>]) -> String {
    let mut out = String::from("\n# Hunks\n");
    for section in parts.iter().flat_map(|part| &part.sections) {
        for StoryHunk {
            id, path, scope, ..
        } in &section.hunks
        {
            out.push_str(&format!("{id} (section {}): {path} {scope}\n", section.id));
        }
        if out.len() > MAX_HUNK_NAMES_BYTES {
            return String::new();
        }
    }
    out
}

pub struct ComposePart<'a> {
    pub explanation: &'a str,
    pub unverified: &'a [String],
    pub sections: Vec<ComposeSection<'a>>,
}

pub fn compose_prompt(telling: Telling, about: &str, parts: &[ComposePart<'_>]) -> String {
    let mut out = String::from(COMPOSE_RULES);
    if telling == Telling::Page {
        out.push_str(&format!(
            "\n{UNVERIFIED_RULE} Choose from what the parts name, leaving out what another part covers.\n{DIAGRAM_RULES}\n\n# Flow specs\n{FLOW_GUIDE}"
        ));
    }
    out.push_str(&format!("\n\n{about}\n\n# Parts\n"));
    for (index, part) in parts.iter().enumerate() {
        out.push_str(&format!("\n## Part {}\n{}\n", index + 1, part.explanation));
        for unverified in part.unverified {
            out.push_str(&format!("Not verified: {unverified}\n"));
        }
        for section in &part.sections {
            out.push_str(&format!(
                "\n### Section {}: {}\n{}\n{} hunks in {}\n",
                section.id,
                section.title,
                section.summary,
                section.hunks.len(),
                section.files()
            ));
        }
    }
    if telling == Telling::Page {
        out.push_str(&hunk_names(parts));
    }
    out
}
