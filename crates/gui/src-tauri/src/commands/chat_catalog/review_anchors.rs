//! Local Git storage and line mapping for review threads.

use git2::{ErrorCode, Oid, Repository};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use uuid::Uuid;
use vertebrae_worktree_changes::files as worktree_files;

use crate::{
    local_chat::{
        annotations::{LocalChatAnnotation, LocalChatAnnotationStore},
        file_history::{self, HistoryRead},
    },
    review_anchors::{self as anchors, AnchorError},
};

pub use crate::review_anchors::ReviewLineRange;

use super::review_threads::{
    merged_links, rebase_anchor, write_thread, AnchorRebase, ReviewThreadHome, ReviewThreadInput,
    ReviewThreadLink, ReviewThreadOrigin, ReviewThreadSide, ReviewThreadStatus, ThreadWrite,
};
use super::AppState;

#[derive(Debug, Serialize, specta::Type)]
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

#[derive(Deserialize, specta::Type)]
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

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewAnchorTurn {
    session_id: String,
    turn_id: String,
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewAnchorLocation {
    path: String,
    side: ReviewThreadSide,
    source: ReviewAnchorSource,
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CapturedReviewAnchor {
    original_commit_id: String,
    original_blob_id: String,
    /// The captured lines, as the retained blob has them.
    code: String,
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewAnchorParent {
    chat_id: String,
    project_path: Option<String>,
}

/// What a discussion is about: code the user selected (checked against what
/// is captured), a scored code entity anchored on the lines of it the diff
/// shows (checked the same way), or the lines a GitHub review thread is on,
/// whose anchor GitHub owns, so the captured lines are read here rather than
/// sent.
#[derive(Deserialize, specta::Type)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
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

/// A link's thread and comment are GitHub node IDs, checked as the adapter
/// checks the threads it writes to.
pub(super) use vertebrae_github::is_valid_node_id as valid_github_node_id;

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewAnchorRequest {
    worktree: String,
    thread_id: Uuid,
    location: ReviewAnchorLocation,
    range: ReviewLineRange,
    subject: ReviewAnchorSubject,
    parent: Option<ReviewAnchorParent>,
    /// GitHub threads the new discussion reads from its first turn (the
    /// selection box's "Include thread" chips).
    #[serde(default)]
    links: Vec<ReviewThreadLink>,
}

/// Where a new thread lives in the catalog: its home kind, tool call, local
/// origin identity and links. The origin identity and the links are apart:
/// a full-file discussion keeps its `full-file:` key in `origin_ref`, and a
/// GitHub thread is only ever a link.
#[derive(Debug, PartialEq)]
struct CatalogHome {
    home_kind: ReviewThreadHome,
    tool_use_id: Option<String>,
    origin_ref: Option<String>,
    links: Vec<ReviewThreadLink>,
}

/// The catalog home of a new thread. A GitHub thread's discussion is
/// anchored only on worktree content and reads that thread; every link
/// names GitHub nodes.
fn catalog_home(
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
            if !worktree || !valid_github_node_id(github_thread_id) {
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
fn subject_matches(snippet: &str, subject: &ReviewAnchorSubject) -> bool {
    match subject {
        ReviewAnchorSubject::Selection { selected_text }
        | ReviewAnchorSubject::CodeEntity { selected_text, .. } => {
            selected_text_matches(snippet, selected_text)
        }
        ReviewAnchorSubject::GithubThread { .. } => true,
    }
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewMappingRequest {
    thread_id: Uuid,
    original_blob_id: String,
    range: ReviewLineRange,
    location: ReviewAnchorLocation,
}

#[derive(Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ReviewMappingStatus {
    Open,
    Outdated,
    Unavailable,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MappedReviewThread {
    thread_id: Uuid,
    start_line: Option<u32>,
    line: Option<u32>,
    status: ReviewMappingStatus,
}

/// Where a selection's lines are in another version of the file.
#[derive(Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MappedReviewRange {
    start_line: Option<u32>,
    line: Option<u32>,
    status: ReviewMappingStatus,
}

fn repository(folder: &str) -> Result<Repository, ReviewAnchorError> {
    let repo = Repository::discover(folder).map_err(|_| ReviewAnchorError::NotRepository)?;
    if repo.is_bare() {
        return Err(ReviewAnchorError::NotRepository);
    }
    Ok(repo)
}

fn open(worktree: &str) -> Result<(Repository, Oid), ReviewAnchorError> {
    let repo = repository(worktree)?;
    let head = anchors::open_head(&repo)?;
    Ok((repo, head))
}

fn ref_name(thread: Uuid) -> String {
    format!("refs/vertebrae/threads/{thread}")
}

pub(super) fn release(repo: &Repository, thread: Uuid) -> Result<(), git2::Error> {
    match repo.find_reference(&ref_name(thread)) {
        Ok(mut reference) => reference.delete(),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn content(
    repo: &Repository,
    head: Oid,
    location: &ReviewAnchorLocation,
    annotations: &LocalChatAnnotationStore,
) -> Result<Option<Vec<u8>>, ReviewAnchorError> {
    if let ReviewAnchorSource::FullFile { turn: Some(turn) } = &location.source {
        let checkout = repo.workdir().ok_or(ReviewAnchorError::NotRepository)?;
        return if let HistoryRead::File(worktree_files::FileBody::Text { contents, .. }) =
            file_history::read_for_checkout(
                annotations,
                &turn.session_id,
                &turn.turn_id,
                &location.path,
                Some(checkout),
            ) {
            Ok(Some(contents.into_bytes()))
        } else {
            Err(ReviewAnchorError::ContentUnavailable)
        };
    }
    let ReviewAnchorSource::ToolCall {
        chat_id,
        tool_use_id,
    } = &location.source
    else {
        return worktree_content(repo, head, location);
    };
    if location.side == ReviewThreadSide::Left {
        return Err(ReviewAnchorError::ContentUnavailable);
    }
    let relative =
        worktree_files::relative(&location.path).map_err(|_| ReviewAnchorError::InvalidPath)?;
    let entries = annotations
        .load(chat_id)
        .map_err(|_| ReviewAnchorError::ContentUnavailable)?;
    Ok(entries
        .iter()
        .rev()
        .find(|entry| entry.kind == "worktree_delta" && &entry.tool_id == tool_use_id)
        .and_then(|entry| entry.payload["review_post_images"][&relative].as_str())
        .map(|text| text.as_bytes().to_vec()))
}

fn worktree_content(
    repo: &Repository,
    head: Oid,
    location: &ReviewAnchorLocation,
) -> Result<Option<Vec<u8>>, ReviewAnchorError> {
    if matches!(location.source, ReviewAnchorSource::FullFile { turn: None }) {
        let root = repo.workdir().ok_or(ReviewAnchorError::NotRepository)?;
        return match worktree_files::read_file(root, &location.path)
            .map_err(|_| ReviewAnchorError::ContentUnavailable)?
        {
            worktree_files::FileBody::Text { contents, .. } => Ok(Some(contents.into_bytes())),
            worktree_files::FileBody::Missing => Ok(None),
            worktree_files::FileBody::Binary
            | worktree_files::FileBody::TooLarge
            | worktree_files::FileBody::Unreadable { .. } => {
                Err(ReviewAnchorError::ContentUnavailable)
            }
        };
    }
    let relative =
        worktree_files::relative(&location.path).map_err(|_| ReviewAnchorError::InvalidPath)?;
    match &location.source {
        ReviewAnchorSource::ToolCall { .. } | ReviewAnchorSource::FullFile { .. } => {
            Err(ReviewAnchorError::ContentUnavailable)
        }
        ReviewAnchorSource::Worktree { commit: None }
            if location.side == ReviewThreadSide::Right =>
        {
            Ok(anchors::working_file(repo, &relative)?)
        }
        ReviewAnchorSource::Worktree { commit } => {
            let commit = commit
                .as_deref()
                .map(Oid::from_str)
                .transpose()?
                .unwrap_or(head);
            Ok(anchors::commit_file(repo, commit, &relative)?)
        }
    }
}

fn capture(repo: &Repository, thread: Uuid, bytes: &[u8]) -> Result<Oid, ReviewAnchorError> {
    let blob = repo.blob(bytes)?;
    repo.reference(
        &ref_name(thread),
        blob,
        false,
        "retain review thread anchor",
    )?;
    Ok(blob)
}

fn selected_text_matches(actual: &str, selected: &str) -> bool {
    let snippet = actual.strip_suffix('\n').unwrap_or(actual);
    // The renderer may normalize CRLF, but the Git blob preserves exact bytes.
    let normalized = actual.replace("\r\n", "\n");
    snippet == selected || normalized.strip_suffix('\n').unwrap_or(&normalized) == selected
}

async fn git_job<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ReviewAnchorError> + Send + 'static,
) -> Result<T, ReviewAnchorError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "review_anchor_worker_failed");
            ReviewAnchorError::Git
        })?
}

#[tauri::command]
#[specta::specta]
pub async fn check_review_anchor_worktree(worktree: String) -> Result<(), ReviewAnchorError> {
    git_job(move || open(&worktree).map(|_| ())).await
}

async fn stage_anchor_blob(
    checkout: String,
    thread_id: Uuid,
    location: ReviewAnchorLocation,
    selection: (ReviewLineRange, ReviewAnchorSubject),
    annotations: LocalChatAnnotationStore,
) -> Result<
    (
        CapturedReviewAnchor,
        ReviewAnchorLocation,
        std::path::PathBuf,
    ),
    ReviewAnchorError,
> {
    let (range, subject) = selection;
    git_job(move || {
        let (repo, head) = open(&checkout)?;
        let common_dir = repo.commondir().canonicalize().map_err(|error| {
            tracing::warn!(kind = ?error.kind(), "review_anchor_repository_path_failed");
            ReviewAnchorError::Git
        })?;
        let bytes = content(&repo, head, &location, &annotations)?
            .ok_or(ReviewAnchorError::ContentUnavailable)?;
        let snippet = std::str::from_utf8(range.slice(&bytes)?)
            .map_err(|_| ReviewAnchorError::ContentUnavailable)?;
        if !subject_matches(snippet, &subject) {
            return Err(ReviewAnchorError::ContentUnavailable);
        }
        let blob = capture(&repo, thread_id, &bytes)?;
        Ok((
            CapturedReviewAnchor {
                original_commit_id: head.to_string(),
                original_blob_id: blob.to_string(),
                code: snippet.to_owned(),
            },
            location,
            common_dir,
        ))
    })
    .await
}

async fn persist_captured_anchor(
    app: &AppHandle,
    state: &AppState,
    project: &str,
    target: (Uuid, String, std::path::PathBuf),
    payload: ReviewThreadInput,
) -> Result<(), ReviewAnchorError> {
    let (thread_id, worktree, common_dir) = target;
    let Ok(mut write) = ThreadWrite::open(state, project, thread_id).await else {
        rollback_ref(common_dir, thread_id).await;
        return Err(ReviewAnchorError::CatalogUnavailable);
    };
    if !write.can_create(&payload.parent_chat_id) {
        drop(write);
        rollback_ref(common_dir, thread_id).await;
        return Err(ReviewAnchorError::ParentUnavailable);
    }
    write.retain_in(common_dir.clone(), worktree);
    if write.persist(app, payload.into_wire()).await.is_err() {
        let unregistered = write.registration_absent();
        drop(write);
        if unregistered {
            rollback_ref(common_dir, thread_id).await;
        }
        return Err(ReviewAnchorError::CatalogUnavailable);
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn capture_review_anchor(
    app: AppHandle,
    state: State<'_, AppState>,
    annotations: State<'_, LocalChatAnnotationStore>,
    request: ReviewAnchorRequest,
) -> Result<CapturedReviewAnchor, ReviewAnchorError> {
    let parent = request.parent.ok_or(ReviewAnchorError::ParentUnavailable)?;
    let home = catalog_home(&request.location.source, &request.subject, request.links)?;
    if let ReviewAnchorSource::FullFile { turn } = &request.location.source {
        if request.location.side != ReviewThreadSide::Right
            || turn
                .as_ref()
                .is_some_and(|turn| turn.session_id != parent.chat_id)
        {
            return Err(ReviewAnchorError::ContentUnavailable);
        }
    }
    let project_path = parent
        .project_path
        .ok_or(ReviewAnchorError::ParentUnavailable)?;
    let project = super::project_id_for_path(&state, &project_path)
        .map_err(|_| ReviewAnchorError::ParentUnavailable)?;

    let (anchor, location, common_dir) = stage_anchor_blob(
        request.worktree.clone(),
        request.thread_id,
        request.location,
        (request.range, request.subject),
        annotations.inner().clone(),
    )
    .await?;

    let payload = ReviewThreadInput {
        parent_chat_id: parent.chat_id,
        path: location.path,
        side: location.side,
        home_kind: home.home_kind,
        tool_use_id: home.tool_use_id,
        original_commit_id: anchor.original_commit_id.clone(),
        original_blob_id: anchor.original_blob_id.clone(),
        original_start_line: request.range.start_line,
        original_line: request.range.line,
        start_line: Some(request.range.start_line),
        line: Some(request.range.line),
        status: ReviewThreadStatus::Open,
        outdated_noted: false,
        origin_kind: ReviewThreadOrigin::Local,
        origin_ref: home.origin_ref,
        links: home.links,
    };
    persist_captured_anchor(
        &app,
        &state,
        &project,
        (request.thread_id, request.worktree, common_dir),
        payload,
    )
    .await?;
    Ok(anchor)
}

async fn rollback_ref(common_dir: std::path::PathBuf, thread_id: Uuid) {
    if git_job(move || release(&Repository::open(common_dir)?, thread_id).map_err(Into::into))
        .await
        .is_err()
    {
        tracing::warn!(%thread_id, "review_anchor_rollback_failed");
    }
}

#[tauri::command]
#[specta::specta]
pub async fn map_review_threads(
    worktree: String,
    threads: Vec<ReviewMappingRequest>,
) -> Result<Vec<MappedReviewThread>, ReviewAnchorError> {
    git_job(move || {
        let (repo, head) = open(&worktree)?;
        Ok(threads
            .into_iter()
            .map(|thread| map_thread(&repo, head, thread))
            .collect())
    })
    .await
}

/// Where `range` of `original` is in `onto`'s content, unchanged: outdated
/// when it changed or `onto` has no such file.
fn map_onto(
    repo: &Repository,
    head: Oid,
    original: &[u8],
    range: ReviewLineRange,
    onto: &ReviewAnchorLocation,
) -> Result<Option<ReviewLineRange>, ReviewAnchorError> {
    let Some(current) = worktree_content(repo, head, onto)? else {
        return Ok(None);
    };
    if std::str::from_utf8(&current).is_err() || current.contains(&0) {
        return Ok(None);
    }
    Ok(anchors::map_range(original, &current, range)?)
}

fn mapping_status(
    mapped: Result<Option<ReviewLineRange>, ReviewAnchorError>,
) -> (ReviewMappingStatus, Option<ReviewLineRange>) {
    match mapped {
        Ok(Some(range)) => (ReviewMappingStatus::Open, Some(range)),
        Ok(None) => (ReviewMappingStatus::Outdated, None),
        Err(_) => (ReviewMappingStatus::Unavailable, None),
    }
}

/// The thread's retained blob, when it is still the one the catalog names.
fn retained_blob<'r>(
    repo: &'r Repository,
    thread: &ReviewMappingRequest,
) -> Result<git2::Blob<'r>, ReviewAnchorError> {
    let retained = repo
        .refname_to_id(&ref_name(thread.thread_id))
        .map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                ReviewAnchorError::ContentUnavailable
            } else {
                error.into()
            }
        })?;
    if retained != Oid::from_str(&thread.original_blob_id)? {
        return Err(ReviewAnchorError::ContentUnavailable);
    }
    Ok(repo.find_blob(retained)?)
}

