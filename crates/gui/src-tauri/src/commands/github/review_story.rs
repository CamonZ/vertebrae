//! A PR's review story: the discussion model's explanation of the PR and
//! its hunks in reading order, each with a line on why it is there, and
//! where the story is kept.
//!
//! The model is asked read-only in the worktree, through the chat
//! harness the user picked for discussions. Its answer comes back as it
//! wrote it, shape-checked only: the app owns coverage and re-anchoring (the
//! frontend's review-story model), so nothing here trusts the model to place
//! every hunk once. A story is kept on the PR's ticket under one logical
//! name per PR, never on the project; a PR without a ticket keeps it in
//! this app ([`local`]) until it is saved to one.

mod local;
mod parts;
mod prompt;

use crate::commands::{require_active_ticket, AppState, CommandError};
use crate::local_chat::{
    InProcessChatRuntimeClient, LocalChatHarnessKind, LocalChatSessionManager, RunProgress,
    RunStop, StructuredRunInput,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{path::PathBuf, time::Duration};
use tauri::{AppHandle, Emitter, State};
use vertebrae_core::Artifact;
use vertebrae_core::{ArtifactLinkMetadata, GetArtifactByLogicalNameInput};

pub use parts::ReviewStoryPhase;
use parts::{Asking, Progress, Question, LIMITS};
use prompt::{Brief, TicketContext, INSTRUCTIONS};

/// A hunk's patch is cut to this many bytes in the prompt.
const MAX_PATCH_BYTES: usize = 8_000;
/// The model reads the PR and may open files; it gets this long.
const RUN_TIMEOUT: Duration = Duration::from_secs(600);

/// The PR a story is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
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

    fn filename(&self) -> String {
        format!(
            "review-story-{}-{}-{}.json",
            self.owner, self.repo, self.number
        )
    }

    pub(crate) fn validate(&self) -> Result<(), CommandError> {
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

/// The discussion model: a chat harness, its provider and model.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiscussionModel {
    pub harness: LocalChatHarnessKind,
    #[specta(optional)]
    pub provider_id: Option<String>,
    #[specta(optional)]
    pub model_id: Option<String>,
    #[specta(optional)]
    pub reasoning_effort: Option<String>,
}

/// A hunk as the model reads it: `id` is what its answer names it by.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StoryHunk {
    #[specta(optional)]
    pub walk_id: Option<String>,
    pub id: String,
    pub path: String,
    /// The enclosing declarations (`impl GhCliAuth > fn resolve`); empty at
    /// a file's top level or when unknown.
    pub scope: String,
    pub patch: String,
}

/// What the model is given to write or amend a story from.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewStoryRequest {
    #[specta(optional)]
    pub base: Option<String>,
    #[specta(optional)]
    pub head: Option<String>,
    pub worktree_path: String,
    pub model: DiscussionModel,
    pub pr: ReviewStoryPr,
    #[specta(optional)]
    pub pr_title: Option<String>,
    /// The PR's linked ticket, read for context.
    #[specta(optional)]
    pub ticket_id: Option<String>,
    /// Generating: every hunk of the PR. Amending: the hunks to place.
    pub hunks: Vec<StoryHunk>,
    /// Names this request's progress events.
    pub request_id: String,
}

/// How far the model has got with a story request.
#[derive(Clone, Debug, Serialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct ReviewStoryProgress {
    pub request_id: String,
    pub phase: ReviewStoryPhase,
    pub progress: RunProgress,
}

/// A chapter as the model wrote it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct DraftChapter {
    pub title: String,
    pub summary: String,
    pub refs: Vec<DraftRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct DraftRef {
    /// A hunk id from the request, if the model kept to them.
    pub hunk: String,
    pub why: String,
}

/// The story as the model wrote it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct ReviewStoryDraft {
    pub explanation: String,
    pub chapters: Vec<DraftChapter>,
}

