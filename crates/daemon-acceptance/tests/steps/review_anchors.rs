//! Review anchor capture, mapping and cleanup over the daemon's local API.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cucumber::{given, then, when};
use serde_json::{Value, json};
use uuid::Uuid;
use vertebrae_daemon::local_server::{LocalServerRequest, LocalServerResult, WsEventPayload};

use crate::DaemonWorld;
use crate::steps::local_api::{EVENT_LIMIT, ok, project_id};
use crate::steps::review_discussions::sacrum_entries;
use crate::steps::setup::configured_daemon_for;
use crate::support::git_fixture::{ProjectFolder, git};
use crate::support::local_api::LocalApiError;

const FILE: &str = "selection.ts";
const SNIPPET: &str = "const selected = 42;\n";
const ANCHOR_REFS: &str = "refs/vertebrae/threads";

#[derive(Default)]
pub struct ReviewAnchorState {
    folder: Option<ProjectFolder>,
    /// Main conversation the anchors belong to.
    parent: String,
    anchor: Option<Anchor>,
    /// Checkout state from before the first capture.
    edits: Option<Edits>,
}

#[derive(Clone)]
struct Anchor {
    thread: Uuid,
    repository: PathBuf,
    commit: String,
    blob: String,
    code: String,
}

impl Anchor {
    fn reference(&self) -> String {
        format!("{ANCHOR_REFS}/{}", self.thread)
    }
}

/// What Git reports about a checkout's index and working tree.
#[derive(Debug, PartialEq, Eq)]
struct Edits {
    status: String,
    staged: String,
    unstaged: String,
}

impl Edits {
    async fn read(repository: &Path) -> Self {
        Self {
            status: git(repository, &["status", "--porcelain"]).await,
            staged: git(repository, &["diff", "--cached"]).await,
            unstaged: git(repository, &["diff"]).await,
        }
    }
}

impl ReviewAnchorState {
    fn folder(&self) -> PathBuf {
        let folder = self.folder.as_ref().expect("project folder was created");
        folder.path().to_path_buf()
    }

    fn anchor(&self) -> Anchor {
        self.anchor.clone().expect("an anchor was captured")
    }
}

fn source(second_line: &str) -> String {
    format!("const first = 1;\n{second_line}const third = 3;\n")
}

fn write_source(repository: &Path, contents: &str) {
    std::fs::write(repository.join(FILE), contents).expect("write the selected file");
}

fn location() -> Value {
    json!({
        "path": FILE,
        "side": "RIGHT",
        "source": {"kind": "worktree", "commit": null},
    })
}

fn range() -> Value {
    json!({"startLine": 2, "line": 2})
}

/// Build a request from its wire form, as the desktop app sends it.
fn request(op: &str, params: Value) -> LocalServerRequest {
    serde_json::from_value(json!({"op": op, "params": params}))
        .unwrap_or_else(|error| panic!("invalid {op} request: {error}"))
}

async fn rpc(
    world: &mut DaemonWorld,
    op: &str,
    params: Value,
) -> Result<LocalServerResult, LocalApiError> {
    world.local_api.client().rpc(request(op, params)).await
}

async fn save_index(world: &mut DaemonWorld, input: Value) {
    let input = json!({"input": input});
    ok(rpc(world, "save_local_chat_session_index", input).await);
}

/// Save the main conversation once the scenario has a connection.
async fn ensure_parent(world: &mut DaemonWorld) {
    if !world.review_anchors.parent.is_empty() {
        return;
    }
    let id = format!("anchor-{}", Uuid::new_v4());
    let path = world.review_anchors.folder();
    let session = json!({
        "id": id, "label": id, "harness": "claude", "projectPath": path,
        "titleUserMessageCount": 0, "messageCount": 1, "lifecycle": "idle", "status": "open",
        "createdAt": "2026-11-01T00:00:00Z", "updatedAt": "2026-11-01T00:00:00Z",
    });
    save_index(world, json!({"changedIds": [id], "sessions": [session]})).await;
    world.review_anchors.parent = id;
}

async fn capture(
    world: &mut DaemonWorld,
    repository: &Path,
    parent: &str,
) -> Result<Anchor, LocalApiError> {
    let thread = Uuid::new_v4();
    let params = json!({"request": {
        "worktree": repository,
        "threadId": thread,
        "location": location(),
        "range": range(),
        "subject": {"kind": "selection", "selectedText": SNIPPET.trim_end()},
        "parent": {"chatId": parent, "projectPath": world.review_anchors.folder()},
    }});
    let LocalServerResult::CapturedReviewAnchor(anchor) =
        rpc(world, "capture_review_anchor", params).await?
    else {
        panic!("capture did not return an anchor");
    };
    Ok(Anchor {
        thread,
        repository: repository.to_path_buf(),
        commit: anchor.original_commit_id,
        blob: anchor.original_blob_id,
        code: anchor.code,
    })
}