fn map_thread(repo: &Repository, head: Oid, thread: ReviewMappingRequest) -> MappedReviewThread {
    let mapped = retained_blob(repo, &thread)
        .and_then(|blob| map_onto(repo, head, blob.content(), thread.range, &thread.location));
    let (status, range) = mapping_status(mapped);
    MappedReviewThread {
        thread_id: thread.thread_id,
        start_line: range.map(|range| range.start_line),
        line: range.map(|range| range.line),
        status,
    }
}

/// Where lines `range` of the shown worktree `from` are in `onto` (such as
/// the PR's published side), unchanged. Reads only: nothing is retained or
/// saved.
#[tauri::command]
#[specta::specta]
pub async fn map_review_selection(
    worktree: String,
    from: ReviewAnchorLocation,
    range: ReviewLineRange,
    onto: ReviewAnchorLocation,
) -> Result<MappedReviewRange, ReviewAnchorError> {
    git_job(move || {
        let (repo, head) = open(&worktree)?;
        Ok(map_selection(&repo, head, &from, range, &onto))
    })
    .await
}

fn map_selection(
    repo: &Repository,
    head: Oid,
    from: &ReviewAnchorLocation,
    range: ReviewLineRange,
    onto: &ReviewAnchorLocation,
) -> MappedReviewRange {
    let mapped = worktree_content(repo, head, from)
        .and_then(|original| original.ok_or(ReviewAnchorError::ContentUnavailable))
        .and_then(|original| map_onto(repo, head, &original, range, onto));
    let (status, range) = mapping_status(mapped);
    MappedReviewRange {
        start_line: range.map(|range| range.start_line),
        line: range.map(|range| range.line),
        status,
    }
}

