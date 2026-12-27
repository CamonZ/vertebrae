//! Local chats of two projects, driven through the daemon's local API.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cucumber::gherkin::Step;
use cucumber::{given, then, when};
use daemon_acceptance::MockResponse;
use serde_json::{Value, json};
use vertebrae_chat_runtime::{ChatRuntimeEvent, LocalChatEvent, LocalChatHarnessKind};
use vertebrae_core::session::{HarnessEventPayloadV1, HarnessEventV1};
use vertebrae_daemon::local_server::{
    LocalServerRequest, LocalServerResult, WsEventPayload, WsTopic,
};
use vertebrae_sacrum_realtime::types::TaskChangedPayload;

use crate::DaemonWorld;
use crate::steps::codex_mocks::{completed_turn, liquid_safe, notification};
use crate::steps::setup::{create_project, create_project_and_daemon};
use crate::support::local_api::{LocalApiError, projected};

const EVENT_LIMIT: Duration = Duration::from_secs(30);
const CREATED_AT: &str = "2026-01-02T03:04:05Z";
const WAIT_FOR_REPLY: &str = r#"{"mock_wait_for_release":"reply"}"#;
const TITLE_FAILURE: &str = "title provider unavailable";

#[derive(Default)]
pub struct LocalChatState {
    projects: Vec<Project>,
    chats: Vec<Chat>,
    /// Every chat event read so far, in arrival order.
    events: Vec<LocalChatEvent>,
}

/// One of the scenario's projects, called "first" or "second" in the steps.
#[derive(Clone)]
struct Project {
    name: &'static str,
    id: String,
    dir: PathBuf,
    task: Option<(String, String)>,
}

#[derive(Clone)]
struct Chat {
    project: Project,
    harness: LocalChatHarnessKind,
    id: String,
    backend_id: String,
    prompt: String,
    reply: [String; 2],
    release: PathBuf,
}

impl Chat {
    fn full_reply(&self) -> String {
        self.reply.concat()
    }

    /// The saved conversation: two turns, so that replay needs several pages.
    fn conversation(&self) -> Vec<String> {
        let name = self.project.name;
        vec![
            format!("user: {name} question"),
            format!("assistant: {}", self.full_reply()),
            format!("user: {name} follow-up"),
            format!("assistant: {name} closing words"),
        ]
    }
}

impl LocalChatState {
    fn project(&self, name: &str) -> &Project {
        self.projects
            .iter()
            .find(|project| project.name == name)
            .unwrap_or_else(|| panic!("no {name:?} project"))
    }

    fn chat(&self, project: &str) -> &Chat {
        self.chats
            .iter()
            .find(|chat| chat.project.name == project)
            .unwrap_or_else(|| panic!("no chat in the {project:?} project"))
    }

    fn events_of<'a>(&'a self, chat: &'a Chat) -> impl Iterator<Item = &'a LocalChatEvent> {
        self.events
            .iter()
            .filter(|event| event.session_id() == chat.backend_id)
    }

    fn finished(&self, chat: &Chat) -> bool {
        self.events_of(chat)
            .any(|event| matches!(event, LocalChatEvent::End(_)))
    }

    /// Everything the chat's reply events said so far.
    fn text(&self, chat: &Chat) -> String {
        let mut text = String::new();
        for event in self.events_of(chat) {
            if let LocalChatEvent::Text(event) = event {
                if event.is_partial {
                    text.push_str(&event.text);
                } else {
                    text.clone_from(&event.text);
                }
            }
        }
        text
    }

    fn provider_id(&self, chat: &Chat) -> String {
        self.events_of(chat)
            .find_map(|event| match event {
                LocalChatEvent::Init(init) => init.provider_resume_id.clone(),
                _ => None,
            })
            .expect("the chat announced its provider conversation")
    }
}

fn ok<T>(result: Result<T, LocalApiError>) -> T {
    result.unwrap_or_else(|error| panic!("{error}"))
}

fn harness_kind(harness: &str) -> LocalChatHarnessKind {
    serde_json::from_value(json!(harness)).expect("known harness")
}

async fn rpc(world: &mut DaemonWorld, request: LocalServerRequest) -> LocalServerResult {
    ok(world.local_api.client().rpc(request).await)
}