/// Map the anchor twice, since mapping must not change what it reads, and
/// expect it at `line`, or outdated for `None`.
async fn assert_position(world: &mut DaemonWorld, line: Option<u32>, after: &str) {
    let anchor = world.review_anchors.anchor();
    let expected = json!([{
        "threadId": anchor.thread,
        "status": if line.is_some() { "open" } else { "outdated" },
        "startLine": line,
        "line": line,
    }]);
    for attempt in ["first", "repeated"] {
        let params = json!({
            "worktree": anchor.repository,
            "threads": [{
                "threadId": anchor.thread,
                "originalBlobId": anchor.blob,
                "location": location(),
                "range": range(),
            }],
        });
        let LocalServerResult::MappedReviewThreads(mapped) =
            ok(rpc(world, "map_review_threads", params).await)
        else {
            panic!("mapping did not return threads");
        };
        let mapped = serde_json::to_value(mapped).expect("mapped threads serialize");
        assert_eq!(mapped, expected, "{attempt} mapping after {after}");
    }
}

/// Threads and conversations the daemon lists for the project.
async fn listed(world: &mut DaemonWorld) -> (Vec<Uuid>, Vec<String>) {
    let params = json!({"project_id": project_id(world)});
    let LocalServerResult::ReviewThreads(threads) =
        ok(rpc(world, "list_review_threads", params).await)
    else {
        panic!("listing did not return review threads");
    };
    let client = world.local_api.client();
    let LocalServerResult::LocalChatSessionIndex(sessions) = ok(client
        .rpc(LocalServerRequest::LoadLocalChatSessionIndex)
        .await)
    else {
        panic!("loading did not return the session index");
    };
    (
        threads.into_iter().map(|thread| thread.thread_id).collect(),
        sessions.into_iter().map(|session| session.id).collect(),
    )
}

async fn sacrum_threads(world: &DaemonWorld) -> Vec<Value> {
    sacrum_entries(world, "reviewThreads", "threadId payload").await
}

async fn anchor_refs(repository: &Path) -> String {
    git(repository, &["for-each-ref", ANCHOR_REFS]).await
}

/// Expect no thread, no conversation besides the main one, and no anchor ref.
async fn assert_nothing_saved(world: &mut DaemonWorld) {
    let parent = world.review_anchors.parent.clone();
    let (threads, sessions) = listed(world).await;
    assert_eq!(threads, [] as [Uuid; 0], "the failed capture left a thread");
    assert_eq!(sessions, [parent.as_str()], "only the main conversation");
    assert_eq!(sacrum_threads(world).await, [] as [Value; 0]);
    let chats = sacrum_entries(world, "chatCatalog", "chatId").await;
    assert_eq!(chats, [json!({"chatId": parent})]);

    let folder = world.review_anchors.folder();
    if folder.join(".git").exists() {
        assert_eq!(anchor_refs(&folder).await, "", "orphan anchor ref");
    }
}

#[given("a daemon for a Git project with staged and unstaged edits")]
pub async fn daemon_for_git_project(world: &mut DaemonWorld) {
    let folder = ProjectFolder::create();
    let path = folder.path();
    git(path, &["init", "-b", "main"]).await;
    write_source(path, &source("const second = 2;\n"));
    git(path, &["add", FILE]).await;
    git(path, &["commit", "-m", "baseline"]).await;
    // The index and the working tree disagree about the line under review.
    write_source(path, &source("const selected = 41;\n"));
    git(path, &["add", FILE]).await;
    write_source(path, &source(SNIPPET));
    start_daemon(world, folder).await;
}

#[given("a daemon for a project folder without a Git repository")]
pub async fn daemon_for_plain_folder(world: &mut DaemonWorld) {
    let folder = ProjectFolder::create();
    write_source(folder.path(), &source(SNIPPET));
    start_daemon(world, folder).await;
}

async fn start_daemon(world: &mut DaemonWorld, folder: ProjectFolder) {
    world.daemon_has_account_token = true;
    let path = folder.path().to_str().expect("UTF-8 path").to_owned();
    world.review_anchors.folder = Some(folder);
    configured_daemon_for(world, &path).await;
}