/// An existing chapter an amendment may add hunks to.
#[derive(Debug, Clone, Deserialize, specta::Type)]
pub struct ChapterOutline {
    pub title: String,
    pub summary: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
pub struct StoryOutline {
    pub explanation: String,
    pub chapters: Vec<ChapterOutline>,
}

/// New chapters, if any, then where each hunk goes: `chapter` counts the
/// existing chapters first, then the new ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct ReviewStoryAmendment {
    pub chapters: Vec<NewChapter>,
    pub refs: Vec<PlacedRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct NewChapter {
    pub title: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct PlacedRef {
    pub hunk: String,
    pub chapter: u32,
    pub why: String,
}

/// What a saved story records about itself.
#[derive(Debug, Clone, Deserialize, specta::Type)]
pub struct ReviewStoryMeta {
    pub base: String,
    pub head: String,
    pub model: String,
}

fn invalid(message: &str) -> CommandError {
    CommandError {
        message: message.into(),
    }
}

async fn ticket_context(state: &AppState, ticket_id: Option<&str>) -> Option<TicketContext> {
    let ticket_id = ticket_id?;
    let services = state.services.read().await;
    let task = services
        .as_ref()?
        .get_task_without_lookups(ticket_id.parse().ok()?)
        .await
        .ok()?;
    Some(TicketContext {
        title: task.title,
        description: task.description,
    })
}

type RunFuture<'a> = std::pin::Pin<
    Box<
        dyn std::future::Future<Output = Result<Value, crate::local_chat::LocalChatSessionError>>
            + Send
            + 'a,
    >,
>;

fn asking<'a>(
    app: &AppHandle,
    manager: &'a LocalChatSessionManager,
    request: &'a ReviewStoryRequest,
    brief: Brief<'a>,
    stop: &'a RunStop,
) -> Result<Asking<'a, impl Fn(Question) -> RunFuture<'a> + Send + Sync + 'a>, CommandError> {
    let working_dir = PathBuf::from(&request.worktree_path);
    if !working_dir.is_dir() {
        return Err(invalid("The worktree is not available."));
    }
    let (app, request_id) = (app.clone(), request.request_id.clone());
    let progress = Progress::new(move |phase, progress| {
        let _ = app.emit(
            "review-story-progress",
            ReviewStoryProgress {
                request_id: request_id.clone(),
                phase,
                progress,
            },
        );
    });
    let model = &request.model;
    let ask = move |question: Question| -> RunFuture<'a> {
        Box::pin(manager.run_structured(
            &request.request_id,
            model.harness,
            model.provider_id.as_deref(),
            StructuredRunInput {
                working_dir: working_dir.clone(),
                provider: None,
                model_id: model.model_id.clone(),
                reasoning_effort: model.reasoning_effort.clone(),
                instructions: INSTRUCTIONS.into(),
                prompt: question.prompt,
                output_schema: question.schema,
                timeout: RUN_TIMEOUT,
                progress: question.progress,
                stop: stop.clone(),
            },
        ))
    };
    Ok(Asking {
        brief,
        limits: LIMITS,
        ask,
        stop,
        progress,
    })
}

/// The ticket's code scores when they were read from this story's PR at
/// its published base and head (and by the pinned model), never from a
/// working tree over that head.
async fn story_scores(
    state: &AppState,
    request: &ReviewStoryRequest,
) -> Option<vertebrae_worktree_changes::scores::Document> {
    let ticket = request.ticket_id.as_deref()?;
    let services = state.services.read().await;
    let document = vertebrae_worktree_changes::scores::Store {
        artifacts: services.as_deref()?,
        task: ticket,
    }
    .load()
    .await
    .inspect_err(|error| tracing::warn!(%error, %ticket, "Could not load code scores"))
    .ok()??;
    let same = document.is_pull_request(
        &(&request.pr).into(),
        request.base.as_deref()?,
        request.head.as_deref()?,
    );
    if !same {
        tracing::debug!(%ticket, "Code scores are from another snapshot");
    }
    same.then_some(document)
}

async fn context(
    state: &AppState,
    request: &ReviewStoryRequest,
) -> (
    Option<vertebrae_worktree_changes::scores::Document>,
    Option<TicketContext>,
) {
    tokio::join!(
        story_scores(state, request),
        ticket_context(state, request.ticket_id.as_deref())
    )
}

