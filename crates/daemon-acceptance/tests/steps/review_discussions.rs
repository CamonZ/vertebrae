//! Persistence, provider sessions and tool context of review discussions over
//! the daemon's local API.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use cucumber::{given, then, when};
use serde_json::{Value, json};
use uuid::Uuid;
use vertebrae_daemon::local_server::{
    LocalServerRequest, LocalServerResult, WsEventPayload, WsTopic,
};

use crate::DaemonWorld;
use crate::steps::local_api::{EVENT_LIMIT, connect, ok};
use crate::steps::setup::configured_daemon_for;
use crate::support::git_fixture::{ProjectFolder, git};
use crate::support::local_api::LocalApiError;

const FILE: &str = "selection.ts";
const SELECTED: &str = "const selected = 42;";
const LATER: &str = "const later = 99;";
const FIRST_LINE: &str = "const first = 1;";
const READ_TOOL: &str = "toolu_read_selection";

#[derive(Default)]
pub struct ReviewDiscussionState {
    folder: Option<ProjectFolder>,
    main: Conversation,
    discussion: Conversation,
    /// The anchored threads; every scenario but one has a single thread.
    threads: Vec<Thread>,
    /// Index rows as last saved.
    saved: Vec<Value>,
    /// Main turns that recorded a version of the file.
    recorded_turns: Vec<String>,
    launches_before_restart: usize,
}

#[derive(Clone, Default)]
struct Conversation {
    id: String,
    backend: String,
    resume_id: String,
}

#[derive(Clone)]
struct Thread {
    id: Uuid,
    location: Value,
    line: u32,
    commit: String,
    blob: String,
    snippet: String,
}

/// Model, effort and speed a conversation runs on.
#[derive(Clone, Copy)]
struct Choice {
    model: &'static str,
    effort: Option<&'static str>,
    speed: Option<&'static str>,
}

const MAIN_CHOICE: Choice = Choice {
    model: "claude-opus-5-6",
    effort: None,
    speed: None,
};

const OWN_CHOICE: Choice = Choice {
    model: "claude-fable-5-2",
    effort: Some("high"),
    speed: Some("fast"),
};

impl ReviewDiscussionState {
    fn folder(&self) -> PathBuf {
        let folder = self.folder.as_ref().expect("project folder was created");
        folder.path().to_path_buf()
    }

    fn thread(&self) -> Thread {
        let [thread] = self.threads.as_slice() else {
            panic!("expected one thread, found {}", self.threads.len());
        };
        thread.clone()
    }
}

fn source(second_line: &str) -> String {
    format!("{FIRST_LINE}\n{second_line}\nconst third = 3;\n")
}

fn write_source(world: &DaemonWorld, contents: &str) {
    let path = world.review_discussions.folder().join(FILE);
    std::fs::write(path, contents).expect("write the selected file");
}

fn project_id(world: &DaemonWorld) -> String {
    world.project_id.clone().expect("project configured")
}

/// Send a request in its wire form, as the desktop app does.
async fn rpc(
    world: &mut DaemonWorld,
    op: &str,
    params: Value,
) -> Result<LocalServerResult, LocalApiError> {
    let request = serde_json::from_value(json!({"op": op, "params": params}))
        .unwrap_or_else(|error| panic!("invalid {op} request: {error}"));
    world.local_api.client().rpc(request).await
}

// Provider mock

fn turn_fixture(world: &DaemonWorld) -> PathBuf {
    world.capture_dir.join("discussion-turn.jsonl")
}

/// Script what the provider streams for every following turn.
fn script_turn(world: &DaemonWorld, messages: &[Value]) {
    let result = json!({
        "type": "result", "subtype": "success", "session_id": "fixture", "duration_ms": 25,
        "total_cost_usd": 0.0, "is_error": false, "result": "done", "num_turns": 1,
    });
    let lines: Vec<String> = messages
        .iter()
        .chain([&result])
        .map(Value::to_string)
        .collect();
    std::fs::write(turn_fixture(world), lines.join("\n") + "\n").expect("script provider turn");
}

fn assistant(id: &str, content: Value) -> Value {
    json!({
        "type": "assistant", "session_id": "fixture",
        "message": {
            "id": id, "role": "assistant", "model": "claude-sonnet-4",
            "usage": {"input_tokens": 12, "output_tokens": 3}, "content": [content],
        },
    })
}

fn script_answer(world: &DaemonWorld) {
    let text = json!({"type": "text", "text": "Fixture answer."});
    script_turn(world, &[assistant("msg_answer", text)]);
}

