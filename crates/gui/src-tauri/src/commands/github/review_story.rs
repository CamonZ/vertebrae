//! Thin Tauri command wrappers over `vertebrae_review_engine::review_story`.

use crate::commands::{require_active_ticket, AppState, CommandError};
use crate::local_chat::{
    LocalChatHarnessKind, LocalChatSessionError, LocalChatSessionManager, RunActivity, RunProgress,
    RunProgressSink, RunStop, StructuredRunInput, StructuredRunRuntime,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use tauri::{AppHandle, Emitter, State};
use vertebrae_core::Artifact;
use vertebrae_review_engine::review_story::{
    address, local, story_metadata, validate_story_body, Asking, Brief, Progress, Question,
    StoryError, StoryRunFailure, StoryRunProgress, StoryStop, TicketContext, INSTRUCTIONS, LIMITS,
    RUN_TIMEOUT,
};

pub use vertebrae_review_engine::review_story::{
    ChapterOutline, DraftChapter, DraftRef, NewChapter, PlacedRef, ReviewStoryAmendment,
    ReviewStoryDraft, ReviewStoryMeta, ReviewStoryPhase, ReviewStoryPr, StoryHunk, StoryOutline,
};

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

fn story_err(error: StoryError) -> CommandError {
    CommandError {
        message: error.message,
    }
}

fn invalid(message: &str) -> CommandError {
    CommandError {
        message: message.into(),
    }
}

fn to_story_failure(error: LocalChatSessionError) -> StoryRunFailure {
    let message = StoryError {
        message: error.to_string(),
    };
    if matches!(error, LocalChatSessionError::RunFailed(_)) {
        StoryRunFailure::Transient(message)
    } else {
        StoryRunFailure::Final(message)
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
    Box<dyn std::future::Future<Output = Result<Value, StoryRunFailure>> + Send + 'a>,
>;

fn asking<'a>(
    app: &AppHandle,
    manager: &'a LocalChatSessionManager,
    request: &'a ReviewStoryRequest,
    brief: Brief<'a>,
    stops: (&'a RunStop, &'a StoryStop),
) -> Result<
    Asking<'a, RunActivity, impl Fn(Question<RunActivity>) -> RunFuture<'a> + Send + Sync + 'a>,
    CommandError,
> {
    let (run_stop, story_stop) = stops;
    let working_dir = PathBuf::from(&request.worktree_path);
    if !working_dir.is_dir() {
        return Err(invalid("The worktree is not available."));
    }
    let (app, request_id) = (app.clone(), request.request_id.clone());
    let progress = Progress::new(RunActivity::Starting, move |phase, progress| {
        let _ = app.emit(
            "review-story-progress",
            ReviewStoryProgress {
                request_id: request_id.clone(),
                phase,
                progress: RunProgress {
                    tools: progress.tools,
                    activity: progress.activity,
                },
            },
        );
    });
    let model = &request.model;
    let ask = move |question: Question<RunActivity>| -> RunFuture<'a> {
        let sink = question.progress;
        let run_progress = RunProgressSink::new(move |progress: RunProgress| {
            sink.report(StoryRunProgress {
                tools: progress.tools,
                activity: progress.activity,
            });
        });
        let fut = manager.run_structured(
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
                progress: run_progress,
                stop: run_stop.clone(),
            },
        );
        Box::pin(async move { fut.await.map_err(to_story_failure) })
    };
    Ok(Asking {
        brief,
        limits: LIMITS,
        ask,
        stop: story_stop,
        progress,
    })
}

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

fn bridge_stop(run_stop: &RunStop) -> StoryStop {
    let story_stop = StoryStop::default();
    let forward = run_stop.clone();
    let mirror = story_stop.clone();
    tauri::async_runtime::spawn(async move {
        tokio::select! {
            () = forward.stopped() => mirror.stop(),
            () = mirror.stopped() => forward.stop(),
        }
    });
    story_stop
}