/// Read chat events until `done`, keeping all of them for later checks.
async fn observe_chats(
    world: &mut DaemonWorld,
    waiting_for: &str,
    done: impl Fn(&LocalChatState) -> bool,
) {
    let deadline = Instant::now() + EVENT_LIMIT;
    while !done(&world.local_chat) {
        let left = deadline.saturating_duration_since(Instant::now());
        let event = world
            .local_api
            .client()
            .wait_for_event(waiting_for, left, |event| match event {
                WsEventPayload::Chat(event) => match event.as_ref() {
                    ChatRuntimeEvent::LocalChat(event) => Some(event.clone()),
                    _ => None,
                },
                _ => None,
            })
            .await;
        world.local_chat.events.push(ok(event));
    }
}

#[given("a daemon with local API access to two projects")]
pub async fn daemon_with_two_projects(world: &mut DaemonWorld) {
    world.daemon_has_account_token = true;
    // Claude chats need a permission gate to start. The mock never asks it for
    // permission, so it is a program that fails if it is ever launched.
    world
        .env
        .insert("VTB_GATE_PATH".into(), "/bin/false".into());
    let (daemon_id, enrollment_token, first) = create_project_and_daemon(world).await;
    let second = create_project(world).await;
    world.local_chat.projects = [("first", first), ("second", second)]
        .map(|(name, id)| Project {
            name,
            id,
            // Removed with the scenario's captures.
            dir: world.capture_dir.join(name),
            task: None,
        })
        .to_vec();

    let mut mappings = Vec::new();
    for project in &world.local_chat.projects {
        std::fs::create_dir_all(&project.dir).expect("create project directory");
        let dir = project.dir.to_str().expect("UTF-8 project directory");
        mappings.push((project.id.clone(), dir.to_owned()));
    }
    let mappings: Vec<_> = mappings
        .iter()
        .map(|(id, dir)| (id.as_str(), dir.as_str()))
        .collect();
    world
        .start_standalone_daemon_with_projects(&daemon_id, &enrollment_token, &mappings)
        .await;
    world.wait_for_daemon_online(&daemon_id).await;
}

#[when(expr = "I select the {string} project")]
pub async fn select_project(world: &mut DaemonWorld, name: String) {
    let project = world.local_chat.project(&name).clone();
    let request = LocalServerRequest::SetCurrentProject {
        project_id: project.id.clone(),
    };
    let LocalServerResult::CurrentProject(Some(current)) = rpc(world, request).await else {
        panic!("selecting the {name:?} project returned no project");
    };
    assert_eq!(current.project_id, project.id);
    assert_eq!(Path::new(&current.path), project.dir);
}

fn script(world: &DaemonWorld, harness: LocalChatHarnessKind, label: &str) -> MockResponse {
    world.mock_response(&format!("{harness:?}-{label}").to_lowercase())
}

/// Script a reply streamed in two parts, waiting for a release in between.
fn script_reply(
    script: MockResponse,
    harness: LocalChatHarnessKind,
    [start, end]: &[String; 2],
) -> MockResponse {
    let full = format!("{start}{end}");
    if harness == LocalChatHarnessKind::Codex {
        let item = |text: &str| json!({"item": {"id": "m1", "type": "agentMessage", "text": text}});
        let delta = |text: &str| {
            notification(
                "item/agentMessage/delta",
                json!({"itemId": "m1", "delta": text}),
            )
        };
        return script
            .with_stdout_line(notification("item/started", item("")))
            .with_stdout_line(delta(start))
            .with_stdout_line(WAIT_FOR_REPLY)
            .with_stdout_line(delta(end))
            .with_stdout_line(notification("item/completed", item(&full)))
            .with_stdout_line(completed_turn());
    }
    let delta = |text: &str| {
        liquid_safe(&json!({
            "type": "content_block_delta", "delta": {"type": "text_delta", "text": text}
        }))
    };
    script
        .with_stdout_line(delta(start))
        .with_stdout_line(WAIT_FOR_REPLY)
        .with_stdout_line(delta(end))
        .with_stdout_line(liquid_safe(&json!({
            "type": "assistant",
            "message": {"role": "assistant", "content": [{"type": "text", "text": full}]}
        })))
        .with_stdout_line(liquid_safe(&json!({
            "type": "result", "subtype": "success", "is_error": false, "result": full
        })))
}