fn script_file_read(world: &DaemonWorld) {
    let call = json!({
        "type": "tool_use", "id": READ_TOOL, "name": "Read", "input": {"file_path": FILE},
    });
    let result = json!({
        "type": "user", "session_id": "fixture",
        "message": {"role": "user", "content": [{
            "type": "tool_result", "tool_use_id": READ_TOOL, "content": source(SELECTED),
        }]},
    });
    let text = json!({"type": "text", "text": "It declares three constants."});
    script_turn(
        world,
        &[
            assistant("msg_read", call),
            result,
            assistant("msg_answer", text),
        ],
    );
}

fn captured(world: &DaemonWorld, file: &str) -> Vec<Value> {
    std::fs::read_to_string(world.capture_dir.join(file))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).expect("captured JSON line"))
        .collect()
}

/// Arguments of every conversation the daemon started, oldest first. One-shot
/// runs, such as title inference, take no turns on stdin.
fn launches(world: &DaemonWorld) -> Vec<Vec<String>> {
    captured(world, "invocations.jsonl")
        .into_iter()
        .map(|args| serde_json::from_value(args).expect("argv is a string list"))
        .filter(|args: &Vec<String>| args.iter().any(|arg| arg == "--input-format"))
        .collect()
}

fn turns(world: &DaemonWorld) -> Vec<Value> {
    captured(world, "stdin_turns.jsonl")
}

/// The different values given for `flag`. The daemon passes some flags twice;
/// repeats of the same value count once.
fn flag_values<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
    let mut values: Vec<_> = args
        .windows(2)
        .filter(|pair| pair[0] == flag)
        .map(|pair| pair[1].as_str())
        .collect();
    values.dedup();
    values
}

fn has_discussion_instructions(args: &[String]) -> bool {
    flag_values(args, "--append-system-prompt")
        .iter()
        .any(|text| text.contains("# Selection discussion"))
}

// Conversations

/// Wait for the first `kind` chat event of `backend` and return its payload.
async fn chat_event(world: &mut DaemonWorld, backend: &str, kind: &str) -> Value {
    ok(world
        .local_api
        .client()
        .wait_for_event(
            &format!("{kind} event of {backend}"),
            EVENT_LIMIT,
            |event| chat_payload(event, backend, kind),
        )
        .await)
}

/// The body of `event` if it is a `kind` chat event of `backend`.
fn chat_payload(event: &WsEventPayload, backend: &str, kind: &str) -> Option<Value> {
    let WsEventPayload::Chat(event) = event else {
        return None;
    };
    let event = serde_json::to_value(event).ok()?;
    let body = &event["data"]["data"];
    (event["kind"] == "local_chat"
        && event["data"]["event_kind"] == kind
        && body["backend_session_id"] == backend)
        .then(|| body.clone())
}

/// Start a conversation's provider process with `question` as its first turn
/// and wait for the answer, returning the turn's ID. An existing resume ID
/// continues that session.
async fn launch(
    world: &mut DaemonWorld,
    conversation: &mut Conversation,
    choice: Choice,
    question: &str,
) -> String {
    let folder = world.review_discussions.folder();
    let discussion = conversation.id == world.review_discussions.discussion.id;
    let resume = Some(&conversation.resume_id).filter(|id| !id.is_empty());
    conversation.backend = format!("local-{}-{}", conversation.id, Uuid::new_v4().simple());
    let input = json!({"input": {
        "discussion": discussion,
        "harness": "claude",
        "backend_session_id": conversation.backend,
        "chat_session_id": conversation.id,
        "recording_worktree": folder,
        "recording_branch": "main",
        "working_dir": folder,
        "initial_prompt": question,
        "provider_resume_id": resume,
        "model_id": choice.model,
        "reasoning_effort": choice.effort,
        "speed_tier": choice.speed,
        "permission_mode": "acceptEdits",
        "personality": null,
    }});
    ok(rpc(world, "create_local_chat_session", input).await);
    let init = chat_event(world, &conversation.backend, "init").await;
    conversation.resume_id = init["provider_resume_id"]
        .as_str()
        .expect("the provider named its session")
        .to_owned();
    answered(world, conversation).await
}

/// Wait for the conversation's turn to end and return the turn's ID.
async fn answered(world: &mut DaemonWorld, conversation: &Conversation) -> String {
    let end = chat_event(world, &conversation.backend, "end").await;
    assert_eq!(end["is_error"], false, "the turn failed");
    end["turn_id"].as_str().expect("turn ID").to_owned()
}

async fn send(world: &mut DaemonWorld, conversation: &Conversation, question: &str) -> String {
    let params = json!({"backend_session_id": conversation.backend, "content": question});
    ok(rpc(world, "send_local_chat_message", params).await);
    answered(world, conversation).await
}