#[tauri::command]
#[specta::specta]
pub async fn generate_review_story(
    app: AppHandle,
    state: State<'_, AppState>,
    chat_runtime: State<'_, StructuredRunRuntime>,
    request: ReviewStoryRequest,
) -> Result<ReviewStoryDraft, CommandError> {
    request.pr.validate().map_err(story_err)?;
    let (scores, ticket) = context(&state, &request).await;
    let brief = Brief {
        pr: &request.pr,
        pr_title: request.pr_title.as_deref(),
        hunks: &request.hunks,
        scores: scores.as_ref(),
        ticket: ticket.as_ref(),
    };
    let run_stop = RunStop::default();
    let story_stop = bridge_stop(&run_stop);
    let _known = chat_runtime
        .manager()
        .hold_structured_request(&request.request_id, &run_stop);
    let result = asking(
        &app,
        chat_runtime.manager(),
        &request,
        brief,
        (&run_stop, &story_stop),
    )?
    .write()
    .await
    .map_err(story_err);
    story_stop.stop();
    result
}

#[tauri::command]
#[specta::specta]
pub async fn amend_review_story(
    app: AppHandle,
    state: State<'_, AppState>,
    chat_runtime: State<'_, StructuredRunRuntime>,
    request: ReviewStoryRequest,
    story: StoryOutline,
) -> Result<ReviewStoryAmendment, CommandError> {
    request.pr.validate().map_err(story_err)?;
    let (scores, ticket) = context(&state, &request).await;
    let brief = Brief {
        pr: &request.pr,
        pr_title: request.pr_title.as_deref(),
        hunks: &request.hunks,
        scores: scores.as_ref(),
        ticket: ticket.as_ref(),
    };
    let run_stop = RunStop::default();
    let story_stop = bridge_stop(&run_stop);
    let _known = chat_runtime
        .manager()
        .hold_structured_request(&request.request_id, &run_stop);
    let result = asking(
        &app,
        chat_runtime.manager(),
        &request,
        brief,
        (&run_stop, &story_stop),
    )?
    .amend(&story)
    .await
    .map_err(story_err);
    story_stop.stop();
    result
}

#[tauri::command]
#[specta::specta]
pub fn stop_review_story(
    chat_runtime: State<'_, StructuredRunRuntime>,
    request_id: String,
) -> bool {
    chat_runtime.manager().stop_structured_run(&request_id)
}

#[tauri::command]
#[specta::specta]
pub async fn load_review_story(
    state: State<'_, AppState>,
    ticket_id: String,
    pr: ReviewStoryPr,
) -> Result<Option<String>, CommandError> {
    pr.validate().map_err(story_err)?;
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

async fn on_disk<T: Send + 'static>(
    work: impl FnOnce(&std::path::Path) -> Result<T, CommandError> + Send + 'static,
) -> Result<T, CommandError> {
    let root = data_dir()?;
    tauri::async_runtime::spawn_blocking(move || work(&root))
        .await
        .map_err(|error| invalid(&format!("Could not reach the stories kept here: {error}")))?
}

#[tauri::command]
#[specta::specta]
pub async fn load_local_review_story(
    pr: ReviewStoryPr,
    head: String,
) -> Result<Option<String>, CommandError> {
    pr.validate().map_err(story_err)?;
    on_disk(move |root| Ok(local::load(root, &pr, &head))).await
}

#[tauri::command]
#[specta::specta]
pub async fn save_local_review_story(
    pr: ReviewStoryPr,
    head: String,
    body: String,
) -> Result<(), CommandError> {
    pr.validate().map_err(story_err)?;
    on_disk(move |root| local::save(root, &pr, &head, &body).map_err(story_err)).await
}

#[tauri::command]
#[specta::specta]
pub async fn forget_local_review_stories(pr: ReviewStoryPr) -> Result<(), CommandError> {
    pr.validate().map_err(story_err)?;
    on_disk(move |root| local::forget(root, &pr).map_err(story_err)).await
}

#[tauri::command]
#[specta::specta]
pub async fn save_review_story(
    state: State<'_, AppState>,
    ticket_id: String,
    pr: ReviewStoryPr,
    meta: ReviewStoryMeta,
    body: String,
) -> Result<Artifact, CommandError> {
    pr.validate().map_err(story_err)?;
    validate_story_body(&body).map_err(story_err)?;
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