/// Script how the provider answers a title request, in the steps' words.
fn script_title(script: MockResponse, behavior: &str) -> MockResponse {
    let answer = |title: Value, confidence: f64, sufficient: bool| {
        json!({"title": title, "confidence": confidence, "sufficient_signal": sufficient})
            .to_string()
    };
    match behavior {
        "is unsure" => script.with_stdout_line(answer(Value::Null, 0.1, false)),
        "says nothing" => script,
        "fails" => script.with_exit_code(1).with_stderr_line(TITLE_FAILURE),
        "names it" => script.with_stdout_line(answer(json!("Split the parser"), 0.9, true)),
        other => panic!("unknown title behavior {other:?}"),
    }
}

async fn start_chat(
    world: &mut DaemonWorld,
    harness: &str,
    project: &str,
    title: &str,
    paused: bool,
) {
    // The daemon rejects a second subscription to a topic.
    if world.local_chat.chats.is_empty() {
        ok(world.local_api.client().subscribe(WsTopic::Chat).await);
    }
    let harness = harness_kind(harness);
    let project = world.local_chat.project(project).clone();
    let reply = [
        format!("{} project begins ", project.name),
        format!("and ends in {}", project.name),
    ];
    let label = format!("{}-chat", project.name);
    let prompt = script_reply(script(world, harness, &label), harness, &reply)
        .with_title(script_title(
            script(world, harness, &format!("{}-title", project.name)),
            title,
        ))
        .build()
        .expect("chat script builds");

    let envelope = daemon_acceptance::parse_envelope(&prompt).expect("chat envelope");
    let fixture = world
        .mock_output_dir
        .join(envelope.stdout_file.expect("chat has a fixture"));
    let release =
        daemon_acceptance::mock_response::stdout_release_path(&fixture, WAIT_FOR_REPLY).unwrap();
    // Fixtures are shared by a scenario's examples and by earlier runs.
    if paused {
        let _ = std::fs::remove_file(&release);
    } else {
        std::fs::write(&release, "").expect("release the reply in advance");
    }

    let chat = Chat {
        id: format!("chat-{}", uuid::Uuid::new_v4()),
        backend_id: format!("backend-{}", uuid::Uuid::new_v4()),
        prompt,
        project,
        harness,
        reply,
        release,
    };
    let input = serde_json::from_value(json!({
        "harness": chat.harness,
        "backend_session_id": chat.backend_id,
        "chat_session_id": chat.id,
        "project_id": chat.project.id,
        "working_dir": chat.project.dir,
        "initial_prompt": chat.prompt,
    }))
    .expect("chat input");
    world.local_chat.chats.push(chat);
    let created = rpc(
        world,
        LocalServerRequest::CreateLocalChatSession {
            input: Box::new(input),
        },
    )
    .await;
    assert!(matches!(created, LocalServerResult::OptionalQueueView(_)));
}

#[when(expr = "I start a {string} chat in the {string} project")]
pub async fn start_plain_chat(world: &mut DaemonWorld, harness: String, project: String) {
    start_chat(world, &harness, &project, "names it", false).await;
}

#[when(expr = "I start a {string} chat in the {string} project whose reply pauses halfway")]
pub async fn start_paused_chat(world: &mut DaemonWorld, harness: String, project: String) {
    start_chat(world, &harness, &project, "names it", true).await;
    let chat = world.local_chat.chat(&project).clone();
    observe_chats(world, "the start of a paused reply", |state| {
        state.text(&chat) == chat.reply[0]
    })
    .await;
}

#[when(
    expr = "I start a {string} chat in the {string} project that the provider names \"Split the parser\""
)]
pub async fn start_named_chat(world: &mut DaemonWorld, harness: String, project: String) {
    start_chat(world, &harness, &project, "names it", false).await;
}

#[when(
    regex = r#"^I start a "([^"]+)" chat in the "([^"]+)" project whose naming (says nothing|fails)$"#
)]
pub async fn start_unnamed_chat(
    world: &mut DaemonWorld,
    harness: String,
    project: String,
    failure: String,
) {
    start_chat(world, &harness, &project, &failure, false).await;
}