fn index_row(world: &DaemonWorld, conversation: &Conversation, choice: Choice) -> Value {
    let state = &world.review_discussions;
    let folder = state.folder();
    let is_discussion = conversation.id == state.discussion.id;
    let resume = Some(&conversation.resume_id).filter(|id| !id.is_empty());
    let mut row = json!({
        "id": conversation.id, "label": "Project Chat", "harness": "claude",
        "title": if is_discussion { "Inline question" } else { "Main question" },
        "titleStatus": "manual", "titleUserMessageCount": 1, "messageCount": 2,
        "selectedModelId": choice.model, "selectedReasoningEffort": choice.effort,
        "selectedSpeedTier": choice.speed, "threadTotalTokens": if is_discussion { 34 } else { 21 },
        "createdAt": "2026-11-06T00:00:00Z", "updatedAt": "2026-11-06T00:00:00Z",
        "projectPath": folder, "providerResumeId": resume,
        "lifecycle": "idle", "status": "open",
    });
    if is_discussion {
        row["discussionBinding"] = json!({
            "worktreePath": folder,
            "reviewThreadId": state.thread().id,
            "parentChatId": state.main.id,
        });
    }
    row
}

/// Save a conversation's index row, as the desktop app does after a turn.
async fn save(world: &mut DaemonWorld, conversation: &Conversation, choice: Choice) {
    let row = index_row(world, conversation, choice);
    let input = json!({"input": {"changedIds": [conversation.id], "sessions": [row]}});
    ok(rpc(world, "save_local_chat_session_index", input).await);
    let saved = &mut world.review_discussions.saved;
    saved.retain(|other| other["id"] != row["id"]);
    saved.push(row);
}

async fn listed_conversations(world: &mut DaemonWorld) -> Vec<Value> {
    let client = world.local_api.client();
    let LocalServerResult::LocalChatSessionIndex(rows) = ok(client
        .rpc(LocalServerRequest::LoadLocalChatSessionIndex)
        .await)
    else {
        panic!("loading did not return the session index");
    };
    rows.iter()
        .map(|row| serde_json::to_value(row).expect("index rows serialize"))
        .collect()
}

/// Expect exactly the saved conversations, with every field as saved.
async fn assert_conversations_saved(world: &mut DaemonWorld) {
    let listed = listed_conversations(world).await;
    let saved = world.review_discussions.saved.clone();
    assert_eq!(listed.len(), saved.len(), "listed conversations");
    for expected in saved {
        let row = listed
            .iter()
            .find(|row| row["id"] == expected["id"])
            .expect("the conversation is listed");
        for (field, value) in expected.as_object().expect("index row") {
            assert_eq!(&row[field], value, "{field} of {}", expected["id"]);
        }
    }
}

// Threads

fn subject(text: &str) -> Value {
    json!({"kind": "selection", "selectedText": text})
}

async fn capture(
    world: &mut DaemonWorld,
    source: Value,
    parent: &str,
    line: u32,
    text: &str,
) -> Result<Thread, LocalApiError> {
    let folder = world.review_discussions.folder();
    let id = Uuid::new_v4();
    let location = json!({"path": FILE, "side": "RIGHT", "source": source});
    let params = json!({"request": {
        "worktree": folder, "threadId": id, "location": location,
        "range": {"startLine": line, "line": line}, "subject": subject(text),
        "parent": {"chatId": parent, "projectPath": folder},
    }});
    let LocalServerResult::CapturedReviewAnchor(anchor) =
        rpc(world, "capture_review_anchor", params).await?
    else {
        panic!("capture did not return an anchor");
    };
    assert_eq!(anchor.code, format!("{text}\n"));
    Ok(Thread {
        id,
        location,
        line,
        commit: anchor.original_commit_id,
        blob: anchor.original_blob_id,
        snippet: anchor.code,
    })
}

async fn anchor(world: &mut DaemonWorld, source: Value, line: u32, text: &str) {
    let parent = world.review_discussions.main.id.clone();
    let thread = ok(capture(world, source, &parent, line, text).await);
    world.review_discussions.threads.push(thread);
}

async fn listed_threads(world: &mut DaemonWorld) -> Vec<Value> {
    let params = json!({"project_id": project_id(world)});
    let LocalServerResult::ReviewThreads(threads) =
        ok(rpc(world, "list_review_threads", params).await)
    else {
        panic!("listing did not return review threads");
    };
    threads
        .iter()
        .map(|thread| serde_json::to_value(thread).expect("threads serialize"))
        .collect()
}

