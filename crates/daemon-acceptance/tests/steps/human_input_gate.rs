//! Human input gates driven through the daemon's local API: drafts, gate
//! chats, rejected attempts and stopped runs.
//!
//! Requests go to the daemon. Run and answer state is read from Sacrum
//! directly, and conversations from what the provider mocks captured.

use std::time::{Duration, Instant};

use cucumber::{given, then, when};
use serde_json::{Map, Value, json};
use vertebrae_chat_runtime::events::LocalChatEvent;
use vertebrae_chat_runtime::gate::{GateDraft, LocalChatGateBinding};
use vertebrae_chat_runtime::{ChatRuntimeEvent, CreateLocalChatSessionInput, LocalChatHarnessKind};
use vertebrae_core::{StepExecution, TaskRun, TaskRunStatus};
use vertebrae_daemon::local_server::{
    LocalServerRequest, LocalServerResult, StopRunTargetDto, WsEventPayload, WsTopic,
};
use vertebrae_sacrum_realtime::types::StepExecutionChangedPayload;

use crate::DaemonWorld;
use crate::steps::hierarchy::create_task;
use crate::steps::local_api::{connect, daemon_with_local_api, subscribe_realtime};
use crate::steps::sessions::{claude_launches, codex_requests, flag_value};
use crate::support::local_api::{LocalApiError, projected};

const LIMIT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(100);

const ARTIFACT: &str = "approval";
const REPORT_STEP: &str = "report";
const TASK_TITLE: &str = "Ship the parser";
const RENDERED_QUESTION: &str = "Approve Ship the parser?";
const OUTDATED: &str = "outdated-gate-detail";
const OPENING_TURN: &str =
    "<vertebrae-hidden-turn>\nOpen the gate's question now.\n</vertebrae-hidden-turn>";
const EVALUATION: &str = "<vertebrae-hidden-turn>\n[Vertebrae evaluation]";
const NOT_WAITING: &str = "not waiting for human input";

#[derive(Default)]
pub struct GateState {
    run: Option<GateRun>,
    chat: Option<GateChat>,
    /// The draft returned by the latest accepted write.
    draft: Option<GateDraft>,
}

/// The run under test and the execution now waiting at its gate.
#[derive(Clone)]
struct GateRun {
    run_id: String,
    step_id: String,
    execution_id: String,
    earlier_execution_id: Option<String>,
}

#[derive(Clone)]
struct GateChat {
    harness: LocalChatHarnessKind,
    chat_session_id: String,
    backend_session_id: String,
    /// The provider's conversation, as the daemon reported it.
    conversation: String,
}

/// A conversation the provider was asked to start.
#[derive(Debug)]
struct Started {
    conversation: String,
    instructions: String,
}

impl GateState {
    fn run(&self) -> GateRun {
        self.run.clone().expect("a run waits at a gate")
    }

    fn chat(&self) -> GateChat {
        self.chat.clone().expect("a gate chat was opened")
    }
}

fn answers(text: &str) -> Map<String, Value> {
    serde_json::from_str(text).expect("answers are a JSON object")
}

async fn request(
    world: &mut DaemonWorld,
    request: LocalServerRequest,
) -> Result<LocalServerResult, LocalApiError> {
    world.local_api.client().rpc(request).await
}

async fn accepted(world: &mut DaemonWorld, message: LocalServerRequest) -> LocalServerResult {
    request(world, message)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
}

/// The reason the daemon refused `message`.
async fn refused(world: &mut DaemonWorld, message: LocalServerRequest) -> String {
    match request(world, message).await {
        Err(LocalApiError::Rpc { message, .. }) => message,
        Err(error) => panic!("expected a refusal: {error}"),
        Ok(_) => panic!("the daemon accepted a request it must refuse"),
    }
}

async fn assert_refused(world: &mut DaemonWorld, message: LocalServerRequest, reason: &str) {
    let refusal = refused(world, message).await;
    assert!(refusal.contains(reason), "{reason:?} not in {refusal:?}");
}

fn set_draft(execution_id: &str, values: &str) -> LocalServerRequest {
    LocalServerRequest::SetHumanInputDraft {
        execution_id: execution_id.to_string(),
        values: answers(values),
    }
}

fn submit_draft(execution_id: &str) -> LocalServerRequest {
    LocalServerRequest::SubmitHumanInputDraft {
        execution_id: execution_id.to_string(),
    }
}

// ===== Sacrum state, read without the daemon =====