#[then(expr = "the {string} project's chat finishes while the {string} project's reply is paused")]
pub async fn finishes_while_paused(world: &mut DaemonWorld, done: String, paused: String) {
    finishes(world, done).await;
    let state = &world.local_chat;
    let paused = state.chat(&paused);
    assert!(!state.finished(paused), "the paused chat finished");
    assert_eq!(state.text(paused), paused.reply[0]);
}

#[when("I release the paused reply")]
pub async fn release_reply(world: &mut DaemonWorld) {
    for chat in &world.local_chat.chats {
        std::fs::write(&chat.release, "").expect("release the reply");
    }
}

#[then(expr = "the {string} project's chat finishes with its whole reply")]
pub async fn finishes(world: &mut DaemonWorld, project: String) {
    let chat = world.local_chat.chat(&project).clone();
    observe_chats(
        world,
        &format!("the end of the {project} chat's turn"),
        |state| state.finished(&chat),
    )
    .await;
    let state = &world.local_chat;
    assert_eq!(state.text(&chat), chat.full_reply());
    for event in state.events_of(&chat) {
        match event {
            LocalChatEvent::End(end) => assert!(!end.is_error, "the turn failed"),
            LocalChatEvent::Error(error) => panic!("chat error: {}", error.error),
            _ => {}
        }
    }
}

#[then("no chat received another chat's events")]
pub async fn events_are_separate(world: &mut DaemonWorld) {
    // A reply on the same connection flushes events sent before it.
    rpc(world, LocalServerRequest::Health).await;
    let state = &world.local_chat;
    for event in &state.events {
        let owner = state
            .chats
            .iter()
            .find(|chat| chat.backend_id == event.session_id())
            .expect("every event names a chat of this scenario");
        if let LocalChatEvent::Text(text) = event {
            assert!(
                owner.full_reply().contains(&text.text),
                "the {} chat received {:?}",
                owner.project.name,
                text.text
            );
        }
    }
}

fn captures(world: &DaemonWorld, file: &str) -> Vec<Value> {
    std::fs::read_to_string(world.capture_dir.join(file))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).expect("captured JSON"))
        .collect()
}

#[then("each chat ran in its own project's directory")]
pub async fn chats_ran_in_their_directories(world: &mut DaemonWorld) {
    for chat in &world.local_chat.chats {
        let provider_id = world.local_chat.provider_id(chat);
        // Claude runs one process per chat. Codex runs one server, which is
        // given a directory for each thread.
        let dirs: Vec<Value> = if chat.harness == LocalChatHarnessKind::Codex {
            captures(world, "codex_threads.jsonl")
                .into_iter()
                .filter(|thread| thread["thread"] == provider_id)
                .map(|thread| thread["cwd"].clone())
                .collect()
        } else {
            captures(world, "launches.jsonl")
                .into_iter()
                .filter(|launch| {
                    let argv = launch["argv"].as_array().expect("captured argv");
                    argv.windows(2)
                        .any(|pair| pair[0] == "--session-id" && pair[1] == provider_id)
                })
                .map(|launch| launch["cwd"].clone())
                .collect()
        };
        assert_eq!(dirs, [json!(chat.project.dir)], "{}", chat.project.name);
    }
}

/// Both chats are saved as renamed by the user, which the daemon's own naming
/// must not undo.
#[when("I rename and save both chats")]
pub async fn save_chats(world: &mut DaemonWorld) {
    let state = &world.local_chat;
    let sessions: Vec<Value> = state
        .chats
        .iter()
        .map(|chat| {
            json!({
                "id": chat.id,
                "label": format!("{} chat", chat.project.name),
                "title": format!("{} title", chat.project.name),
                "titleStatus": "manual",
                "titleConfidence": null,
                "titleUserMessageCount": 1,
                "harness": chat.harness,
                "createdAt": CREATED_AT,
                "updatedAt": CREATED_AT,
                "providerResumeId": state.provider_id(chat),
                "messageCount": 2,
                "hasUserMessage": true,
                "lifecycle": "idle",
                "status": "open",
                "projectPath": chat.project.dir,
            })
        })
        .collect();
    let changed: Vec<_> = state.chats.iter().map(|chat| chat.id.clone()).collect();
    save_index(
        world,
        json!({"sessions": sessions, "deletedIds": [], "changedIds": changed}),
    )
    .await;
}