/// Where the thread's original lines are in the checkout now.
async fn map(world: &mut DaemonWorld, thread: &Thread) -> Value {
    let params = json!({
        "worktree": world.review_discussions.folder(),
        "threads": [{
            "threadId": thread.id, "originalBlobId": thread.blob, "location": thread.location,
            "range": {"startLine": thread.line, "line": thread.line},
        }],
    });
    let LocalServerResult::MappedReviewThreads(mapped) =
        ok(rpc(world, "map_review_threads", params).await)
    else {
        panic!("mapping did not return threads");
    };
    let mapped = serde_json::to_value(mapped).expect("mapped threads serialize");
    json!({
        "status": mapped[0]["status"],
        "startLine": mapped[0]["startLine"],
        "line": mapped[0]["line"],
    })
}

async fn assert_snippet_kept(world: &mut DaemonWorld, thread: &Thread) {
    let params = json!({
        "worktree": world.review_discussions.folder(), "thread_id": thread.id,
        "range": {"startLine": thread.line, "line": thread.line},
    });
    let LocalServerResult::String(snippet) = ok(rpc(world, "read_review_anchor", params).await)
    else {
        panic!("reading the anchor did not return text");
    };
    assert_eq!(snippet, thread.snippet);
}

/// Expect the thread's saved position to agree with the checkout, and its
/// original anchor to be as captured, in the daemon and in Sacrum.
async fn assert_position(world: &mut DaemonWorld, line: Option<u32>, noted: bool) {
    let thread = world.review_discussions.thread();
    let status = if line.is_some() { "open" } else { "outdated" };
    let position = json!({"status": status, "startLine": line, "line": line});
    assert_eq!(map(world, &thread).await, position, "mapped position");

    let listed = listed_threads(world).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["threadId"], json!(thread.id));
    let origin = (thread.location["source"]["kind"] == "full_file").then_some("full-file:null");
    let expected = [
        (
            "parentChatId",
            "parent_chat_id",
            json!(world.review_discussions.main.id),
        ),
        ("path", "path", json!(FILE)),
        ("originRef", "origin_ref", json!(origin)),
        (
            "originalCommitId",
            "original_commit_id",
            json!(thread.commit),
        ),
        ("originalBlobId", "original_blob_id", json!(thread.blob)),
        (
            "originalStartLine",
            "original_start_line",
            json!(thread.line),
        ),
        ("originalLine", "original_line", json!(thread.line)),
        ("status", "status", json!(status)),
        ("startLine", "start_line", json!(line)),
        ("line", "line", json!(line)),
        ("outdatedNoted", "outdated_noted", json!(noted)),
    ];
    let remote = sacrum_entries(world, "reviewThreads", "threadId payload").await;
    assert_eq!(remote.len(), 1);
    assert_eq!(remote[0]["threadId"], json!(thread.id));
    for (field, column, value) in expected {
        assert_eq!(listed[0]["payload"][field], value, "daemon {field}");
        assert_eq!(remote[0]["payload"][column], value, "Sacrum {column}");
    }
    assert_snippet_kept(world, &thread).await;
}

/// Read this installation's `query` entries from Sacrum, bypassing the daemon.
pub(crate) async fn sacrum_entries(world: &DaemonWorld, query: &str, fields: &str) -> Vec<Value> {
    let path = world
        .standalone_daemon()
        .data_dir()
        .join("chat-installation-id");
    let installation = std::fs::read_to_string(path).expect("read the installation ID");
    let page: Value = world
        .graphql()
        .execute(
            &format!(
                "query($project:Uuid4!,$installation:Uuid4!){{{query}(projectId:$project,installationId:$installation){{entries{{{fields}}}}}}}"
            ),
            json!({"project": project_id(world), "installation": installation.trim()}),
            query,
        )
        .await
        .unwrap_or_else(|error| panic!("read {query} from Sacrum: {error}"));
    page["entries"].as_array().expect("entries").clone()
}

// Steps

#[given("a daemon for a project with a changed line")]
pub async fn daemon_for_project(world: &mut DaemonWorld) {
    let folder = ProjectFolder::create();
    let path = folder.path().to_str().expect("UTF-8 path").to_owned();
    world.review_discussions = ReviewDiscussionState {
        main: Conversation {
            id: format!("main-{}", Uuid::new_v4()),
            ..Default::default()
        },
        discussion: Conversation {
            id: format!("discussion-{}", Uuid::new_v4()),
            ..Default::default()
        },
        folder: Some(folder),
        ..Default::default()
    };
    git(path.as_ref(), &["init", "-b", "main"]).await;
    write_source(world, &source("const second = 2;"));
    git(path.as_ref(), &["add", FILE]).await;
    git(path.as_ref(), &["commit", "-m", "baseline"]).await;
    write_source(world, &source(SELECTED));

    std::fs::create_dir_all(&world.capture_dir).expect("create capture folder");
    script_answer(world);
    let fixture = turn_fixture(world).to_string_lossy().into_owned();
    world
        .env
        .insert("MOCK_STDIN_TURN_FIXTURE_FILE".into(), fixture);
    world.daemon_has_account_token = true;
    configured_daemon_for(world, &path).await;
}