/// The file as the discussion's latest edit of it in `checkout` left it.
fn discussion_post_image(
    entries: &[LocalChatAnnotation],
    checkout: &std::path::Path,
    relative: &str,
) -> Option<Vec<u8>> {
    let same_checkout = |entry: &&LocalChatAnnotation| {
        entry.payload["worktree"]
            .as_str()
            .and_then(|worktree| std::path::Path::new(worktree).canonicalize().ok())
            .is_some_and(|worktree| worktree == checkout)
    };
    let edited = |entry: &&LocalChatAnnotation| {
        entry.payload["files"]
            .as_array()
            .is_some_and(|files| files.iter().any(|file| file["path"] == relative))
    };
    let latest = entries
        .iter()
        .rev()
        .filter(|entry| entry.kind == "worktree_delta")
        .filter(same_checkout)
        .find(edited)?;
    latest.payload["review_post_images"][relative]
        .as_str()
        .map(|text| text.as_bytes().to_vec())
}

/// Where a worktree discussion's anchor moves after its own edit changed
/// the anchored lines: onto the edited file, over the lines the edit left.
struct FollowedEdit {
    post_image: Vec<u8>,
    range: ReviewLineRange,
    position: Option<ReviewLineRange>,
}

fn followed_edit(
    repo: &Repository,
    head: Oid,
    thread: &ReviewMappingRequest,
    entries: &[LocalChatAnnotation],
) -> Result<Option<FollowedEdit>, ReviewAnchorError> {
    let location = &thread.location;
    if location.side != ReviewThreadSide::Right
        || !matches!(
            location.source,
            ReviewAnchorSource::Worktree { commit: None }
        )
    {
        return Ok(None);
    }
    let relative =
        worktree_files::relative(&location.path).map_err(|_| ReviewAnchorError::InvalidPath)?;
    let checkout = repo
        .workdir()
        .ok_or(ReviewAnchorError::NotRepository)?
        .canonicalize()
        .map_err(|_| ReviewAnchorError::NotRepository)?;
    let Some(post_image) = discussion_post_image(entries, &checkout, &relative) else {
        return Ok(None);
    };

    let blob = match retained_blob(repo, thread) {
        Err(ReviewAnchorError::ContentUnavailable) => return Ok(None),
        retained => retained?,
    };
    let edit = anchors::LineMap::new(blob.content(), &post_image)?;
    if edit.map(thread.range)?.is_some() {
        return Ok(None);
    }
    let Some(range) = edit.follow(thread.range)? else {
        return Ok(None);
    };

    let position = map_onto(repo, head, &post_image, range, location)?;
    Ok(Some(FollowedEdit {
        post_image,
        range,
        position,
    }))
}

