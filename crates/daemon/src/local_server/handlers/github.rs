//! GitHub PR, check, review-thread, and review-story RPC handlers for
//! `local-server`.
//!
//! Wraps `vertebrae_review_engine::github` and
//! `vertebrae_review_engine::review_story` over the daemon's shared
//! `LocalChatSessionManager`, `ReviewThreadsCache`, Sacrum client, and
//! WebSocket review-event broadcast channel.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use vertebrae_chat_runtime::shell_environment::{ShellEnvironment, user_shell_environment};
use vertebrae_chat_runtime::{
    LocalChatSessionError, LocalChatSessionManager, RunActivity, RunProgress, RunProgressSink,
    RunStop, StructuredRunInput,
};
use vertebrae_github::GhCliAuth;
use vertebrae_review_engine::github::{
    GitHubLookup, GithubFailure, GithubPrPollRequest, GithubPullRequest,
    GithubThreadMappingRequest, GithubThreadWrite, PrLookup, PublishedPr, checks,
    fetch_review_threads, load_pr_changes_for_worktree, map_worktree_threads, require_git_context,
    resolve_checkout_github, write_review_thread,
};
use vertebrae_review_engine::review_story::{
    Asking, Brief, INSTRUCTIONS, LIMITS, Progress, Question, RUN_TIMEOUT, ReviewStoryMeta,
    ReviewStoryPr, StoryError, StoryOutline, StoryRunFailure, StoryRunProgress, StoryStop,
    TicketContext, address, local, story_metadata, validate_story_body,
};
use vertebrae_sacrum_client::GraphqlClient;

use crate::local_server::handlers::LocalServerState;
use crate::local_server::protocol::{
    ApiError, LocalServerResult, ReviewStoryProgressDto, ReviewStoryRequestDto, WsEventPayload,
};

fn find_gh_binary(shell: &ShellEnvironment) -> Result<PathBuf, String> {
    if let Some(raw_path) = std::env::var("GH_CLI_PATH")
        .ok()
        .or_else(|| shell.variables.get("GH_CLI_PATH").cloned())
    {
        let path = PathBuf::from(raw_path.trim());
        if path.exists() {
            return Ok(path);
        }
        return Err(format!(
            "GitHub CLI path specified in GH_CLI_PATH does not exist: {}",
            path.display()
        ));
    }

    for directory in std::env::split_paths(OsStr::new(&shell.path)) {
        let path = directory.join("gh");
        if path.is_file() {
            return Ok(path);
        }
    }

    let mut well_known = vec![
        PathBuf::from("/opt/homebrew/bin/gh"),
        PathBuf::from("/usr/local/bin/gh"),
    ];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        well_known.insert(0, home.join(".local/bin/gh"));
    }
    well_known
        .into_iter()
        .find(|path| path.exists())
        .ok_or_else(|| {
            "GitHub CLI not found. Set GH_CLI_PATH or ensure 'gh' is in PATH.".to_string()
        })
}

fn user_gh_auth() -> GhCliAuth {
    let shell = user_shell_environment();
    let gh = find_gh_binary(&shell);
    let auth = GhCliAuth::from_env(shell.variables);
    match gh {
        Ok(path) => auth.with_gh_binary(path),
        Err(_) => auth,
    }
}

pub(super) fn github_lookup() -> GitHubLookup {
    GitHubLookup::with_auth_factory(Arc::new(user_gh_auth))
}

fn map_github_error(err: impl Into<GithubFailure>) -> ApiError {
    let err = err.into();
    let message = serde_json::to_string(&err).unwrap_or_else(|_| err.message.clone());
    ApiError::new("github_failure", message)
}

fn story_err(error: StoryError) -> ApiError {
    ApiError::internal(error.message)
}

pub(super) async fn resolve_worktree_github(
    worktree_path: String,
    branch: String,
) -> Result<LocalServerResult, ApiError> {
    resolve_checkout_github(worktree_path, branch)
        .await
        .map(LocalServerResult::WorktreeGithub)
        .map_err(map_github_error)
}

pub(super) async fn poll_github_prs(
    requests: Vec<GithubPrPollRequest>,
) -> Result<LocalServerResult, ApiError> {
    Ok(LocalServerResult::GithubPrPollBatch(
        checks::poll(requests, &github_lookup()).await,
    ))
}