/// Connect to the running daemon. The first time, also save the main
/// conversation, which every thread needs.
#[when("I open the project over the local API")]
pub async fn open_project(world: &mut DaemonWorld) {
    connect(world).await;
    ok(world.local_api.client().subscribe(WsTopic::Chat).await);
    ok(world.local_api.client().subscribe_realtime().await);
    world.review_discussions.launches_before_restart = launches(world).len();
    if world.review_discussions.saved.is_empty() {
        let main = world.review_discussions.main.clone();
        save(world, &main, MAIN_CHOICE).await;
    }
}

#[when("I anchor a discussion on the changed line")]
pub async fn anchor_changed_line(world: &mut DaemonWorld) {
    let source = json!({"kind": "worktree", "commit": null});
    anchor(world, source, 2, SELECTED).await;
}

#[when("I anchor a discussion on an unchanged line of the full file")]
pub async fn anchor_unchanged_line(world: &mut DaemonWorld) {
    let source = json!({"kind": "full_file", "turn": null});
    anchor(world, source, 1, FIRST_LINE).await;
}

#[when("a line is inserted above the selection")]
pub async fn insert_line(world: &mut DaemonWorld) {
    write_source(world, &format!("// shifted\n{}", source(SELECTED)));
}

#[when("the selected line is edited")]
#[when("the line below the selection is edited")]
pub async fn edit_second_line(world: &mut DaemonWorld) {
    write_source(world, &source("const selected = 43;"));
}

#[when("the discussion's new position is saved")]
pub async fn save_position(world: &mut DaemonWorld) {
    let thread = world.review_discussions.thread();
    let position = map(world, &thread).await;
    update_thread(world, json!({"kind": "position", "position": position})).await;
}

#[when("the discussion is told that its code changed")]
pub async fn note_outdated(world: &mut DaemonWorld) {
    update_thread(world, json!({"kind": "outdated_note"})).await;
}

async fn update_thread(world: &mut DaemonWorld, payload: Value) {
    let params = json!({
        "project_id": project_id(world),
        "thread_id": world.review_discussions.thread().id,
        "payload": payload,
    });
    ok(rpc(world, "put_review_thread", params).await);
}

#[then(expr = "the discussion is saved at line {int}")]
pub async fn saved_at_line(world: &mut DaemonWorld, line: u32) {
    assert_position(world, Some(line), false).await;
}

#[then("the discussion is saved as outdated and already told")]
pub async fn saved_as_outdated(world: &mut DaemonWorld) {
    assert_position(world, None, true).await;
}

#[when("the main conversation answers a question")]
pub async fn main_answers(world: &mut DaemonWorld) {
    let mut main = world.review_discussions.main.clone();
    launch(world, &mut main, MAIN_CHOICE, "What changed?").await;
    save(world, &main, MAIN_CHOICE).await;
    world.review_discussions.main = main;
}

async fn ask_discussion(world: &mut DaemonWorld, choice: Choice, question: &str) {
    let mut discussion = world.review_discussions.discussion.clone();
    launch(world, &mut discussion, choice, question).await;
    save(world, &discussion, choice).await;
    world.review_discussions.discussion = discussion;
}

#[when("I ask the discussion a question and a follow-up")]
pub async fn ask_and_follow_up(world: &mut DaemonWorld) {
    ask_discussion(world, MAIN_CHOICE, "Why this value?").await;
    let discussion = world.review_discussions.discussion.clone();
    send(world, &discussion, "Explain more").await;
}

#[then("both turns ran in one provider session of its own")]
pub async fn one_provider_session(world: &mut DaemonWorld) {
    assert_eq!(
        turns(world),
        ["What changed?", "Why this value?", "Explain more"]
    );
    let launches = launches(world);
    assert_eq!(launches.len(), 2, "one launch per conversation");
    assert!(!has_discussion_instructions(&launches[0]));
    assert!(has_discussion_instructions(&launches[1]));
    let state = &world.review_discussions;
    assert_ne!(state.discussion.resume_id, state.main.resume_id);
}