/// A discussion (chat session `session_id`) on `thread`, in `worktree`.
#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiscussionEditRequest {
    project_id: String,
    worktree: String,
    session_id: String,
    thread: ReviewMappingRequest,
}

/// Moves a worktree discussion's anchor onto the lines its own latest edit
/// left, when that edit changed the anchored lines. Its thread then stays
/// on the code it changed rather than turning outdated. Whether it moved.
#[tauri::command]
#[specta::specta]
pub async fn follow_discussion_edit(
    app: AppHandle,
    state: State<'_, AppState>,
    annotations: State<'_, LocalChatAnnotationStore>,
    request: DiscussionEditRequest,
) -> Result<bool, ReviewAnchorError> {
    let DiscussionEditRequest {
        project_id,
        worktree,
        session_id,
        thread,
    } = request;
    let entries = annotations
        .load(&session_id)
        .map_err(|_| ReviewAnchorError::ContentUnavailable)?;
    let thread_id = thread.thread_id;
    let from_blob = thread.original_blob_id.clone();
    let checkout = worktree.clone();
    let followed = git_job(move || {
        let (repo, head) = open(&checkout)?;
        let Some(edit) = followed_edit(&repo, head, &thread, &entries)? else {
            return Ok(None);
        };
        let blob = repo.blob(&edit.post_image)?;
        repo.reference(&ref_name(thread_id), blob, true, "follow discussion edit")?;
        Ok(Some(AnchorRebase {
            from_blob,
            commit: head.to_string(),
            blob: blob.to_string(),
            range: edit.range,
            position: edit.position,
        }))
    })
    .await?;
    let Some(rebase) = followed else {
        return Ok(false);
    };

    let mut moved = false;
    let mut cataloged = None;
    let written = write_thread(&app, &state, &project_id, thread_id, |current| {
        cataloged = current
            .and_then(|record| record.visible()["original_blob_id"].as_str())
            .map(str::to_owned);
        let payload = rebase_anchor(current, &rebase);
        moved = payload.is_some();
        Ok(payload)
    })
    .await;
    if !moved || written.is_err() {
        let kept = cataloged.unwrap_or_else(|| rebase.from_blob.clone());
        restore_ref(worktree, thread_id, kept).await;
    }
    written.map_err(|_| ReviewAnchorError::CatalogUnavailable)?;
    Ok(moved)
}

async fn restore_ref(worktree: String, thread_id: Uuid, blob: String) {
    let restored = git_job(move || {
        let repo = repository(&worktree)?;
        repo.reference(
            &ref_name(thread_id),
            Oid::from_str(&blob)?,
            true,
            "restore review thread anchor",
        )?;
        Ok(())
    })
    .await;
    if restored.is_err() {
        tracing::warn!(%thread_id, "review_anchor_restore_failed");
    }
}

#[tauri::command]
#[specta::specta]
pub async fn read_review_anchor(
    worktree: String,
    thread_id: Uuid,
    range: ReviewLineRange,
) -> Result<String, ReviewAnchorError> {
    git_job(move || {
        let repo = repository(&worktree)?;
        let blob = repo.find_blob(repo.refname_to_id(&ref_name(thread_id))?)?;
        String::from_utf8(range.slice(blob.content())?.to_vec())
            .map_err(|_| ReviewAnchorError::ContentUnavailable)
    })
    .await
}

#[cfg(test)]
mod tests;