pub(super) async fn list_github_open_prs(
    worktree_path: String,
    branch: String,
    repo: Option<String>,
) -> Result<LocalServerResult, ApiError> {
    let ctx = require_git_context(worktree_path, branch)
        .await
        .map_err(map_github_error)?;
    let repo = ctx.remote(repo.as_deref()).map_err(map_github_error)?;
    let prs = github_lookup()
        .open_prs(repo, checks::OPEN_PR_PAGES)
        .await
        .map_err(map_github_error)?
        .prs
        .iter()
        .map(|pr| GithubPullRequest::from_summary(&repo.owner, &repo.repo, pr))
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_github_error)?;
    Ok(LocalServerResult::GithubPullRequests(prs))
}

pub(super) async fn get_github_pr(
    worktree_path: String,
    branch: String,
    repo: Option<String>,
    pr_number: u32,
) -> Result<LocalServerResult, ApiError> {
    if pr_number == 0 {
        return Err(map_github_error(GithubFailure::other(
            "Pull request number must be greater than zero",
        )));
    }
    let ctx = require_git_context(worktree_path, branch)
        .await
        .map_err(map_github_error)?;
    let repo = ctx.remote(repo.as_deref()).map_err(map_github_error)?;
    let pr = github_lookup()
        .pull_request(repo, u64::from(pr_number))
        .await
        .map_err(map_github_error)?;
    GithubPullRequest::from_summary(&repo.owner, &repo.repo, &pr)
        .map(LocalServerResult::GithubPullRequest)
        .map_err(map_github_error)
}