#[then("Sacrum records the discussion under its parent and thread")]
pub async fn sacrum_records_discussion(world: &mut DaemonWorld) {
    let chats = sacrum_entries(world, "chatCatalog", "chatId payload").await;
    let state = &world.review_discussions;
    assert_eq!(chats.len(), 2, "the main conversation and its discussion");
    let entry = chats
        .iter()
        .find(|entry| entry["chatId"] == state.discussion.id.as_str())
        .expect("the discussion is recorded");
    let payload = &entry["payload"];
    assert_eq!(payload["parent_chat_id"], state.main.id.as_str());
    assert_eq!(payload["review_thread_id"], json!(state.thread().id));
    assert_eq!(payload["deleted"], false);
    assert!(payload["task_id"].is_null());
    let metadata = &payload["metadata"];
    assert_eq!(metadata["kind"], "discussion");
    assert_eq!(metadata["title"], "Inline question");
    assert_eq!(metadata["threadTotalTokens"], 34);
    assert_eq!(
        metadata["providerResumeId"],
        state.discussion.resume_id.as_str()
    );

    let threads = sacrum_entries(world, "reviewThreads", "threadId payload").await;
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0]["threadId"], json!(state.thread().id));
    assert_eq!(
        threads[0]["payload"]["parent_chat_id"],
        state.main.id.as_str()
    );
}

#[then("both conversations keep their saved identities")]
pub async fn conversations_saved(world: &mut DaemonWorld) {
    assert_eq!(world.review_discussions.saved.len(), 2);
    assert_conversations_saved(world).await;
}

#[when("I ask the discussion a question after the restart")]
pub async fn ask_after_restart(world: &mut DaemonWorld) {
    // Resume from what the restarted daemon lists, not from memory.
    let id = world.review_discussions.discussion.id.clone();
    let rows = listed_conversations(world).await;
    let row = rows.iter().find(|row| row["id"] == id.as_str());
    let resume_id = row.expect("the discussion is listed")["providerResumeId"]
        .as_str()
        .expect("the discussion can be resumed")
        .to_owned();
    world.review_discussions.discussion.resume_id = resume_id;
    ask_discussion(world, MAIN_CHOICE, "Continue after restart").await;
}

#[then("the question resumes the discussion's provider session")]
pub async fn resumed(world: &mut DaemonWorld) {
    let state = &world.review_discussions;
    let launches = launches(world);
    let [resumed] = &launches[state.launches_before_restart..] else {
        panic!("expected one launch after the restart: {launches:#?}");
    };
    assert!(resumed.contains(&format!("--resume={}", state.discussion.resume_id)));
    assert!(!resumed.iter().any(|arg| arg == "--session-id"));
    assert_eq!(turns(world).last(), Some(&json!("Continue after restart")));
}

#[when("the main conversation records a tool patch")]
pub async fn record_tool_patch(world: &mut DaemonWorld) {
    script_file_read(world);
    main_answers(world).await;
    script_answer(world);
    let state = &world.review_discussions;
    let annotation = json!({
        "session_id": state.main.id,
        "tool_id": READ_TOOL,
        "kind": "worktree_delta",
        "recorded_at": "2026-11-06T00:00:00Z",
        "payload": {
            "patch": "",
            "files": [{"path": FILE, "status": "modified"}],
            "worktree": state.folder(),
            "aggregate": false,
            "overlapping": false,
            "review_post_images": {FILE: source(SELECTED)},
        },
    });
    let folder = world
        .standalone_daemon()
        .data_dir()
        .join("local-chat-annotations");
    std::fs::create_dir_all(&folder).expect("create annotation folder");
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join(format!("{}.jsonl", state.main.id)))
        .expect("open annotation log");
    std::io::Write::write_all(&mut log, format!("{annotation}\n").as_bytes())
        .expect("append the recorded patch");
    // The thread must be anchored on the patch, not on the live file.
    write_source(world, &source(LATER));
}

#[when("I anchor a discussion on the recorded patch")]
pub async fn anchor_patch(world: &mut DaemonWorld) {
    let chat = &world.review_discussions.main.id;
    let source = json!({"kind": "tool_call", "chatId": chat, "toolUseId": READ_TOOL});
    anchor(world, source, 2, SELECTED).await;
}

#[then("the thread is saved on its tool call without a conversation")]
pub async fn thread_without_conversation(world: &mut DaemonWorld) {
    let thread = world.review_discussions.thread();
    let listed = listed_threads(world).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["threadId"], json!(thread.id));
    assert_eq!(listed[0]["payload"]["homeKind"], "tool_call");
    assert_eq!(listed[0]["payload"]["toolUseId"], READ_TOOL);
    assert_snippet_kept(world, &thread).await;
    assert_eq!(world.review_discussions.saved.len(), 1);
    assert_conversations_saved(world).await;
}