#[when("I capture a review anchor on the unstaged line")]
pub async fn capture_anchor(world: &mut DaemonWorld) {
    ensure_parent(world).await;
    let folder = world.review_anchors.folder();
    world.review_anchors.edits = Some(Edits::read(&folder).await);
    let parent = world.review_anchors.parent.clone();
    let anchor = ok(capture(world, &folder, &parent).await);
    world.review_anchors.anchor = Some(anchor);
}

#[when("I capture a review anchor in a nested repository")]
pub async fn capture_nested_anchor(world: &mut DaemonWorld) {
    ensure_parent(world).await;
    let folder = world.review_anchors.folder();
    // The conversation belongs to the project, but the anchor's objects and
    // ref live in another object database.
    let nested = folder.join("nested");
    std::fs::create_dir(&nested).expect("create nested folder");
    git(&nested, &["init", "-b", "main"]).await;
    git(&nested, &["commit", "--allow-empty", "-m", "baseline"]).await;
    write_source(&nested, &source(SNIPPET));

    let parent = world.review_anchors.parent.clone();
    let anchor = ok(capture(world, &nested, &parent).await);
    let target = git(&nested, &["rev-parse", &anchor.reference()]).await;
    assert_eq!(target, anchor.blob);
    assert_eq!(
        anchor_refs(&folder).await,
        "",
        "ref in the outer repository"
    );
    world.review_anchors.anchor = Some(anchor);
}

#[then("the anchor retains the selected snippet and is saved with its conversation")]
pub async fn anchor_saved(world: &mut DaemonWorld) {
    let anchor = world.review_anchors.anchor();
    let parent = world.review_anchors.parent.clone();
    let repository = &anchor.repository;
    assert_eq!(anchor.code, SNIPPET);
    assert_eq!(anchor.commit, git(repository, &["rev-parse", "HEAD"]).await);
    let target = git(repository, &["rev-parse", &anchor.reference()]).await;
    assert_eq!(target, anchor.blob);
    assert_eq!(
        git(repository, &["cat-file", "blob", &anchor.blob]).await,
        source(SNIPPET).trim_end()
    );
    assert_position(world, Some(2), "the capture").await;

    let saved = (vec![anchor.thread], vec![parent.clone()]);
    assert_eq!(listed(world).await, saved);
    let threads = sacrum_threads(world).await;
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0]["threadId"], json!(anchor.thread));
    let payload = &threads[0]["payload"];
    assert_eq!(payload["parent_chat_id"], json!(parent));
    assert_eq!(payload["original_blob_id"], json!(anchor.blob));
    assert_eq!(payload["deleted"], false);
}

#[then("capturing and mapping leave the staged and unstaged edits unchanged")]
pub async fn edits_unchanged(world: &mut DaemonWorld) {
    let before = world.review_anchors.edits.as_ref().expect("edits recorded");
    assert!(before.staged.contains("+const selected = 41;"));
    assert!(before.unstaged.contains("+const selected = 42;"));
    let after = Edits::read(&world.review_anchors.folder()).await;
    assert_eq!(&after, before);
}

#[then("the anchor follows its line through an uncommitted edit, a branch switch and a rebase")]
pub async fn anchor_follows(world: &mut DaemonWorld) {
    let folder = world.review_anchors.folder();
    let path = folder.as_path();
    write_source(path, &format!("// shifted\n{}", source(SNIPPET)));
    assert_position(world, Some(3), "an uncommitted edit").await;

    git(path, &["switch", "-c", "shifted"]).await;
    git(path, &["add", FILE]).await;
    git(path, &["commit", "-m", "shift the selection"]).await;
    assert_position(world, Some(3), "committing the edit").await;

    git(path, &["switch", "main"]).await;
    assert_position(world, None, "switching to a branch without the line").await;
    git(path, &["commit", "--allow-empty", "-m", "new baseline"]).await;
    git(path, &["switch", "shifted"]).await;
    assert_position(world, Some(3), "switching back").await;

    let before = git(path, &["rev-parse", "HEAD"]).await;
    git(path, &["rebase", "main"]).await;
    assert_ne!(git(path, &["rev-parse", "HEAD"]).await, before);
    assert_position(world, Some(3), "the rebase").await;
}