pub(super) async fn rerun_github_pr_check(
    worktree_path: String,
    branch: String,
    repo: String,
    pr_number: u32,
    check_id: String,
) -> Result<LocalServerResult, ApiError> {
    let ctx = require_git_context(worktree_path, branch)
        .await
        .map_err(map_github_error)?;
    let repo = ctx.remote(Some(&repo)).map_err(map_github_error)?;
    checks::rerun_check(repo, pr_number, &check_id, &github_lookup())
        .await
        .map_err(map_github_error)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn cancel_github_pr_check(
    worktree_path: String,
    branch: String,
    repo: String,
    pr_number: u32,
    check_id: String,
) -> Result<LocalServerResult, ApiError> {
    let ctx = require_git_context(worktree_path, branch)
        .await
        .map_err(map_github_error)?;
    let repo = ctx.remote(Some(&repo)).map_err(map_github_error)?;
    checks::cancel_check(repo, pr_number, &check_id, &github_lookup())
        .await
        .map_err(map_github_error)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn get_worktree_published_head(
    worktree_path: String,
    branch: String,
) -> Result<LocalServerResult, ApiError> {
    let head = tokio::task::spawn_blocking(move || {
        checks::published_head(&PathBuf::from(worktree_path), &branch)
    })
    .await
    .map_err(|err| {
        map_github_error(GithubFailure::other(format!(
            "Git lookup task failed: {err}"
        )))
    })?;
    Ok(LocalServerResult::OptionalString(head))
}

pub(super) async fn load_pr_changes(
    worktree_path: String,
    branch: String,
    pr: PublishedPr,
) -> Result<LocalServerResult, ApiError> {
    load_pr_changes_for_worktree(worktree_path, branch, pr)
        .await
        .map(LocalServerResult::PrChanges)
        .map_err(map_github_error)
}

pub(super) struct ReviewThreadTarget {
    pub worktree_path: String,
    pub branch: String,
    pub repo: String,
    pub pr_number: u32,
}

pub(super) async fn get_github_pr_review_threads(
    state: &LocalServerState,
    target: ReviewThreadTarget,
    refresh: Option<bool>,
) -> Result<LocalServerResult, ApiError> {
    if target.pr_number == 0 {
        return Err(map_github_error(GithubFailure::other(
            "Pull request number must be greater than zero",
        )));
    }
    let ctx = require_git_context(target.worktree_path, target.branch)
        .await
        .map_err(map_github_error)?;
    let repo = ctx.remote(Some(&target.repo)).map_err(map_github_error)?;
    fetch_review_threads(
        &state.review_threads_cache,
        repo,
        target.pr_number,
        refresh.unwrap_or(false),
        &github_lookup(),
    )
    .await
    .map(LocalServerResult::GithubPrReviewThreads)
    .map_err(map_github_error)
}

pub(super) async fn write_github_pr_review_thread(
    state: &LocalServerState,
    target: ReviewThreadTarget,
    write: GithubThreadWrite,
) -> Result<LocalServerResult, ApiError> {
    if target.pr_number == 0 {
        return Err(map_github_error(GithubFailure::other(
            "Pull request number must be greater than zero",
        )));
    }
    let ctx = require_git_context(target.worktree_path, target.branch)
        .await
        .map_err(map_github_error)?;
    let repo = ctx.remote(Some(&target.repo)).map_err(map_github_error)?;
    write_review_thread(
        &state.review_threads_cache,
        repo,
        target.pr_number,
        write,
        &github_lookup(),
    )
    .await
    .map(LocalServerResult::GithubThreadWritten)
    .map_err(map_github_error)
}

pub(super) async fn map_worktree_pr_review_threads(
    worktree_path: String,
    request: GithubThreadMappingRequest,
) -> Result<LocalServerResult, ApiError> {
    map_worktree_threads(worktree_path, request)
        .await
        .map(LocalServerResult::GithubThreadPositions)
        .map_err(map_github_error)
}

// --- Review stories ---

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

async fn ticket_context(
    client: Option<&GraphqlClient>,
    ticket_id: Option<&str>,
) -> Option<TicketContext> {
    let (client, ticket_id) = (client?, ticket_id?);
    let task = client
        .get_task_without_lookups(ticket_id.parse().ok()?)
        .await
        .ok()?;
    Some(TicketContext {
        title: task.title,
        description: task.description,
    })
}

async fn story_scores(
    client: Option<&GraphqlClient>,
    request: &ReviewStoryRequestDto,
) -> Option<vertebrae_worktree_changes::scores::Document> {
    let (client, ticket) = (client?, request.ticket_id.as_deref()?);
    let document = vertebrae_worktree_changes::scores::Store {
        artifacts: client,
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

async fn story_context(
    state: &LocalServerState,
    request: &ReviewStoryRequestDto,
) -> (
    Option<vertebrae_worktree_changes::scores::Document>,
    Option<TicketContext>,
) {
    let client = state.sacrum_client.read().await.clone();
    tokio::join!(
        story_scores(client.as_deref(), request),
        ticket_context(client.as_deref(), request.ticket_id.as_deref())
    )
}

type RunFuture<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Value, StoryRunFailure>> + Send + 'a>,
>;

fn asking<'a>(
    review_event_tx: tokio::sync::broadcast::Sender<WsEventPayload>,
    manager: &'a LocalChatSessionManager,
    request: &'a ReviewStoryRequestDto,
    brief: Brief<'a>,
    stops: (&'a RunStop, &'a StoryStop),
) -> Result<
    Asking<'a, RunActivity, impl Fn(Question<RunActivity>) -> RunFuture<'a> + Send + Sync + 'a>,
    ApiError,
> {
    let (run_stop, story_stop) = stops;
    let working_dir = PathBuf::from(&request.worktree_path);
    if !working_dir.is_dir() {
        return Err(ApiError::bad_request("The worktree is not available."));
    }
    let request_id = request.request_id.clone();
    let progress = Progress::new(RunActivity::Starting, move |phase, progress| {
        let _ = review_event_tx.send(WsEventPayload::ReviewStoryProgress(
            ReviewStoryProgressDto {
                request_id: request_id.clone(),
                phase,
                progress: RunProgress {
                    tools: progress.tools,
                    activity: progress.activity,
                },
            },
        ));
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

fn bridge_stop(run_stop: &RunStop) -> StoryStop {
    let story_stop = StoryStop::default();
    let forward = run_stop.clone();
    let mirror = story_stop.clone();
    tokio::spawn(async move {
        tokio::select! {
            () = forward.stopped() => mirror.stop(),
            () = mirror.stopped() => forward.stop(),
        }
    });
    story_stop
}

pub(super) async fn generate_review_story(
    state: &LocalServerState,
    request: ReviewStoryRequestDto,
) -> Result<LocalServerResult, ApiError> {
    request.pr.validate().map_err(story_err)?;
    let (scores, ticket) = story_context(state, &request).await;
    let brief = Brief {
        pr: &request.pr,
        pr_title: request.pr_title.as_deref(),
        hunks: &request.hunks,
        scores: scores.as_ref(),
        ticket: ticket.as_ref(),
    };
    let manager = state.local_host.manager();
    let run_stop = RunStop::default();
    let story_stop = bridge_stop(&run_stop);
    let _known = manager.hold_structured_request(&request.request_id, &run_stop);
    let result = asking(
        state.review_event_tx.clone(),
        manager,
        &request,
        brief,
        (&run_stop, &story_stop),
    )?
    .write()
    .await
    .map(LocalServerResult::ReviewStoryDraft)
    .map_err(story_err);
    story_stop.stop();
    result
}

pub(super) async fn amend_review_story(
    state: &LocalServerState,
    request: ReviewStoryRequestDto,
    story: StoryOutline,
) -> Result<LocalServerResult, ApiError> {
    request.pr.validate().map_err(story_err)?;
    let (scores, ticket) = story_context(state, &request).await;
    let brief = Brief {
        pr: &request.pr,
        pr_title: request.pr_title.as_deref(),
        hunks: &request.hunks,
        scores: scores.as_ref(),
        ticket: ticket.as_ref(),
    };
    let manager = state.local_host.manager();
    let run_stop = RunStop::default();
    let story_stop = bridge_stop(&run_stop);
    let _known = manager.hold_structured_request(&request.request_id, &run_stop);
    let result = asking(
        state.review_event_tx.clone(),
        manager,
        &request,
        brief,
        (&run_stop, &story_stop),
    )?
    .amend(&story)
    .await
    .map(LocalServerResult::ReviewStoryAmendment)
    .map_err(story_err);
    story_stop.stop();
    result
}

pub(super) fn stop_review_story(state: &LocalServerState, request_id: String) -> LocalServerResult {
    LocalServerResult::Bool(state.local_host.manager().stop_structured_run(&request_id))
}

pub(super) async fn load_review_story(
    state: &LocalServerState,
    ticket_id: String,
    pr: ReviewStoryPr,
) -> Result<LocalServerResult, ApiError> {
    pr.validate().map_err(story_err)?;
    let client = state.require_sacrum().await?;
    let body = client
        .find_artifact_by_logical_name(address(ticket_id, &pr))
        .await
        .map_err(|e| ApiError::sacrum(e.to_string()))?
        .map(|artifact| artifact.body);
    Ok(LocalServerResult::OptionalString(body))
}

async fn require_active_task(
    client: &GraphqlClient,
    ticket_id: &str,
    subject: &str,
) -> Result<(), ApiError> {
    let task_id = ticket_id
        .parse()
        .map_err(|e: vertebrae_core::InvalidId| ApiError::bad_request(e.to_string()))?;
    let task = client
        .get_task_without_lookups(task_id)
        .await
        .map_err(|e| ApiError::sacrum(e.to_string()))?;
    if task.project_id.as_ref().map(ToString::to_string).as_deref() != Some(client.project_id()) {
        return Err(ApiError::bad_request(format!(
            "{subject} require a ticket in the current project."
        )));
    }
    Ok(())
}

pub(super) async fn save_review_story(
    state: &LocalServerState,
    ticket_id: String,
    pr: ReviewStoryPr,
    meta: ReviewStoryMeta,
    body: String,
) -> Result<LocalServerResult, ApiError> {
    pr.validate().map_err(story_err)?;
    validate_story_body(&body).map_err(story_err)?;
    let client = state.require_sacrum().await?;
    require_active_task(&client, &ticket_id, "Review stories").await?;
    client
        .put_artifact_by_logical_name(
            address(ticket_id, &pr),
            pr.filename(),
            body,
            story_metadata(&pr, &meta),
        )
        .await
        .map(LocalServerResult::Artifact)
        .map_err(|e| ApiError::sacrum(e.to_string()))
}

fn data_dir() -> Result<PathBuf, ApiError> {
    vertebrae_installer::data_dir().map_err(|error| {
        ApiError::internal(format!("Could not find the app's data directory: {error}"))
    })
}

async fn on_disk<T: Send + 'static>(
    work: impl FnOnce(&Path) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let root = data_dir()?;
    tokio::task::spawn_blocking(move || work(&root))
        .await
        .map_err(|error| {
            ApiError::internal(format!("Could not reach the stories kept here: {error}"))
        })?
}

pub(super) async fn load_local_review_story(
    pr: ReviewStoryPr,
    head: String,
) -> Result<LocalServerResult, ApiError> {
    pr.validate().map_err(story_err)?;
    on_disk(move |root| {
        Ok(LocalServerResult::OptionalString(local::load(
            root, &pr, &head,
        )))
    })
    .await
}

pub(super) async fn save_local_review_story(
    pr: ReviewStoryPr,
    head: String,
    body: String,
) -> Result<LocalServerResult, ApiError> {
    pr.validate().map_err(story_err)?;
    on_disk(move |root| {
        local::save(root, &pr, &head, &body).map_err(story_err)?;
        Ok(LocalServerResult::Unit)
    })
    .await
}

pub(super) async fn forget_local_review_stories(
    pr: ReviewStoryPr,
) -> Result<LocalServerResult, ApiError> {
    pr.validate().map_err(story_err)?;
    on_disk(move |root| {
        local::forget(root, &pr).map_err(story_err)?;
        Ok(LocalServerResult::Unit)
    })
    .await
}