#[when("I ask the discussion its first question")]
pub async fn ask_first_question(world: &mut DaemonWorld) {
    ask_discussion(world, MAIN_CHOICE, "Explain the tool selection").await;
}

#[then("the question starts a new provider session")]
pub async fn started_anew(world: &mut DaemonWorld) {
    let state = &world.review_discussions;
    let launches = launches(world);
    let [started] = &launches[state.launches_before_restart..] else {
        panic!("expected one launch after the restart: {launches:#?}");
    };
    assert!(has_discussion_instructions(started));
    assert!(!started.iter().any(|arg| arg.starts_with("--resume")));
    assert_ne!(state.discussion.resume_id, state.main.resume_id);
    assert_eq!(
        turns(world).last(),
        Some(&json!("Explain the tool selection"))
    );
}

#[when("two main turns record different versions of the file")]
pub async fn record_two_versions(world: &mut DaemonWorld) {
    let mut main = world.review_discussions.main.clone();
    let first = launch(world, &mut main, MAIN_CHOICE, "First version?").await;
    wait_until_recorded(world, &first, SELECTED).await;
    write_source(world, &source(LATER));
    let second = send(world, &main, "Second version?").await;
    wait_until_recorded(world, &second, LATER).await;
    save(world, &main, MAIN_CHOICE).await;
    world.review_discussions.main = main;
    assert_ne!(first, second);
    world.review_discussions.recorded_turns = vec![first, second];
}