/// Ask the discussion model for a story of every hunk in `request`.
#[tauri::command]
#[specta::specta]
pub async fn generate_review_story(
    app: AppHandle,
    state: State<'_, AppState>,
    chat_runtime: State<'_, InProcessChatRuntimeClient>,
    request: ReviewStoryRequest,
) -> Result<ReviewStoryDraft, CommandError> {
    request.pr.validate()?;
    let (scores, ticket) = context(&state, &request).await;
    let brief = Brief {
        request: &request,
        scores: scores.as_ref(),
        ticket: ticket.as_ref(),
    };
    let stop = RunStop::default();
    let _known = chat_runtime
        .manager()
        .hold_structured_request(&request.request_id, &stop);
    let answer = asking(&app, chat_runtime.manager(), &request, brief, &stop)?
        .write()
        .await;
    answer
}

/// Ask the discussion model where `request`'s hunks go in `story`.
#[tauri::command]
#[specta::specta]
pub async fn amend_review_story(
    app: AppHandle,
    state: State<'_, AppState>,
    chat_runtime: State<'_, InProcessChatRuntimeClient>,
    request: ReviewStoryRequest,
    story: StoryOutline,
) -> Result<ReviewStoryAmendment, CommandError> {
    request.pr.validate()?;
    let (scores, ticket) = context(&state, &request).await;
    let brief = Brief {
        request: &request,
        scores: scores.as_ref(),
        ticket: ticket.as_ref(),
    };
    let stop = RunStop::default();
    let _known = chat_runtime
        .manager()
        .hold_structured_request(&request.request_id, &stop);
    let answer = asking(&app, chat_runtime.manager(), &request, brief, &stop)?
        .amend(&story)
        .await;
    answer
}

/// Stop the story request `request_id` is writing or amending; false when
/// none runs.
#[tauri::command]
#[specta::specta]
pub fn stop_review_story(
    chat_runtime: State<'_, InProcessChatRuntimeClient>,
    request_id: String,
) -> bool {
    chat_runtime.manager().stop_structured_run(&request_id)
}

fn address(ticket_id: String, pr: &ReviewStoryPr) -> GetArtifactByLogicalNameInput {
    GetArtifactByLogicalNameInput::new("task", ticket_id, pr.logical_name())
}

/// The story `ticket_id` keeps for `pr`, as saved; none when it keeps none.
#[tauri::command]
#[specta::specta]
pub async fn load_review_story(
    state: State<'_, AppState>,
    ticket_id: String,
    pr: ReviewStoryPr,
) -> Result<Option<String>, CommandError> {
    pr.validate()?;
    let services = state.services.read().await;
    let service = services
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;
    Ok(service
        .find_artifact_by_logical_name(address(ticket_id, &pr))
        .await?
        .map(|artifact| artifact.body))
}

fn data_dir() -> Result<PathBuf, CommandError> {
    vertebrae_installer::data_dir()
        .map_err(|error| invalid(&format!("Could not find the app's data directory: {error}")))
}

/// Run `work` on the data directory off the async workers: the store
/// reads and writes files under a lock.
async fn on_disk<T: Send + 'static>(
    work: impl FnOnce(&std::path::Path) -> Result<T, CommandError> + Send + 'static,
) -> Result<T, CommandError> {
    let root = data_dir()?;
    tauri::async_runtime::spawn_blocking(move || work(&root))
        .await
        .map_err(|error| invalid(&format!("Could not reach the stories kept here: {error}")))?
}

/// The story this app keeps for `pr`: for `head`, else its newest.
#[tauri::command]
#[specta::specta]
pub async fn load_local_review_story(
    pr: ReviewStoryPr,
    head: String,
) -> Result<Option<String>, CommandError> {
    pr.validate()?;
    on_disk(move |root| Ok(local::load(root, &pr, &head))).await
}

/// Keep `body` in this app as `pr`'s newest story, for `head`.
#[tauri::command]
#[specta::specta]
pub async fn save_local_review_story(
    pr: ReviewStoryPr,
    head: String,
    body: String,
) -> Result<(), CommandError> {
    pr.validate()?;
    on_disk(move |root| local::save(root, &pr, &head, &body)).await
}