#[then("editing the line outdates the anchor but keeps its original snippet")]
pub async fn anchor_outdated(world: &mut DaemonWorld) {
    let anchor = world.review_anchors.anchor();
    write_source(&anchor.repository, &source("const selected = 43;\n"));
    assert_position(world, None, "editing the line").await;

    // The captured version was never committed, so only the anchor's ref
    // protects it here.
    git(&anchor.repository, &["gc", "--prune=now"]).await;
    let params = json!({
        "worktree": anchor.repository,
        "thread_id": anchor.thread,
        "range": range(),
    });
    let LocalServerResult::String(snippet) = ok(rpc(world, "read_review_anchor", params).await)
    else {
        panic!("reading the anchor did not return text");
    };
    assert_eq!(snippet, SNIPPET);
}

#[when("I delete the review thread")]
pub async fn delete_thread(world: &mut DaemonWorld) {
    let thread = world.review_anchors.anchor().thread;
    let params = json!({"project_id": project_id(world), "thread_id": thread});
    ok(rpc(world, "tombstone_review_thread", params).await);
}

#[when("I delete the main conversation")]
pub async fn delete_parent(world: &mut DaemonWorld) {
    let parent = world.review_anchors.parent.clone();
    save_index(world, json!({"sessions": [], "deletedIds": [parent]})).await;
}

#[then("the acknowledged thread deletion releases its Git ref")]
pub async fn ref_released(world: &mut DaemonWorld) {
    let anchor = world.review_anchors.anchor();
    let project = project_id(world);
    ok(world
        .local_api
        .client()
        .wait_for_event(
            &format!("deletion of review thread {}", anchor.thread),
            EVENT_LIMIT,
            |event| {
                let WsEventPayload::ReviewThreadChanged(change) = event else {
                    return None;
                };
                let deleted = change.project_id == project
                    && change.thread_id == anchor.thread
                    && change.thread.is_none();
                deleted.then_some(())
            },
        )
        .await);

    let threads = sacrum_threads(world).await;
    let deleted = threads
        .iter()
        .find(|entry| entry["threadId"] == json!(anchor.thread))
        .map(|entry| entry["payload"]["deleted"].clone());
    assert_eq!(deleted, Some(json!(true)), "Sacrum recorded the deletion");
    assert!(listed(world).await.0.is_empty());

    let deadline = Instant::now() + EVENT_LIMIT;
    loop {
        let refs = anchor_refs(&anchor.repository).await;
        if refs.is_empty() {
            return;
        }
        assert!(Instant::now() < deadline, "the anchor ref was kept: {refs}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[then(expr = "capturing a review anchor fails with {string} and saves nothing")]
pub async fn capture_fails(world: &mut DaemonWorld, code: String) {
    ensure_parent(world).await;
    let folder = world.review_anchors.folder();
    let check = rpc(
        world,
        "check_review_anchor_worktree",
        json!({"worktree": folder}),
    )
    .await;
    assert_refused(check, &code);
    let parent = world.review_anchors.parent.clone();
    let captured = capture(world, &folder, &parent).await;
    assert_refused(captured, &code);
    assert_nothing_saved(world).await;
}

#[then("a capture for an unknown conversation is refused and saves nothing")]
pub async fn capture_without_parent(world: &mut DaemonWorld) {
    let folder = world.review_anchors.folder();
    let params = json!({"worktree": folder});
    ok(rpc(world, "check_review_anchor_worktree", params).await);
    // This check comes after the ref is written, so the daemon must undo it.
    let captured = capture(world, &folder, "unknown-conversation").await;
    assert_refused(captured, "parent_unavailable");
    assert_nothing_saved(world).await;
}

fn assert_refused<T>(result: Result<T, LocalApiError>, expected: &str) {
    match result {
        Err(LocalApiError::Rpc { code, .. }) => assert_eq!(code, expected),
        Err(error) => panic!("expected {expected}: {error}"),
        Ok(_) => panic!("expected {expected}, but the request succeeded"),
    }
}

#[when("I initialize the Git repository without a commit")]
pub async fn init_repository(world: &mut DaemonWorld) {
    git(&world.review_anchors.folder(), &["init", "-b", "main"]).await;
}

#[then("the failed captures wrote no Git objects")]
pub async fn no_objects(world: &mut DaemonWorld) {
    let folder = world.review_anchors.folder();
    let args = ["cat-file", "--batch-all-objects", "--batch-check"];
    assert_eq!(git(&folder, &args).await, "");
}

#[when("I make the first commit")]
pub async fn first_commit(world: &mut DaemonWorld) {
    let folder = world.review_anchors.folder();
    git(&folder, &["commit", "--allow-empty", "-m", "first commit"]).await;
}