async fn save_index(world: &mut DaemonWorld, input: Value) {
    let input = serde_json::from_value(input).expect("session index input");
    let saved = rpc(
        world,
        LocalServerRequest::SaveLocalChatSessionIndex { input },
    )
    .await;
    assert!(matches!(saved, LocalServerResult::Unit));
}

/// Chats the account catalog holds for `project`, read from Sacrum itself.
async fn catalog_chats(world: &DaemonWorld, project: &Project) -> Vec<(String, Value)> {
    let data_dir = world.standalone_daemon().data_dir();
    let installation = std::fs::read_to_string(data_dir.join("chat-installation-id"))
        .expect("the daemon has an installation ID");
    let page: Value = world
        .graphql()
        .for_project(project.id.clone())
        .execute(
            "query ChatCatalog($p:Uuid4!,$m:Uuid4!){\
             chatCatalog(projectId:$p,installationId:$m,limit:100,includeCompleted:true){\
             entries{chatId payload} nextCursor}}",
            json!({"p": project.id, "m": installation.trim()}),
            "chatCatalog",
        )
        .await
        .expect("read the account catalog");
    assert_eq!(page["nextCursor"], Value::Null);
    page["entries"]
        .as_array()
        .expect("catalog entries")
        .iter()
        .map(|entry| {
            // JSON scalars may arrive encoded as text.
            let payload = match entry["payload"].as_str() {
                Some(text) => serde_json::from_str(text).expect("catalog payload"),
                None => entry["payload"].clone(),
            };
            let id = entry["chatId"].as_str().expect("chat ID").to_owned();
            (id, payload)
        })
        .filter(|(_, payload)| payload["deleted"] != true)
        .collect()
}

/// Check the API's history and Sacrum's catalog of every project against the
/// chats named by their projects in `remaining`.
async fn assert_saved_chats(world: &mut DaemonWorld, remaining: &[&str]) {
    for project in world.local_chat.projects.clone() {
        let expected: Vec<_> = world
            .local_chat
            .chats
            .iter()
            .filter(|chat| chat.project.id == project.id && remaining.contains(&project.name))
            .cloned()
            .collect();
        let request = LocalServerRequest::LoadLocalChatProjectHistory {
            project_id: project.id.clone(),
            include_completed: true,
        };
        let LocalServerResult::LocalChatProjectHistory(history) = rpc(world, request).await else {
            panic!("no history for the {} project", project.name);
        };
        let ids: Vec<_> = history.sessions.iter().map(|chat| &chat.id).collect();
        let expected_ids: Vec<_> = expected.iter().map(|chat| &chat.id).collect();
        assert_eq!(ids, expected_ids, "history of the {} project", project.name);
        for (saved, chat) in history.sessions.iter().zip(&expected) {
            let title = format!("{} title", project.name);
            assert_eq!(saved.metadata.title, Some(title));
            assert_eq!(saved.metadata.harness, chat.harness);
            assert_eq!(saved.project_path.as_deref(), project.dir.to_str());
        }

        let catalog = catalog_chats(world, &project).await;
        let ids: Vec<_> = catalog.iter().map(|(id, _)| id).collect();
        assert_eq!(ids, expected_ids, "catalog of the {} project", project.name);
        for (_, payload) in &catalog {
            assert_eq!(
                payload["metadata"]["title"],
                format!("{} title", project.name)
            );
        }
    }
}

#[then("each project's history and account catalog list only its own chat")]
pub async fn histories_are_separate(world: &mut DaemonWorld) {
    assert_saved_chats(world, &["first", "second"]).await;
}

/// The mocks do not write transcripts, so write each chat's in the format and
/// place its provider would.
#[when("the provider has saved a transcript of each chat")]
pub async fn write_transcripts(world: &mut DaemonWorld) {
    let home = world.standalone_daemon().home();
    for chat in &world.local_chat.chats {
        let id = world.local_chat.provider_id(chat);
        let conversation = chat.conversation();
        let turns = conversation
            .iter()
            .map(|message| message.split_once(": ").expect("role: text"));
        let (path, lines) = if chat.harness == LocalChatHarnessKind::Codex {
            let sessions = home.join(".codex/sessions/2026/01/02");
            (
                sessions.join(format!("rollout-2026-01-02T03-04-05-{id}.jsonl")),
                codex_transcript(&id, turns),
            )
        } else {
            let dir = chat.project.dir.to_string_lossy();
            let dir = dir.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
            (
                home.join(".claude/projects")
                    .join(dir)
                    .join(format!("{id}.jsonl")),
                claude_transcript(&id, turns),
            )
        };
        std::fs::create_dir_all(path.parent().expect("transcript directory"))
            .expect("create transcript directory");
        let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
        std::fs::write(path, body).expect("write transcript");
    }
}