/// Forget the stories this app keeps for `pr` (once a ticket keeps it).
#[tauri::command]
#[specta::specta]
pub async fn forget_local_review_stories(pr: ReviewStoryPr) -> Result<(), CommandError> {
    pr.validate()?;
    on_disk(move |root| local::forget(root, &pr)).await
}

/// The metadata a saved story carries: the PR, the commits it was written
/// for, and the model that wrote it.
fn story_metadata(pr: &ReviewStoryPr, meta: &ReviewStoryMeta) -> ArtifactLinkMetadata {
    ArtifactLinkMetadata::new("review_story", "json", "discussion_model", "raw")
        .with_extension("pr", json!(pr))
        .with_extension("base", json!(meta.base))
        .with_extension("head", json!(meta.head))
        .with_extension("model", json!(meta.model))
}

/// Keep `body` as the story `ticket_id` has for `pr`, replacing the last.
#[tauri::command]
#[specta::specta]
pub async fn save_review_story(
    state: State<'_, AppState>,
    ticket_id: String,
    pr: ReviewStoryPr,
    meta: ReviewStoryMeta,
    body: String,
) -> Result<Artifact, CommandError> {
    pr.validate()?;
    if !serde_json::from_str::<Value>(&body).is_ok_and(|value| value.is_object()) {
        return Err(invalid("A review story is a JSON object."));
    }
    let services = state.services.read().await;
    let service = services
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;
    let client = state.sacrum_client.read().await;
    let client = client
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;
    require_active_ticket(service, client.project_id(), &ticket_id, "Review stories").await?;
    service
        .put_artifact_by_logical_name(
            address(ticket_id, &pr),
            pr.filename(),
            body,
            story_metadata(&pr, &meta),
        )
        .await
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::prompt::{amend_schema, compose_schema, preamble, story_schema, Ask, WHY_RULE};
    use super::*;
    use vertebrae_worktree_changes::excerpt::cut;

    pub(super) fn pr() -> ReviewStoryPr {
        ReviewStoryPr {
            owner: "acme".into(),
            repo: "widgets".into(),
            number: 42,
        }
    }

    pub(super) fn request(hunks: Vec<StoryHunk>) -> ReviewStoryRequest {
        ReviewStoryRequest {
            base: None,
            head: None,
            worktree_path: "/tmp".into(),
            model: DiscussionModel {
                harness: LocalChatHarnessKind::Claude,
                provider_id: None,
                model_id: None,
                reasoning_effort: None,
            },
            pr: pr(),
            pr_title: Some("Add widgets".into()),
            ticket_id: None,
            hunks,
            request_id: "request-1".into(),
        }
    }

    pub(super) fn hunk(id: &str, patch: &str) -> StoryHunk {
        StoryHunk {
            walk_id: None,
            id: id.into(),
            path: "src/lib.rs".into(),
            scope: "impl Widget > fn spin".into(),
            patch: patch.into(),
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
        assert_eq!(metadata.extensions["base"], json!("b1"));
        assert_eq!(metadata.extensions["head"], json!("h1"));
        assert_eq!(metadata.extensions["model"], json!("claude-sonnet-5-5"));
    }

    fn brief(request: &ReviewStoryRequest) -> Brief<'_> {
        Brief {
            request,
            scores: None,
            ticket: None,
        }
    }

    #[test]
    fn classifier_hints_belong_only_to_the_matching_walk_hunk() {
        let scores = serde_json::from_value(json!({
            "version": 5,
            "model": "m",
            "units": {
                "k": {
                    "gguf_sha256": "model",
                    "heads": {"hunk_importance": {"low": 1.0}},
                    "ui_hidden_probes": []
                }
            },
            "pull_request": {
                "pr": {"owner": "o", "repo": "r", "number": 1},
                "base": "b",
                "head": "h",
                "units": [
                    {"path": "src/lib.rs", "kind": "hunk", "lines": {"start": 1, "end": 2}, "hunk": "walk", "key": "k"}
                ]
            }
        }))
        .unwrap();
        let mut matched = hunk("h1", "+one");
        matched.walk_id = Some("walk".into());
        let mut other = hunk("h2", "+two");
        other.walk_id = Some("unknown".into());
        let request = request(vec![matched, other]);
        let brief = Brief {
            scores: Some(&scores),
            ..brief(&request)
        };
        let first = brief.hunk(&request.hunks[0]);
        assert!(first.contains("Classifier hints") && first.contains("hunk_importance=low"));
        assert!(!brief.hunk(&request.hunks[1]).contains("Classifier hints"));
    }

    #[test]
    fn the_prompt_names_the_pr_its_ticket_and_every_hunk_by_its_id_with_its_place() {
        let request = request(vec![hunk("a1", "+one")]);
        let ticket = TicketContext {
            title: "Widgets".into(),
            description: Some("Spin them.".into()),
        };
        let brief = Brief {
            ticket: Some(&ticket),
            ..brief(&request)
        };
        let text = preamble(Ask::Story, &brief.about());
        assert!(text.starts_with("Write the review story."));
        assert!(text.contains(WHY_RULE));
        assert!(text.contains("acme/widgets#42: Add widgets"));
        assert!(text.contains("# Ticket\nWidgets\n\nSpin them."));
        assert!(text.ends_with("# Hunks\n"));
        let section = brief.hunk(&request.hunks[0]);
        assert!(section.starts_with("\n## Hunk a1\nFile: src/lib.rs\n"));
        assert!(section.contains("In: impl Widget > fn spin"));
        assert!(section.contains("```diff\n+one\n```"));
        let part = preamble(Ask::Part { number: 2, of: 5 }, &brief.about());
        assert!(part.contains("part 2 of 5") && part.contains(WHY_RULE));
    }

    #[test]
    fn amending_numbers_the_existing_chapters_from_zero() {
        let outline = StoryOutline {
            explanation: "It spins.".into(),
            chapters: vec![
                ChapterOutline {
                    title: "First".into(),
                    summary: "One.".into(),
                },
                ChapterOutline {
                    title: "Second".into(),
                    summary: "Two.".into(),
                },
            ],
        };
        let request = request(vec![hunk("c3", "+three")]);
        let text = preamble(Ask::Amend(&outline), &brief(&request).about());
        assert!(text.starts_with("The PR changed since its story was written."));
        assert!(text.contains(WHY_RULE));
        assert!(text.contains("Chapter 0: First\nOne."));
        assert!(text.contains("Chapter 1: Second\nTwo."));
    }

    #[test]
    fn long_patches_are_cut_on_a_character_boundary_and_said_so() {
        let long = "é".repeat(MAX_PATCH_BYTES);
        let request = request(vec![hunk("a1", &long)]);
        let text = brief(&request).hunk(&request.hunks[0]);
        assert!(text.contains("(This hunk is longer; read the file for the rest.)"));
        let (kept, cut_short) = cut(&long, MAX_PATCH_BYTES + 1);
        assert!(cut_short);
        assert!(kept.len() <= MAX_PATCH_BYTES + 1);
        assert!(long.starts_with(kept));
    }

    #[test]
    fn answers_are_read_in_the_schemas_shape() {
        let draft: ReviewStoryDraft = serde_json::from_value(json!({
            "explanation": "It spins.",
            "chapters": [{ "title": "T", "summary": "S", "refs": [
                { "hunk": "a1", "why": "W" }, { "hunk": "a2", "why": "" }
            ] }]
        }))
        .unwrap();
        assert_eq!(draft.chapters[0].refs[0].hunk, "a1");
        assert_eq!(draft.chapters[0].refs[1].why, "");
        assert!(serde_json::from_value::<ReviewStoryDraft>(json!({ "chapters": [] })).is_err());
        let amendment: ReviewStoryAmendment = serde_json::from_value(json!({
            "chapters": [],
            "refs": [{ "hunk": "c3", "chapter": 1, "why": "W" }]
        }))
        .unwrap();
        assert_eq!(amendment.refs[0].chapter, 1);
        assert!(serde_json::from_value::<ReviewStoryAmendment>(json!({
            "chapters": [],
            "refs": [{ "hunk": "c3", "chapter": -1, "why": "W" }]
        }))
        .is_err());
        // Every object property is required and closed, as strict structured
        // output modes demand.
        for schema in [story_schema(), amend_schema(), compose_schema()] {
            assert_closed(&schema);
        }
    }

    #[test]
    fn progress_names_its_phase() {
        let event = ReviewStoryProgress {
            request_id: "r".into(),
            phase: ReviewStoryPhase::Reading { done: 2, parts: 5 },
            progress: RunProgress {
                tools: 3,
                activity: crate::local_chat::RunActivity::Thinking,
            },
        };
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({
                "requestId": "r",
                "phase": { "kind": "reading", "done": 2, "parts": 5 },
                "progress": { "tools": 3, "activity": { "kind": "thinking" } }
            })
        );
    }

    /// A ticket keeps one story per PR under its logical name: against a
    /// model of (ticket, PR) -> last body saved, generated saves to two
    /// tickets for three PRs must leave each story readable as last saved,
    /// one artifact per (ticket, PR), carrying its PR, head and model, and
    /// nothing on the project.
    #[hegel::test]
    fn a_ticket_keeps_one_story_per_pr_the_last_saved(tc: hegel::TestCase) {
        use hegel::generators as gs;
        use std::collections::HashMap;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let artifacts = crate::mock::mock_services();
            let mut model: HashMap<(String, u32), (String, String)> = HashMap::new();
            let saves = tc.draw(gs::integers::<usize>().min_value(1).max_value(12));
            for n in 0..saves {
                let ticket = vertebrae_core::fixture_id(&format!(
                    "t{}",
                    tc.draw(gs::integers::<u8>().max_value(1))
                ));
                let saved = ReviewStoryPr {
                    number: tc.draw(gs::integers::<u32>().min_value(1).max_value(3)),
                    ..pr()
                };
                let head = format!("h{n}");
                let body = json!({ "n": n }).to_string();
                let meta = ReviewStoryMeta {
                    base: "b".into(),
                    head: head.clone(),
                    model: "m".into(),
                };
                artifacts
                    .put_artifact_by_logical_name(
                        address(ticket.clone(), &saved),
                        saved.filename(),
                        body.clone(),
                        story_metadata(&saved, &meta),
                    )
                    .await
                    .unwrap();
                model.insert((ticket, saved.number), (body, head));

                for ticket in [
                    vertebrae_core::fixture_id("t0"),
                    vertebrae_core::fixture_id("t1"),
                ] {
                    for number in 1..=3 {
                        let read = ReviewStoryPr { number, ..pr() };
                        let found = artifacts
                            .find_artifact_by_logical_name(address(ticket.clone(), &read))
                            .await
                            .unwrap();
                        let expected = model.get(&(ticket.clone(), number));
                        assert_eq!(found.as_ref().map(|a| &a.body), expected.map(|e| &e.0));
                        if let (Some(found), Some((_, head))) = (found, expected) {
                            let metadata = found.metadata.unwrap();
                            assert_eq!(metadata.extensions["head"], json!(head));
                            assert_eq!(metadata.extensions["pr"], json!(read));
                        }
                    }
                    let kept = artifacts
                        .list_task_artifacts(ticket.parse().unwrap())
                        .await
                        .unwrap();
                    assert_eq!(
                        kept.len(),
                        model.keys().filter(|(t, _)| **t == ticket).count()
                    );
                }
                let all = artifacts.list_artifacts().await.unwrap();
                assert_eq!(all.len(), model.len());
            }
        });
    }

    fn assert_closed(schema: &Value) {
        if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
            assert_eq!(schema["additionalProperties"], json!(false));
            let required: Vec<&str> = schema["required"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            for (key, value) in properties {
                assert!(required.contains(&key.as_str()), "{key} is not required");
                assert_closed(value);
            }
        }
        if let Some(items) = schema.get("items") {
            assert_closed(items);
        }
    }
}