/// The file is recorded after the turn ends, so wait before changing it.
async fn wait_until_recorded(world: &mut DaemonWorld, turn: &str, line: &str) {
    let deadline = Instant::now() + EVENT_LIMIT;
    let params = json!({
        "session_id": world.review_discussions.main.id, "turn_id": turn, "path": FILE,
    });
    loop {
        let LocalServerResult::HistoryRead(read) =
            ok(rpc(world, "read_chat_history_file", params.clone()).await)
        else {
            panic!("reading history did not return a file");
        };
        let read = serde_json::to_value(read).expect("history reads serialize");
        if read["contents"] == source(line) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the turn was not recorded: {read}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn recorded_source(session: &str, turn: &str) -> Value {
    json!({"kind": "full_file", "turn": {"sessionId": session, "turnId": turn}})
}

#[when("I anchor a discussion on each recorded version")]
pub async fn anchor_recorded_versions(world: &mut DaemonWorld) {
    let state = &world.review_discussions;
    let (main, recorded) = (state.main.id.clone(), state.recorded_turns.clone());
    for (turn, text) in recorded.iter().zip([SELECTED, LATER]) {
        anchor(world, recorded_source(&main, turn), 2, text).await;
    }
}

#[then("another conversation cannot anchor on those turns")]
pub async fn foreign_turn_refused(world: &mut DaemonWorld) {
    // Saved like the main conversation, so only the turn's owner differs.
    let other = Conversation {
        id: format!("other-{}", Uuid::new_v4()),
        ..Default::default()
    };
    save(world, &other, MAIN_CHOICE).await;
    let state = &world.review_discussions;
    let source = recorded_source(&state.main.id, &state.recorded_turns[0]);
    match capture(world, source, &other.id, 2, SELECTED).await {
        Err(LocalApiError::Rpc { code, .. }) => assert_eq!(code, "content_unavailable"),
        Err(error) => panic!("expected a refusal: {error}"),
        Ok(_) => panic!("anchored on another conversation's turn"),
    }
    assert_eq!(listed_threads(world).await.len(), 2);
}

#[when("the live file is deleted")]
pub async fn delete_live_file(world: &mut DaemonWorld) {
    let path = world.review_discussions.folder().join(FILE);
    std::fs::remove_file(path).expect("delete the live file");
}

#[then("each discussion keeps its own turn and recorded text")]
pub async fn recorded_threads_kept(world: &mut DaemonWorld) {
    let listed = listed_threads(world).await;
    assert_eq!(listed.len(), 2);
    let state = &world.review_discussions;
    let (main, recorded) = (state.main.id.clone(), state.recorded_turns.clone());
    let threads = state.threads.clone();
    for (thread, turn) in threads.iter().zip(&recorded) {
        let row = listed
            .iter()
            .find(|row| row["threadId"] == json!(thread.id))
            .expect("the thread is listed");
        let origin = format!("full-file:{}", json!([main, turn]));
        assert_eq!(row["payload"]["originRef"], origin);
        assert_eq!(row["payload"]["parentChatId"], main.as_str());
        assert_eq!(row["payload"]["originalBlobId"], thread.blob.as_str());
        assert_snippet_kept(world, thread).await;
    }
}

#[when("the discussion reads the file on a model of its own")]
pub async fn discussion_reads_file(world: &mut DaemonWorld) {
    script_file_read(world);
    ask_discussion(world, OWN_CHOICE, "What does this file do?").await;
    script_answer(world);
}

#[then("the Read call and its result reach only the discussion")]
pub async fn tool_events_isolated(world: &mut DaemonWorld) {
    let state = &world.review_discussions;
    let (main, discussion) = (state.main.backend.clone(), state.discussion.backend.clone());
    let call = chat_event(world, &discussion, "tool_call").await;
    assert_eq!(call["tool_id"], READ_TOOL);
    assert_eq!(call["tool_name"], "Read");
    let input = call["input"].as_str().expect("tool input");
    let input: Value = serde_json::from_str(input).expect("tool input is JSON");
    assert_eq!(input["file_path"], FILE);
    let result = chat_event(world, &discussion, "tool_result").await;
    assert_eq!(result["tool_id"], READ_TOOL);
    assert_eq!(result["is_error"], false);
    let text = result["result"].as_str().expect("tool result");
    assert_eq!(text, source(SELECTED));

    // The discussion's turn has ended, so nothing of it is still to come.
    let client = world.local_api.client();
    for kind in ["tool_call", "tool_result"] {
        assert!(
            !client.has_buffered_event(|event| chat_payload(event, &main, kind)),
            "{kind} reached the main conversation"
        );
    }
}

#[then("the discussion has the main conversation's tools and permissions")]
pub async fn same_tools(world: &mut DaemonWorld) {
    let launches = launches(world);
    let [main, discussion] = launches.as_slice() else {
        panic!("expected two launches: {launches:#?}");
    };
    assert_eq!(flag_values(main, "--permission-mode"), ["acceptEdits"]);
    for flag in [
        "--permission-mode",
        "--setting-sources",
        "--tools",
        "--plugin-dir",
        "--permission-prompt-tool",
    ] {
        assert_eq!(
            flag_values(discussion, flag),
            flag_values(main, flag),
            "{flag}"
        );
    }
    for flag in ["--mcp-config", "--safe-mode"] {
        assert_eq!(
            discussion.iter().any(|arg| arg == flag),
            main.iter().any(|arg| arg == flag),
            "{flag}"
        );
    }
    let [main] = flag_values(main, "--append-system-prompt")[..] else {
        panic!("the main conversation has one set of instructions");
    };
    let [discussion] = flag_values(discussion, "--append-system-prompt")[..] else {
        panic!("the discussion has one set of instructions");
    };
    assert!(discussion.starts_with(main));
    assert!(discussion.contains("# Selection discussion"));
    assert!(!main.contains("# Selection discussion"));
}

/// Inline `--settings` values of a launch.
fn inline_settings(args: &[String]) -> Vec<Value> {
    flag_values(args, "--settings")
        .iter()
        .filter_map(|text| serde_json::from_str(text).ok())
        .collect()
}

#[then("only the discussion uses its own model")]
pub async fn own_model(world: &mut DaemonWorld) {
    let launches = launches(world);
    let [main, discussion] = launches.as_slice() else {
        panic!("expected two launches: {launches:#?}");
    };
    assert_eq!(flag_values(main, "--model"), [MAIN_CHOICE.model]);
    assert!(flag_values(main, "--effort").is_empty());
    let fast = |settings: &Value| settings["fastMode"] == true;
    assert!(!inline_settings(main).iter().any(fast));

    assert_eq!(flag_values(discussion, "--model"), [OWN_CHOICE.model]);
    assert_eq!(flag_values(discussion, "--effort"), ["high"]);
    let settings = inline_settings(discussion);
    assert!(settings.iter().any(fast));
    assert!(
        settings
            .iter()
            .all(|setting| setting.get("outputStyle").is_none())
    );
}

#[when("the main conversation gets another question")]
pub async fn ask_main_again(world: &mut DaemonWorld) {
    let main = world.review_discussions.main.clone();
    send(world, &main, "And the rest?").await;
}

#[then("the main conversation continues on its original launch")]
pub async fn main_launch_kept(world: &mut DaemonWorld) {
    assert_eq!(launches(world).len(), 2, "no new launch");
    assert_eq!(turns(world).last(), Some(&json!("And the rest?")));
}