fn claude_transcript<'a>(id: &str, turns: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<Value> {
    turns
        .enumerate()
        .map(|(index, (role, text))| {
            let content = match role {
                "user" => json!(text),
                _ => json!([{"type": "text", "text": text}]),
            };
            json!({
                "type": role,
                "uuid": format!("{id}-{index}"),
                "sessionId": id,
                "timestamp": CREATED_AT,
                "message": {"role": role, "content": content}
            })
        })
        .collect()
}

fn codex_transcript<'a>(id: &str, turns: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<Value> {
    let line = |kind: &str, payload: Value| json!({"timestamp": CREATED_AT, "type": kind, "payload": payload});
    let mut lines = vec![line("session_meta", json!({"id": id}))];
    for (index, (role, text)) in turns.enumerate() {
        let turn = format!("turn-{}", index / 2);
        let message = line(
            "response_item",
            json!({"type": "message", "role": role, "content": [{"type": "text", "text": text}]}),
        );
        if role == "user" {
            lines.push(line(
                "event_msg",
                json!({"type": "task_started", "turn_id": turn}),
            ));
            lines.push(message);
        } else {
            lines.push(message);
            lines.push(line(
                "event_msg",
                json!({"type": "task_complete", "turn_id": turn}),
            ));
        }
    }
    lines
}

/// Replay a saved chat from its newest page back to its first message.
async fn assert_replays(world: &mut DaemonWorld, chat: &Chat) {
    let provider_id = world.local_chat.provider_id(chat);
    let mut events: Vec<HarnessEventV1> = Vec::new();
    let mut cursor = None;
    let mut pages = 0;
    loop {
        let input = serde_json::from_value(json!({
            "session_id": chat.id,
            "harness": chat.harness,
            "provider_resume_id": provider_id,
            "project_path": chat.project.dir,
            "created_at": CREATED_AT,
            "cursor": cursor,
            "limit": 3,
        }))
        .expect("replay input");
        let LocalServerResult::LocalChatSessionReplay(page) = rpc(
            world,
            LocalServerRequest::LoadLocalChatSessionReplay { input },
        )
        .await
        else {
            panic!("no replay of the {} chat", chat.project.name);
        };
        let older = page
            .events
            .iter()
            .map(|event| serde_json::from_str(event).expect("normalized event"));
        events.splice(0..0, older.collect::<Vec<_>>());
        pages += 1;
        assert!(pages < 20, "replay never reached its first page");
        assert_eq!(page.has_more, page.next_cursor.is_some());
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert!(pages > 1, "the conversation fits one page");
    let conversation: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.payload {
            HarnessEventPayloadV1::TurnInput(input) => Some(format!("user: {}", input.content)),
            HarnessEventPayloadV1::Text(text) => Some(format!("assistant: {}", text.text)),
            _ => None,
        })
        .collect();
    assert_eq!(conversation, chat.conversation());
}

#[then("each saved chat replays its own conversation across pages")]
pub async fn chats_replay(world: &mut DaemonWorld) {
    for chat in world.local_chat.chats.clone() {
        assert_replays(world, &chat).await;
    }
}

#[then(expr = "the {string} project's chat still replays")]
pub async fn chat_still_replays(world: &mut DaemonWorld, project: String) {
    let chat = world.local_chat.chat(&project).clone();
    assert_replays(world, &chat).await;
}

#[when(expr = "I delete the {string} project's chat")]
pub async fn delete_chat(world: &mut DaemonWorld, project: String) {
    let chat = world.local_chat.chat(&project).clone();
    let closed = rpc(
        world,
        LocalServerRequest::CloseLocalChatSession {
            backend_session_id: chat.backend_id,
        },
    )
    .await;
    assert!(matches!(closed, LocalServerResult::Unit));
    save_index(
        world,
        json!({"sessions": [], "deletedIds": [chat.id], "changedIds": []}),
    )
    .await;
}