async fn sacrum_run(world: &DaemonWorld) -> TaskRun {
    let run_id = world.human_gate.run().run_id;
    (*world.graphql())
        .task_run(crate::id(&run_id))
        .await
        .expect("read the TaskRun")
        .expect("the TaskRun exists")
}

async fn sacrum_execution(world: &DaemonWorld, execution_id: &str) -> StepExecution {
    (*world.graphql())
        .get_execution(crate::id(execution_id))
        .await
        .expect("read the gate execution")
        .expect("the gate execution exists")
}

async fn assert_stored_answers(world: &DaemonWorld, expected: &str) {
    let execution = sacrum_execution(world, &world.human_gate.run().execution_id).await;
    let draft = execution.draft.expect("a draftable gate stores a draft");
    assert_eq!(draft.values, answers(expected));
}

async fn wait_for_status(world: &DaemonWorld, expected: TaskRunStatus) {
    let deadline = Instant::now() + LIMIT;
    loop {
        let run = sacrum_run(world).await;
        if run.status == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the run did not become {expected:?} within {LIMIT:?}: {run:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Wait until the task's only run waits at an execution other than `earlier`.
async fn wait_at_gate(world: &DaemonWorld, earlier: Option<&str>) -> TaskRun {
    let task_id = world.task_id.clone().expect("task created");
    let deadline = Instant::now() + LIMIT;
    loop {
        let runs = (*world.graphql())
            .task_runs(crate::id(&task_id))
            .await
            .expect("read the task's runs");
        assert!(runs.len() <= 1, "the task started another run: {runs:?}");
        if let Some(run) = runs.first()
            && run.status == TaskRunStatus::Waiting
            && let Some(execution) = run.latest_step_execution_id
            && earlier != Some(execution.to_string().as_str())
        {
            return run.clone();
        }
        assert!(
            Instant::now() < deadline,
            "the run did not wait at the gate within {LIMIT:?}: {runs:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

// ===== What the provider received =====

fn started_conversations(world: &DaemonWorld, harness: LocalChatHarnessKind) -> Vec<Started> {
    match harness {
        LocalChatHarnessKind::Claude => claude_launches(world)
            .iter()
            .filter_map(|argv| {
                Some(Started {
                    conversation: flag_value(argv, "--session-id")?,
                    instructions: flag_value(argv, "--append-system-prompt").unwrap_or_default(),
                })
            })
            .collect(),
        // The mock numbers the threads it creates.
        LocalChatHarnessKind::Codex => codex_requests(world, "thread/start")
            .iter()
            .enumerate()
            .map(|(index, request)| Started {
                conversation: format!("mock-codex-thread-{}", index + 1),
                instructions: request["params"]["developerInstructions"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            })
            .collect(),
        LocalChatHarnessKind::Acp => panic!("gate scenarios use claude or codex"),
    }
}

/// Every turn sent to the provider, oldest first.
fn received_turns(world: &DaemonWorld, harness: LocalChatHarnessKind) -> Vec<String> {
    match harness {
        LocalChatHarnessKind::Claude => {
            std::fs::read_to_string(world.capture_dir.join("stdin_turns.jsonl"))
                .expect("read captured Claude turns")
                .lines()
                .map(|line| serde_json::from_str(line).expect("captured turn parses"))
                .collect()
        }
        LocalChatHarnessKind::Codex => codex_requests(world, "turn/start")
            .iter()
            .map(|request| {
                request["params"]["input"][0]["text"]
                    .as_str()
                    .expect("a turn has text")
                    .to_string()
            })
            .collect(),
        LocalChatHarnessKind::Acp => panic!("gate scenarios use claude or codex"),
    }
}

// ===== Gate chats =====

/// The gate as a client knows it. Only the IDs are right: the daemon must
/// take everything else from the waiting execution.
fn outdated_binding(world: &DaemonWorld, execution_id: &str) -> LocalChatGateBinding {
    let run = world.human_gate.run();
    LocalChatGateBinding {
        project_id: world.project_id.clone(),
        task_run_id: run.run_id,
        step_id: Some(crate::id(&run.step_id)),
        step_name: OUTDATED.to_string(),
        execution_id: execution_id.to_string(),
        artifact: OUTDATED.to_string(),
        role: Some(OUTDATED.to_string()),
        question: Some(OUTDATED.to_string()),
        output_schema: Some(json!({ "description": OUTDATED })),
        revision: None,
        draftable: None,
        draft: None,
    }
}

fn chat_input(
    harness: LocalChatHarnessKind,
    chat_session_id: &str,
    prompt: &str,
    gate: LocalChatGateBinding,
) -> CreateLocalChatSessionInput {
    CreateLocalChatSessionInput {
        discussion: false,
        harness,
        backend_session_id: format!("local-{}", uuid::Uuid::new_v4()),
        chat_session_id: chat_session_id.to_string(),
        project_id: gate.project_id.clone(),
        recording_worktree: None,
        recording_branch: None,
        working_dir: Some("/app".to_string()),
        initial_prompt: Some(prompt.to_string()),
        provider_resume_id: None,
        model_id: None,
        reasoning_effort: None,
        speed_tier: None,
        permission_mode: None,
        personality: None,
        provider_id: None,
        gate: Some(gate),
        review: None,
        edit: false,
    }
}

fn create(input: CreateLocalChatSessionInput) -> LocalServerRequest {
    LocalServerRequest::CreateLocalChatSession {
        input: Box::new(input),
    }
}

fn chat_event(event: &WsEventPayload, backend_session_id: &str) -> Option<LocalChatEvent> {
    let WsEventPayload::Chat(event) = event else {
        return None;
    };
    match event.as_ref() {
        ChatRuntimeEvent::LocalChat(event) if event.session_id() == backend_session_id => {
            Some(event.clone())
        }
        _ => None,
    }
}

async fn wait_for_turn_end(world: &mut DaemonWorld, backend_session_id: &str) {
    let failed = world
        .local_api
        .client()
        .wait_for_event(
            &format!("end of a turn in {backend_session_id}"),
            LIMIT,
            |event| match chat_event(event, backend_session_id)? {
                LocalChatEvent::End(end) => Some(end.is_error),
                LocalChatEvent::Error(_) => Some(true),
                _ => None,
            },
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(!failed, "the provider turn failed");
}

/// Start `input`'s session, let its first turn finish, and return the
/// provider conversation the daemon reported for it.
async fn start_chat(world: &mut DaemonWorld, input: CreateLocalChatSessionInput) -> String {
    let backend_session_id = input.backend_session_id.clone();
    accepted(world, create(input)).await;
    let conversation = world
        .local_api
        .client()
        .wait_for_event(
            &format!("provider conversation of {backend_session_id}"),
            LIMIT,
            |event| match chat_event(event, &backend_session_id)? {
                LocalChatEvent::Init(init) => init.provider_resume_id,
                _ => None,
            },
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    wait_for_turn_end(world, &backend_session_id).await;
    conversation
}

fn rebind(world: &DaemonWorld, execution_id: &str) -> LocalServerRequest {
    LocalServerRequest::RefreshLocalChatSessionGate {
        backend_session_id: world.human_gate.chat().backend_session_id,
        gate: Box::new(outdated_binding(world, execution_id)),
    }
}

/// Neither the open chat nor a new one can bind `execution_id`.
async fn assert_no_chat(world: &mut DaemonWorld, execution_id: &str, reason: &str) {
    let open = rebind(world, execution_id);
    assert_refused(world, open, reason).await;
    let chat = chat_input(
        world.human_gate.chat().harness,
        &uuid::Uuid::new_v4().to_string(),
        OPENING_TURN,
        outdated_binding(world, execution_id),
    );
    assert_refused(world, create(chat), reason).await;
}

async fn assert_no_answers(world: &mut DaemonWorld, execution_id: &str) {
    let before = sacrum_execution(world, execution_id).await.draft;
    let late = set_draft(execution_id, r#"{"reason": "Too late."}"#);
    assert_refused(world, late, NOT_WAITING).await;
    assert_refused(world, submit_draft(execution_id), NOT_WAITING).await;
    let after = sacrum_execution(world, execution_id).await.draft;
    assert_eq!(after, before, "a refused write changed the answers");
}

// ===== Given =====

#[given("a daemon that can host gate chats")]
pub async fn daemon_with_gate_chats(world: &mut DaemonWorld) {
    // A scripted turn makes mock-claude echo the conversation it was launched
    // with, as Claude does.
    std::fs::create_dir_all(&world.capture_dir).expect("create capture directory");
    let turn = world.capture_dir.join("gate-chat-turn.jsonl");
    let result = json!({
        "type": "result", "subtype": "success", "is_error": false, "session_id": "launch",
        "result": "done", "num_turns": 1, "duration_ms": 1, "total_cost_usd": 0.0
    });
    std::fs::write(&turn, format!("{result}\n")).expect("write scripted turn");
    for (key, path) in [
        ("MOCK_STDIN_TURN_FIXTURE_FILE", &turn),
        // The daemon requires the permission tool to exist; the mock provider
        // never runs it.
        ("VTB_GATE_PATH", &world.vtb_binary),
    ] {
        world.env.insert(key.into(), path.display().to_string());
    }

    daemon_with_local_api(world).await;
    connect(world).await;
    subscribe_realtime(world).await;
    world
        .local_api
        .client()
        .subscribe(WsTopic::Chat)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}

#[given(regex = r"^a run waiting at a (reviewed )?(draftable|whole-artifact) gate$")]
pub async fn run_waiting_at_gate(world: &mut DaemonWorld, reviewed: String, kind: String) {
    let mut schema = json!({
        "type": "object",
        "required": ["approved", "reason"],
        "properties": {
            "approved": {"type": "boolean", "description": "Should it ship?"},
            "reason": {"type": "string", "description": "Why?"}
        }
    });
    if kind == "whole-artifact" {
        // Sacrum does not draft nested objects.
        schema["properties"]["details"] = json!({"type": "object"});
    }

    let workflow_id = world.create_workflow("gate", &[]).await;
    let gate = world
        .add_step_ok(
            &workflow_id,
            "approve",
            &[
                "--step-type",
                "human_input",
                "--order",
                "0",
                "--harness",
                "claude",
                "--question",
                "Approve {{ task.title }}?",
                "--artifact",
                ARTIFACT,
                "--output-schema",
                &schema.to_string(),
            ],
        )
        .await;
    let done = control_step(world, &workflow_id, "done", "finish", "2").await;
    if reviewed.is_empty() {
        world
            .update_step_ok(&gate, &["--transition-to", &done])
            .await;
    } else {
        add_review(world, &workflow_id, &gate, &done).await;
    }

    start_run_at(world, &workflow_id, gate).await;
}

/// gate -> report -> done, where report's prompt quotes the gate's answer.
#[given("a run waiting at a gate whose answer the next step reads")]
pub async fn run_waiting_before_reader(world: &mut DaemonWorld) {
    let schema = json!({
        "type": "object",
        "required": ["summary"],
        "properties": {
            "summary": {"type": "string", "minLength": 1, "description": "What is the result?"}
        }
    });

    let workflow_id = world.create_workflow("gate-answer", &[]).await;
    let gate = world
        .add_step_ok(
            &workflow_id,
            "confirm",
            &[
                "--step-type",
                "human_input",
                "--order",
                "0",
                "--harness",
                "claude",
                "--artifact",
                ARTIFACT,
                "--output-schema",
                &schema.to_string(),
            ],
        )
        .await;
    let report = world
        .add_step_ok(
            &workflow_id,
            REPORT_STEP,
            &[
                "--order",
                "1",
                "--harness",
                "claude",
                "--model",
                "claude-sonnet-4-6",
                "--prompt",
                "Operator answer: {{ execution.previous_output.summary }}\nReport it.",
            ],
        )
        .await;
    let done = control_step(world, &workflow_id, "done", "finish", "2").await;

    world
        .update_step_ok(&gate, &["--transition-to", &report])
        .await;
    world
        .update_step_ok(&report, &["--transition-to", &done])
        .await;

    start_run_at(world, &workflow_id, gate).await;
}

/// Run a new task through the workflow and wait until it parks at `gate`.
async fn start_run_at(world: &mut DaemonWorld, workflow_id: &str, gate: String) {
    let task_id = create_task(world, TASK_TITLE, None).await;
    world.task_id = Some(task_id.clone());
    world.assign_workflow(&task_id, workflow_id).await;
    world
        .run_vtb_ok(&["start-taskrun", &task_id], "start-taskrun")
        .await;
    let run = wait_at_gate(world, None).await;
    world.human_gate.run = Some(GateRun {
        run_id: run.id.to_string(),
        step_id: gate,
        execution_id: waiting_execution(&run),
        earlier_execution_id: None,
    });
}

fn waiting_execution(run: &TaskRun) -> String {
    run.latest_step_execution_id
        .expect("a waiting run names its execution")
        .to_string()
}

async fn control_step(
    world: &mut DaemonWorld,
    workflow_id: &str,
    name: &str,
    step_type: &str,
    order: &str,
) -> String {
    let args = [
        "--step-type",
        step_type,
        "--order",
        order,
        "--harness",
        "claude",
    ];
    world.add_step_ok(workflow_id, name, &args).await
}

/// Route a rejected answer back to `gate`, and any other to `done`.
async fn add_review(world: &mut DaemonWorld, workflow_id: &str, gate: &str, done: &str) {
    let review = control_step(world, workflow_id, "review", "route", "1").await;
    let to_step = |id: &str| json!({"type": "intra_workflow", "step_id": id});
    let config = json!({
        "version": 1,
        "match_policy": "exactly_one",
        "rules": [{
            "id": "rejected",
            "when": {"ref": "previous_output.approved", "op": "eq", "value": false},
            "transition": to_step(gate),
            "handoff": {"reasons": "{{ previous_output.reason }}"}
        }],
        "default": {"transition": to_step(done), "handoff": {}}
    });
    world
        .update_step_ok(gate, &["--transition-to", &review])
        .await;
    world
        .update_step_ok(&review, &["--transition-to", gate, "--transition-to", done])
        .await;
    world
        .update_step_ok(&review, &["--route-config", &config.to_string()])
        .await;
}

// ===== When =====

#[when(expr = "I record the gate answers {string}")]
pub async fn record_answers(world: &mut DaemonWorld, values: String) {
    let execution_id = world.human_gate.run().execution_id;
    let LocalServerResult::GateDraft(draft) =
        accepted(world, set_draft(&execution_id, &values)).await
    else {
        panic!("setting a draft did not return it");
    };
    assert_eq!(draft.execution_id, execution_id);
    world.human_gate.draft = Some(draft);
}

#[when("I submit the gate's draft")]
pub async fn submit(world: &mut DaemonWorld) {
    let execution_id = world.human_gate.run().execution_id;
    accepted(world, submit_draft(&execution_id)).await;
}

/// Two clients resolve the gate concurrently. Sacrum must accept only one.
#[when("the gate's draft is submitted twice at once")]
pub async fn submit_twice(world: &mut DaemonWorld) {
    let execution_id = crate::id(&world.human_gate.run().execution_id);
    let sacrum = world.graphql();
    let (first, second) = tokio::join!(
        sacrum.submit_human_input_draft(execution_id),
        sacrum.submit_human_input_draft(execution_id),
    );

    let refusal = match (first, second) {
        (Ok(_), Err(refusal)) | (Err(refusal), Ok(_)) => refusal.to_string(),
        outcomes => panic!("expected one accepted submission: {outcomes:?}"),
    };
    assert!(refusal.contains(NOT_WAITING), "{refusal:?}");
}

/// Attach the artifact with the command a whole-artifact gate chat is given.
#[when(expr = "I attach the gate's artifact {string}")]
pub async fn attach_artifact(world: &mut DaemonWorld, body: String) {
    let execution_id = world.human_gate.run().execution_id;
    world
        .run_vtb_ok(
            &[
                "artifact",
                "add",
                &format!("{ARTIFACT}.json"),
                "--subject-type",
                "step_execution",
                "--subject-id",
                &execution_id,
                "--logical-name",
                ARTIFACT,
                "--body",
                &body,
            ],
            "attach the gate's artifact",
        )
        .await;
}

#[when(expr = "I open a {string} gate chat with outdated gate details")]
pub async fn open_chat(world: &mut DaemonWorld, harness: String) {
    let harness = match harness.as_str() {
        "claude" => LocalChatHarnessKind::Claude,
        "codex" => LocalChatHarnessKind::Codex,
        other => panic!("unknown harness {other:?}; use claude or codex"),
    };
    let binding = outdated_binding(world, &world.human_gate.run().execution_id);
    let chat_session_id = uuid::Uuid::new_v4().to_string();
    let input = chat_input(harness, &chat_session_id, OPENING_TURN, binding);
    let backend_session_id = input.backend_session_id.clone();
    let conversation = start_chat(world, input).await;
    world.human_gate.chat = Some(GateChat {
        harness,
        chat_session_id,
        backend_session_id,
        conversation,
    });
}

#[when("I end the gate chat's session")]
pub async fn end_chat(world: &mut DaemonWorld) {
    let backend_session_id = world.human_gate.chat().backend_session_id;
    accepted(
        world,
        LocalServerRequest::CloseLocalChatSession { backend_session_id },
    )
    .await;
}

#[when(expr = "I resume the gate chat with {string}")]
pub async fn resume_chat(world: &mut DaemonWorld, message: String) {
    let chat = world.human_gate.chat();
    let binding = outdated_binding(world, &world.human_gate.run().execution_id);
    let mut input = chat_input(chat.harness, &chat.chat_session_id, &message, binding);
    input.provider_resume_id = Some(chat.conversation.clone());
    let backend_session_id = input.backend_session_id.clone();
    let conversation = start_chat(world, input).await;
    assert_eq!(conversation, chat.conversation, "the chat changed identity");
    world.human_gate.chat = Some(GateChat {
        backend_session_id,
        ..chat
    });
}

#[when("I rebind the gate chat to the waiting attempt")]
pub async fn rebind_chat(world: &mut DaemonWorld) {
    let message = rebind(world, &world.human_gate.run().execution_id);
    let result = accepted(world, message).await;
    assert!(
        matches!(result, LocalServerResult::Bool(true)),
        "a new attempt must reach the conversation"
    );
    let backend_session_id = world.human_gate.chat().backend_session_id;
    wait_for_turn_end(world, &backend_session_id).await;
}

#[when("I stop the gate's run")]
pub async fn stop_run(world: &mut DaemonWorld) {
    let target = StopRunTargetDto::TaskRun(world.human_gate.run().run_id);
    accepted(world, LocalServerRequest::StopRun { target }).await;
}

// ===== Then: drafts and runs =====

#[then(expr = "the draft still needs {string}")]
pub async fn draft_needs(world: &mut DaemonWorld, field: String) {
    let draft = world.human_gate.draft.as_ref().expect("answers recorded");
    assert_eq!(draft.missing, [field]);
    assert!(!draft.complete);
}

#[then("the draft is complete")]
pub async fn draft_is_complete(world: &mut DaemonWorld) {
    let execution_id = world.human_gate.run().execution_id;
    let read = LocalServerRequest::GetHumanInputDraft { execution_id };
    let LocalServerResult::OptionalGateDraft(Some(draft)) = accepted(world, read).await else {
        panic!("a draftable gate returned no draft");
    };
    assert_eq!(Some(&draft), world.human_gate.draft.as_ref());
    assert!(draft.complete && draft.missing.is_empty() && draft.invalid.is_empty());
}

#[then("the gate reports no draft")]
pub async fn gate_has_no_draft(world: &mut DaemonWorld) {
    let execution_id = world.human_gate.run().execution_id;
    let read = LocalServerRequest::GetHumanInputDraft { execution_id };
    assert!(matches!(
        accepted(world, read).await,
        LocalServerResult::OptionalGateDraft(None)
    ));
}

#[then(expr = "the recorded answers {string} are announced to subscribers")]
pub async fn answers_announced(world: &mut DaemonWorld, values: String) {
    let execution_id = world.human_gate.run().execution_id;
    let project_id = world.project_id.clone().expect("project configured");
    let values = answers(&values);
    world
        .local_api
        .client()
        .wait_for_event(&format!("draft change of {execution_id}"), LIMIT, |event| {
            projected::<StepExecutionChangedPayload>(event, "step-execution-changed-event")
                .filter(|change| {
                    change.scope.project_id == project_id && change.execution_id == execution_id
                })
                .and_then(|change| change.execution?.draft)
                .filter(|draft| draft.values == values)
        })
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}

#[then(expr = "submitting the draft is rejected for its missing {string}")]
pub async fn submission_rejected(world: &mut DaemonWorld, field: String) {
    let message = submit_draft(&world.human_gate.run().execution_id);
    assert_refused(world, message, &format!("missing required fields: {field}")).await;
}

#[then(expr = "recording the gate answers {string} is rejected for {string}")]
pub async fn answers_rejected(world: &mut DaemonWorld, values: String, field: String) {
    let message = set_draft(&world.human_gate.run().execution_id, &values);
    assert_refused(world, message, &field).await;
}

#[then(expr = "Sacrum still waits at the gate with the answers {string}")]
pub async fn sacrum_waits_with_answers(world: &mut DaemonWorld, values: String) {
    let run = sacrum_run(world).await;
    assert_eq!(run.status, TaskRunStatus::Waiting);
    assert_eq!(
        waiting_execution(&run),
        world.human_gate.run().execution_id,
        "the run moved to another execution"
    );
    assert_stored_answers(world, &values).await;
}

#[then(expr = "the run completes with the gate answered {string}")]
pub async fn run_completes(world: &mut DaemonWorld, values: String) {
    wait_for_status(world, TaskRunStatus::Completed).await;
    let execution = sacrum_execution(world, &world.human_gate.run().execution_id).await;
    let output = execution.output.expect("an answered gate has an output");
    assert_eq!(answers(&output), answers(&values));
}

#[then("the next step was asked once, with the recorded summary")]
pub async fn next_step_got_answer(world: &mut DaemonWorld) {
    let draft = world.human_gate.draft.as_ref().expect("answers recorded");
    let summary = draft.values["summary"].as_str().expect("summary is text");
    let expected = format!("Operator answer: {summary}\nReport it.");

    let task_id = world.task_id.clone().expect("task created");
    let rendered: Vec<_> = (*world.graphql())
        .list_executions_for_task(crate::id(&task_id))
        .await
        .expect("read the task's executions")
        .into_iter()
        .filter(|execution| execution.step_name == REPORT_STEP)
        .map(|execution| execution.prompt().map(str::to_owned))
        .collect();
    assert_eq!(rendered, [Some(expected.clone())]);

    assert_eq!(
        received_turns(world, LocalChatHarnessKind::Claude),
        [expected]
    );
}

#[then(expr = "the run is stopped at the gate with the answers {string}")]
pub async fn run_is_stopped(world: &mut DaemonWorld, values: String) {
    wait_for_status(world, TaskRunStatus::Stopped).await;
    let execution = sacrum_execution(world, &world.human_gate.run().execution_id).await;
    assert_eq!(execution.output, None, "a stopped gate was answered");
    assert_stored_answers(world, &values).await;
}

#[then(expr = "the run returns to the gate for attempt {int}")]
pub async fn run_returns(world: &mut DaemonWorld, attempt: usize) {
    let earlier = world.human_gate.run();
    let run = wait_at_gate(world, Some(&earlier.execution_id)).await;
    assert_eq!(run.id.to_string(), earlier.run_id);
    let attempts = (*world.graphql())
        .list_executions_for_task(run.task_id)
        .await
        .expect("read the task's executions")
        .into_iter()
        .filter(|execution| {
            execution
                .step_id
                .is_some_and(|step| step.to_string() == earlier.step_id)
        })
        .count();
    assert_eq!(attempts, attempt);
    world.human_gate.run = Some(GateRun {
        execution_id: waiting_execution(&run),
        earlier_execution_id: Some(earlier.execution_id.clone()),
        ..earlier
    });
}

#[then("the gate no longer accepts answers")]
pub async fn gate_accepts_no_answers(world: &mut DaemonWorld) {
    let execution_id = world.human_gate.run().execution_id;
    assert_no_answers(world, &execution_id).await;
}

#[then("the gate accepts no chat")]
pub async fn gate_accepts_no_chat(world: &mut DaemonWorld) {
    let execution_id = world.human_gate.run().execution_id;
    assert_no_chat(world, &execution_id, "no longer waiting").await;
}

#[then("the earlier attempt accepts no answers, submission or chat")]
pub async fn earlier_attempt_is_stale(world: &mut DaemonWorld) {
    let earlier = world
        .human_gate
        .run()
        .earlier_execution_id
        .expect("the gate has an earlier attempt");
    assert_no_answers(world, &earlier).await;
    assert_no_chat(world, &earlier, "does not match").await;
}

// ===== Then: conversations =====

#[then("no provider conversation was started")]
pub async fn no_conversation(world: &mut DaemonWorld) {
    // The mocks log every launch, so without a chat neither log exists.
    for capture in ["stdin_turns.jsonl", "codex_requests.jsonl"] {
        assert!(
            !world.capture_dir.join(capture).exists(),
            "a provider conversation wrote {capture}"
        );
    }
}

#[then(
    regex = r"^the provider started (\d+) conversations? with the (draft|artifact) protocol of the waiting gate$"
)]
pub async fn started_with_protocol(world: &mut DaemonWorld, expected: usize, protocol: String) {
    let run = world.human_gate.run();
    let chat = world.human_gate.chat();
    let started = started_conversations(world, chat.harness);
    assert_eq!(started.len(), expected, "{started:#?}");
    let latest = started.last().expect("a conversation was started");
    assert_eq!(latest.conversation, chat.conversation);
    assert!(
        started[..expected - 1]
            .iter()
            .all(|earlier| earlier.conversation != latest.conversation),
        "a new chat reused a conversation: {started:#?}"
    );

    let set = format!("vtb gate set {}", run.execution_id);
    let attach = attach_command(&run.execution_id);
    let (offered, withheld) = match protocol.as_str() {
        "draft" => (set, attach),
        _ => (attach, set),
    };
    let instructions = &latest.instructions;
    for needle in [
        "# Human input gate",
        &format!("TaskRun {} is paused at step \"approve\"", run.run_id),
        RENDERED_QUESTION,
        "- approved (required, boolean): Should it ship?",
        "- reason (required, string): Why?",
        &offered,
    ] {
        assert!(
            instructions.contains(needle),
            "{needle:?} not in:\n{instructions}"
        );
    }
    for needle in [OUTDATED, &withheld] {
        assert!(
            !instructions.contains(needle),
            "{needle:?} in:\n{instructions}"
        );
    }
}

fn attach_command(execution_id: &str) -> String {
    format!(
        "vtb artifact add {ARTIFACT}.json --subject-type step_execution --subject-id {execution_id} --logical-name {ARTIFACT} --body '<JSON>'"
    )
}

#[then("the provider received only the opening turn")]
pub async fn only_opening_turn(world: &mut DaemonWorld) {
    let harness = world.human_gate.chat().harness;
    assert_eq!(received_turns(world, harness), [OPENING_TURN]);
}

#[then("the ended session accepts no message")]
pub async fn ended_session_is_closed(world: &mut DaemonWorld) {
    let harness = world.human_gate.chat().harness;
    let turns = received_turns(world, harness);
    let message = LocalServerRequest::SendLocalChatMessage {
        backend_session_id: world.human_gate.chat().backend_session_id,
        content: "Are you there?".to_string(),
        settings: None,
    };
    refused(world, message).await;
    assert_eq!(received_turns(world, harness), turns);
}

#[then(expr = "the provider continued the same conversation with {string}")]
pub async fn conversation_continued(world: &mut DaemonWorld, message: String) {
    let chat = world.human_gate.chat();
    assert_eq!(started_conversations(world, chat.harness).len(), 1);
    let resumed: Vec<_> = if chat.harness == LocalChatHarnessKind::Codex {
        codex_requests(world, "thread/resume")
            .iter()
            .map(|request| request["params"]["threadId"].as_str().map(str::to_owned))
            .collect()
    } else {
        claude_launches(world)
            .iter()
            .skip(1)
            .map(|argv| flag_value(argv, "--resume"))
            .collect()
    };
    assert_eq!(resumed, [Some(chat.conversation)]);
    assert_eq!(
        received_turns(world, chat.harness),
        [OPENING_TURN.to_string(), message]
    );
}

#[then(expr = "the latest conversation starts from the answer {string} with {string} still needed")]
pub async fn starts_from_answers(world: &mut DaemonWorld, answer: String, missing: String) {
    let started = started_conversations(world, world.human_gate.chat().harness);
    let instructions = &started
        .last()
        .expect("a conversation was started")
        .instructions;
    for needle in [
        format!("- {answer}"),
        "already recorded; do not ask for them again".to_string(),
        format!("Still needed: {missing}"),
    ] {
        assert!(
            instructions.contains(&needle),
            "{needle:?} not in:\n{instructions}"
        );
    }
}

fn evaluations(world: &DaemonWorld) -> Vec<String> {
    received_turns(world, world.human_gate.chat().harness)
        .into_iter()
        .filter(|turn| turn.starts_with(EVALUATION))
        .collect()
}

#[then(
    regex = r#"^the same conversation received (\d+) evaluations? of attempt (\d+) with the reason "([^"]*)"$"#
)]
pub async fn received_evaluation(
    world: &mut DaemonWorld,
    expected: usize,
    attempt: usize,
    reason: String,
) {
    let run = world.human_gate.run();
    let chat = world.human_gate.chat();
    let started = started_conversations(world, chat.harness);
    assert_eq!(started.len(), 1, "a rejection started another conversation");
    assert_eq!(started[0].conversation, chat.conversation);

    let turns = evaluations(world);
    assert_eq!(turns.len(), expected, "{turns:#?}");
    assert_eq!(
        received_turns(world, chat.harness).len(),
        expected + 1,
        "only the opening turn and the evaluations are expected"
    );
    let earlier = run.earlier_execution_id.expect("an earlier attempt");
    for turn in &turns {
        for needle in [&format!("attempt {attempt}"), &reason, &run.execution_id] {
            assert!(turn.contains(needle), "{needle:?} not in:\n{turn}");
        }
        for stale in [earlier.as_str(), OUTDATED] {
            assert!(!turn.contains(stale), "{stale:?} in:\n{turn}");
        }
    }
}

#[then(expr = "the evaluation presents {string} as a previous answer")]
pub async fn evaluation_presents_answer(world: &mut DaemonWorld, answer: String) {
    let turns = evaluations(world);
    let turn = turns.last().expect("an evaluation was received");
    for needle in ["from the previous attempt", &format!("- {answer}")] {
        assert!(turn.contains(needle), "{needle:?} not in:\n{turn}");
    }
}

#[then("rebinding the gate chat again sends nothing")]
pub async fn rebinding_again_is_quiet(world: &mut DaemonWorld) {
    let harness = world.human_gate.chat().harness;
    let turns = received_turns(world, harness);
    let message = rebind(world, &world.human_gate.run().execution_id);
    let result = accepted(world, message).await;
    assert!(matches!(result, LocalServerResult::Bool(false)));
    assert_eq!(received_turns(world, harness), turns);
}