#[then(expr = "only the {string} project's chat is left")]
pub async fn only_chat_left(world: &mut DaemonWorld, project: String) {
    let LocalServerResult::LocalChatSessionIndex(sessions) =
        rpc(world, LocalServerRequest::RecoverLocalChatSessionIndex).await
    else {
        panic!("no session index");
    };
    let ids: Vec<_> = sessions.iter().map(|session| &session.id).collect();
    assert_eq!(ids, [&world.local_chat.chat(&project).id]);
    assert_saved_chats(world, &[&project]).await;
}

#[then(expr = "a {string} title request in the {string} project's directory has these outcomes:")]
pub async fn title_outcomes(
    world: &mut DaemonWorld,
    harness: String,
    project: String,
    step: &Step,
) {
    let harness = harness_kind(&harness);
    let dir = world.local_chat.project(&project).dir.clone();
    let table = step.table.as_ref().expect("title outcomes");
    for row in &table.rows[1..] {
        let [behavior, expected] = row.as_slice() else {
            panic!("expected a provider and an outcome: {row:?}");
        };
        let label = behavior.replace(' ', "-");
        let prompt = script(world, harness, &label)
            .with_title(script_title(
                script(world, harness, &format!("{label}-title")),
                behavior,
            ))
            .build()
            .expect("title script builds");
        let earlier = captures(world, "titles.jsonl").len();
        let outcome = infer_title(world, harness, &[&prompt, "Then split it"], &dir).await;
        assert_eq!(&outcome, expected, "when the provider {behavior}");

        let runs = captures(world, "titles.jsonl");
        assert_eq!(runs.len(), earlier + 1, "one provider run per request");
        assert_eq!(runs[earlier]["cwd"], json!(dir));
        let sent = runs[earlier]["prompt"].as_str().expect("title prompt");
        assert!(sent.ends_with(&format!("1. {prompt}\n2. Then split it")));
    }
}

/// Request a title and describe the outcome in the feature's words.
async fn infer_title(
    world: &mut DaemonWorld,
    harness: LocalChatHarnessKind,
    prompts: &[&str],
    dir: &Path,
) -> String {
    let input = serde_json::from_value(json!({
        "harness": harness, "initial_prompts": prompts, "working_dir": dir
    }))
    .expect("title input");
    let request = LocalServerRequest::InferLocalChatSessionTitle { input };
    match world.local_api.client().rpc(request).await {
        Ok(LocalServerResult::InferredSessionTitle(inferred)) => {
            assert_eq!(inferred.sufficient_signal, inferred.title.is_some());
            let title = inferred
                .title
                .map_or_else(|| "no title".into(), |title| format!("title {title:?}"));
            format!("{title} with confidence {}", inferred.confidence)
        }
        Ok(_) => panic!("title inference returned another result"),
        Err(LocalApiError::Rpc { code, message }) => {
            assert_eq!(code, "internal_error");
            format!("error {message:?}")
        }
        Err(error) => panic!("{error}"),
    }
}

#[then(expr = "a {string} title request without a prompt fails before the provider starts")]
pub async fn title_needs_prompt(world: &mut DaemonWorld, harness: String) {
    let launches = captures(world, "launches.jsonl").len();
    let dir = world.local_chat.project("first").dir.clone();
    let outcome = infer_title(world, harness_kind(&harness), &[" "], &dir).await;
    assert_eq!(
        outcome,
        r#"error "Cannot infer a local chat title from empty prompts.""#
    );
    assert_eq!(captures(world, "launches.jsonl").len(), launches);
}

fn announced_titles(state: &LocalChatState, chat: &Chat) -> Vec<String> {
    state
        .events_of(chat)
        .filter_map(|event| match event {
            LocalChatEvent::Title(event) => Some(event.title.clone()),
            _ => None,
        })
        .collect()
}

#[then(expr = "the {string} project's chat is announced as {string}")]
pub async fn chat_is_named(world: &mut DaemonWorld, project: String, title: String) {
    let chat = world.local_chat.chat(&project).clone();
    observe_chats(world, "the chat's title", |state| {
        !announced_titles(state, &chat).is_empty()
    })
    .await;
    assert_eq!(announced_titles(&world.local_chat, &chat), [title]);
    let runs = captures(world, "titles.jsonl");
    assert_eq!(runs.len(), 1, "the chat was named by one provider run");
    assert_eq!(runs[0]["cwd"], json!(chat.project.dir));
}

#[then("the daemon reports the failed naming")]
pub async fn naming_failed(world: &mut DaemonWorld) {
    let deadline = Instant::now() + EVENT_LIMIT;
    while !world
        .daemon_log()
        .contains("headless title inference failed")
    {
        assert!(Instant::now() < deadline, "no failed naming was logged");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(captures(world, "titles.jsonl").len(), 1);
}

#[then(expr = "the {string} project's chat has no announced title")]
pub async fn chat_is_unnamed(world: &mut DaemonWorld, project: String) {
    // The naming has already failed, and a reply on the same connection
    // follows every event sent before it.
    let client = world.local_api.client();
    ok(client.rpc(LocalServerRequest::Health).await);
    let late_title = client.has_buffered_event(|event| match event {
        WsEventPayload::Chat(event) => match event.as_ref() {
            ChatRuntimeEvent::LocalChat(LocalChatEvent::Title(title)) => Some(title.title.clone()),
            _ => None,
        },
        _ => None,
    });
    assert!(!late_title, "a title was announced after naming failed");
    let state = &world.local_chat;
    assert!(announced_titles(state, state.chat(&project)).is_empty());
}

/// Run `vtb` in `project`, independently of the daemon's selected project.
async fn vtb_in(world: &mut DaemonWorld, project: &Project, args: &[&str]) -> String {
    let selected = world
        .env
        .insert("VTB_PROJECT_ID".into(), project.id.clone())
        .expect("a project is configured");
    world.run_vtb_ok(args, "vtb").await;
    world.env.insert("VTB_PROJECT_ID".into(), selected);
    world.last_stdout.trim().to_owned()
}

fn set_task(world: &mut DaemonWorld, name: &str, task: (String, String)) {
    let mut projects = world.local_chat.projects.iter_mut();
    let project = projects.find(|project| project.name == name);
    project.expect("known project").task = Some(task);
}

#[when(expr = "I create a task in the {string} project")]
pub async fn create_project_task(world: &mut DaemonWorld, name: String) {
    let project = world.local_chat.project(&name).clone();
    let title = format!("{name} task");
    let output = vtb_in(world, &project, &["add", &title]).await;
    let id = output
        .split_whitespace()
        .find(|word| uuid::Uuid::parse_str(word).is_ok())
        .unwrap_or_else(|| panic!("no task ID in {output:?}"))
        .to_owned();
    world.created_task_ids.push(id.clone());
    set_task(world, &name, (id, title));
}

#[when(expr = "I rename the {string} project's task")]
pub async fn rename_project_task(world: &mut DaemonWorld, name: String) {
    let project = world.local_chat.project(&name).clone();
    let (id, _) = project.task.clone().expect("the project has a task");
    let title = format!("{name} task renamed in the background");
    vtb_in(world, &project, &["update", &id, "--title", &title]).await;
    set_task(world, &name, (id, title));
}

#[then("each task event names the project that owns the task")]
pub async fn task_events_name_owner(world: &mut DaemonWorld) {
    for project in world.local_chat.projects.clone() {
        let (id, title) = project.task.expect("the project has a task");
        let owner = ok(world
            .local_api
            .client()
            .wait_for_event(
                &format!("task-changed-event with the current title of {id}"),
                EVENT_LIMIT,
                |event| {
                    let change = projected::<TaskChangedPayload>(event, "task-changed-event")?;
                    let current = change.task.is_some_and(|task| task.title == title);
                    (change.task_id == id && current).then_some(change.scope.project_id)
                },
            )
            .await);
        assert_eq!(owner, project.id, "owner of the {} task", project.name);
    }
}

#[then("each selected project lists only its own task under its current title")]
pub async fn task_lists_are_separate(world: &mut DaemonWorld) {
    for project in world.local_chat.projects.clone() {
        select_project(world, project.name.to_owned()).await;
        let LocalServerResult::Tasks(tasks) = rpc(world, LocalServerRequest::ListTasks).await
        else {
            panic!("no task list for the {} project", project.name);
        };
        let listed: Vec<_> = tasks
            .into_iter()
            .map(|task| (task.id.to_string(), task.title))
            .collect();
        assert_eq!(listed, [project.task.expect("the project has a task")]);
    }
}
