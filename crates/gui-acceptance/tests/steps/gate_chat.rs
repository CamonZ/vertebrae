use std::time::Duration;

use cucumber::{given, then, when};
use serde_json::Value;

use crate::GuiWorld;

const APPROVAL_SCHEMA: &str = r#"{"type":"object","required":["approved","reason"],"properties":{"approved":{"type":"boolean"},"reason":{"type":"string"},"details":{"type":"object"}}}"#;
const DRAFTABLE_APPROVAL_SCHEMA: &str = r#"{"type":"object","required":["approved","reason"],"properties":{"approved":{"type":"boolean","description":"Should it ship?"},"reason":{"type":"string","description":"Why?"}}}"#;
const UI_STORAGE_KEY: &str = "vertebrae-ui-storage";
const GATE_PROTOCOL_HEADING: &str = "# Human input gate";
const LOCAL_CHAT_DEFAULTS_STORAGE_KEY: &str = "vertebrae.local-chat-provider-defaults.v2";
const USER_MESSAGES_JS: &str = r#"return [...document.querySelectorAll('[data-testid="chat-messages-scroll"] .evrow--user:not(.is-prompt):not(.is-system)')].map((row) => row.textContent ?? '');"#;

async fn add_step(world: &mut GuiWorld, workflow_id: &str, args: &[&str]) -> String {
    let mut command = vec!["step", "add", "--workflow", workflow_id];
    command.extend_from_slice(args);
    world.run_vtb_ok(&command, "vtb step add").await;
    let id = world
        .extract_step_id_from_output()
        .unwrap_or_else(|| panic!("no step ID in: {}", world.last_stdout));
    world.track_step(id.clone());
    id
}

async fn add_human_input_step(world: &mut GuiWorld, args: &[&str], workflow_name: &str) {
    let workflow_id = world.workflow_id_required(workflow_name);
    let mut command = vec!["--harness", "claude", "--step-type", "human_input"];
    command.extend_from_slice(args);
    add_step(world, &workflow_id, &command).await;
}

async fn update_step(world: &mut GuiWorld, step_id: &str, args: &[&str]) {
    let mut command = vec!["step", "update", step_id];
    command.extend_from_slice(args);
    world.run_vtb_ok(&command, "vtb step update").await;
}

async fn add_reviewed_gate(
    world: &mut GuiWorld,
    step_name: &str,
    question: &str,
    artifact: &str,
    workflow_name: &str,
    schema: &str,
) {
    let workflow_id = world.workflow_id_required(workflow_name);
    let done = add_step(
        world,
        &workflow_id,
        &["--harness", "claude", "--step-type", "finish", "done"],
    )
    .await;
    let gate = add_step(
        world,
        &workflow_id,
        &[
            "--harness",
            "claude",
            "--step-type",
            "human_input",
            step_name,
            "--question",
            question,
            "--artifact",
            artifact,
            "--output-schema",
            schema,
        ],
    )
    .await;
    let decide = add_step(
        world,
        &workflow_id,
        &[
            "--harness",
            "claude",
            "--step-type",
            "route",
            "decide",
            "--transition-to",
            &gate,
            "--transition-to",
            &done,
        ],
    )
    .await;

    update_step(world, &gate, &["--transition-to", &decide]).await;
    let route_config = serde_json::json!({
        "version": 1,
        "match_policy": "exactly_one",
        "rules": [{
            "id": "rejected",
            "when": { "ref": "previous_output.approved", "op": "eq", "value": false },
            "transition": { "type": "intra_workflow", "step_id": gate },
            "handoff": { "reasons": "{{ previous_output.reason }}" }
        }],
        "default": {
            "transition": { "type": "intra_workflow", "step_id": done },
            "handoff": {}
        }
    });
    update_step(
        world,
        &decide,
        &["--route-config", &route_config.to_string()],
    )
    .await;
}

#[given(
    expr = "I create a human_input step {string} with question {string} and artifact {string} in the workflow {string} via the CLI"
)]
async fn create_resolvable_human_input_step(
    world: &mut GuiWorld,
    step_name: String,
    question: String,
    artifact: String,
    workflow_name: String,
) {
    add_human_input_step(
        world,
        &[
            &step_name,
            "--question",
            &question,
            "--artifact",
            &artifact,
            "--output-schema",
            APPROVAL_SCHEMA,
        ],
        &workflow_name,
    )
    .await;
}

#[given(
    expr = "I create a draftable human_input step {string} with question {string} and artifact {string} in the workflow {string} via the CLI"
)]
async fn create_draftable_human_input_step(
    world: &mut GuiWorld,
    step_name: String,
    question: String,
    artifact: String,
    workflow_name: String,
) {
    add_human_input_step(
        world,
        &[
            &step_name,
            "--question",
            &question,
            "--artifact",
            &artifact,
            "--output-schema",
            DRAFTABLE_APPROVAL_SCHEMA,
        ],
        &workflow_name,
    )
    .await;
}

#[given(
    expr = "I create a human_input step {string} without an artifact in the workflow {string} via the CLI"
)]
async fn create_unresolvable_human_input_step(
    world: &mut GuiWorld,
    step_name: String,
    workflow_name: String,
) {
    add_human_input_step(
        world,
        &[&step_name, "--output-schema", APPROVAL_SCHEMA],
        &workflow_name,
    )
    .await;
}

#[given(
    expr = "I create a reviewed human_input step {string} with question {string} and artifact {string} in the workflow {string} via the CLI"
)]
async fn create_reviewed_human_input_step(
    world: &mut GuiWorld,
    step_name: String,
    question: String,
    artifact: String,
    workflow_name: String,
) {
    add_reviewed_gate(
        world,
        &step_name,
        &question,
        &artifact,
        &workflow_name,
        APPROVAL_SCHEMA,
    )
    .await;
}

#[given(
    expr = "I create a reviewed draftable human_input step {string} with question {string} and artifact {string} in the workflow {string} via the CLI"
)]
async fn create_reviewed_draftable_human_input_step(
    world: &mut GuiWorld,
    step_name: String,
    question: String,
    artifact: String,
    workflow_name: String,
) {
    add_reviewed_gate(
        world,
        &step_name,
        &question,
        &artifact,
        &workflow_name,
        DRAFTABLE_APPROVAL_SCHEMA,
    )
    .await;
}

#[when(expr = "I resolve the waiting gate's {string} artifact with {string} via the CLI")]
async fn resolve_waiting_gate(world: &mut GuiWorld, artifact: String, body: String) {
    let (_, execution_id) = waiting_gate_ids(world).await;
    let filename = format!("{artifact}.json");
    world
        .run_vtb_ok(
            &[
                "artifact",
                "add",
                &filename,
                "--subject-type",
                "step_execution",
                "--subject-id",
                &execution_id,
                "--logical-name",
                &artifact,
                "--body",
                &body,
            ],
            "vtb artifact add",
        )
        .await;
}

#[given(expr = "the default local chat provider is {string} on the {string} harness")]
async fn default_local_chat_provider(world: &mut GuiWorld, provider: String, harness: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    let stored = serde_json::json!({
        "defaultProvider": { "id": provider, "harness": harness },
        "providers": {},
    });
    client
        .execute(
            "window.localStorage.setItem(arguments[0], arguments[1]);",
            vec![
                LOCAL_CHAT_DEFAULTS_STORAGE_KEY.into(),
                stored.to_string().into(),
            ],
        )
        .await
        .expect("store default local chat provider");
}

pub async fn reset_default_local_chat_provider(world: &GuiWorld) {
    let Some(wd) = world.webdriver.as_ref() else {
        return;
    };
    let client = wd.lock().await;
    let _ = client
        .execute(
            "window.localStorage.removeItem(arguments[0]);",
            vec![LOCAL_CHAT_DEFAULTS_STORAGE_KEY.into()],
        )
        .await;
}

#[then(expr = "the human_input gate should offer Resolve within {int} seconds")]
async fn gate_offers_resolve(world: &mut GuiWorld, timeout: u64) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        "enabled Resolve on a waiting human_input gate",
        r#"
          const gate = document.querySelector('[data-testid="human-input-gate"]');
          const resolve = gate?.querySelector('[data-testid="human-input-gate-resolve"]');
          return !!gate?.dataset.runId && !!gate.dataset.executionId && !!resolve && !resolve.disabled;
        "#,
        vec![],
        Duration::from_secs(timeout),
    )
    .await;
    world
        .screenshot(&client, "after-assert-gate-resolvable")
        .await;
    drop(client);
    world.resolvable_gate_ids = Some(
        rendered_gate_ids(world)
            .await
            .expect("resolvable human_input gate rendered"),
    );
}

#[then("the original gate run should complete")]
async fn original_gate_run_completes(world: &mut GuiWorld) {
    let (run_id, _) = world.resolvable_gate_ids.clone().expect("original run id");
    let task_id = world.task_id.clone().expect("owning task");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        world
            .run_vtb_ok(&["--json", "show", &task_id], "vtb show")
            .await;
        let task: Value = serde_json::from_str(&world.last_stdout).expect("task JSON");
        let runs = task["run_history"].as_array().expect("run history");
        assert_eq!(runs.len(), 1, "project switch started another run");
        assert_eq!(runs[0]["id"], run_id);
        if runs[0]["status"] == "completed" {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "original run status: {}",
            runs[0]["status"]
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[then("the local chat should show no user messages")]
async fn local_chat_shows_no_user_messages(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    let rows = client
        .execute(USER_MESSAGES_JS, vec![])
        .await
        .expect("read local chat user messages");
    world.screenshot(&client, "assert-no-user-messages").await;
    assert_eq!(
        rows.as_array().map(Vec::len),
        Some(0),
        "expected no user messages in the gate chat, found {rows}"
    );
}

async fn wait_for_composer(
    world: &mut GuiWorld,
    desc: &str,
    js: &str,
    screenshot: &str,
    timeout: u64,
) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(&client, desc, js, vec![], Duration::from_secs(timeout)).await;
    world.screenshot(&client, screenshot).await;
}

#[then(expr = "the local chat composer should offer to resume its session within {int} seconds")]
async fn local_chat_composer_offers_resume(world: &mut GuiWorld, timeout: u64) {
    wait_for_composer(
        world,
        "local chat composer offering to resume its session",
        "return !!document.querySelector('[data-testid=\"local-chat-composer\"]')?.getAttribute('placeholder')?.includes('to resume');",
        "after-assert-composer-offers-resume",
        timeout,
    )
    .await;
}

#[then(expr = "the local chat should be ready for a message within {int} seconds")]
async fn local_chat_ready_for_message(world: &mut GuiWorld, timeout: u64) {
    wait_for_composer(
        world,
        "idle local chat composer",
        "return document.querySelector('[data-testid=\"local-chat-composer\"]')?.getAttribute('placeholder') === 'Type a message...';",
        "after-assert-chat-ready",
        timeout,
    )
    .await;
}

async fn waiting_gate_ids(world: &mut GuiWorld) -> (String, String) {
    if let Some(ids) = rendered_gate_ids(world).await {
        return ids;
    }
    let (run_id, _) = world
        .resolvable_gate_ids
        .clone()
        .expect("no human_input gate rendered or recorded");
    let task_id = world.task_id.clone().expect("gate task id");
    world
        .run_vtb_ok(&["--json", "show", &task_id], "vtb show")
        .await;
    let task: Value = serde_json::from_str(&world.last_stdout).expect("vtb show JSON");
    let execution_id = task["run_history"]
        .as_array()
        .and_then(|runs| runs.iter().find(|run| run["id"] == run_id.as_str()))
        .and_then(|run| run["latest_step_execution_id"].as_str())
        .unwrap_or_else(|| panic!("run {run_id} has no current step execution: {task}"))
        .to_string();
    (run_id, execution_id)
}

async fn rendered_gate_ids(world: &GuiWorld) -> Option<(String, String)> {
    let wd = world.wd();
    let client = wd.lock().await;
    let ids = client
        .execute(
            "const gate = document.querySelector('[data-testid=\"human-input-gate\"]'); return gate ? [gate.dataset.runId ?? '', gate.dataset.executionId ?? ''] : null;",
            vec![],
        )
        .await
        .expect("read human_input gate IDs");
    let [run, execution] = ids
        .as_array()
        .map(|ids| [ids[0].as_str(), ids[1].as_str()])?;
    let (run, execution) = (run.unwrap_or_default(), execution.unwrap_or_default());
    assert!(
        !run.is_empty() && !execution.is_empty(),
        "gate IDs missing: {ids}"
    );
    Some((run.to_string(), execution.to_string()))
}

fn capture_lines(file: &str) -> Vec<Value> {
    let path = std::path::Path::new(gui_acceptance::HARNESS_CAPTURE_DIR).join(file);
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn gate_session_instructions(harness: &str) -> Vec<String> {
    let instructions: Vec<String> = match harness {
        "claude" => capture_lines("invocations.jsonl")
            .iter()
            .filter_map(|argv| {
                let argv = argv.as_array()?;
                let flag = argv
                    .iter()
                    .position(|arg| arg == "--append-system-prompt")?;
                argv.get(flag + 1)?.as_str().map(ToOwned::to_owned)
            })
            .collect(),
        "codex" => capture_lines("codex_requests.jsonl")
            .iter()
            .filter(|request| request["method"] == "thread/start")
            .filter_map(|request| {
                request
                    .pointer("/params/developerInstructions")?
                    .as_str()
                    .map(ToOwned::to_owned)
            })
            .collect(),
        other => panic!("unknown harness {other:?}; use claude or codex"),
    };
    instructions
        .into_iter()
        .filter(|i| i.contains(GATE_PROTOCOL_HEADING))
        .collect()
}

async fn wait_for_exact_count<F: Fn() -> Vec<String>>(
    label: &str,
    timeout: Duration,
    expected: usize,
    fetch: F,
) -> Vec<String> {
    let ok = gui_acceptance::wait_until(label, timeout, || async {
        Ok::<_, String>(fetch().len() >= expected)
    })
    .await;
    let items = fetch();
    assert!(
        ok.is_ok() && items.len() == expected,
        "expected {expected} {label}, found {}: {items:#?}",
        items.len()
    );
    items
}

#[then(
    expr = "the {string} harness should have started {int} gate chat(s) asking {string} with artifact {string}"
)]
async fn harness_started_gate_chats(
    world: &mut GuiWorld,
    harness: String,
    expected: usize,
    question: String,
    artifact: String,
) {
    let (task_run_id, execution_id) = world
        .resolvable_gate_ids
        .as_ref()
        .expect("the gate's Resolve action was checked before opening the chat");
    let sessions = wait_for_exact_count(
        &format!("{harness} gate chat session(s)"),
        Duration::from_secs(10),
        expected,
        || gate_session_instructions(&harness),
    )
    .await;
    let submit = format!(
        "vtb artifact add {artifact}.json --subject-type step_execution --subject-id {execution_id} --logical-name {artifact} --body '<JSON>'"
    );
    for instructions in &sessions {
        for needle in [
            format!("TaskRun {task_run_id} is paused at step"),
            question.clone(),
            r#""required": ["#.to_string(),
            submit.clone(),
            "[Vertebrae evaluation]".to_string(),
        ] {
            assert!(
                instructions.contains(&needle),
                "{harness} gate instructions lack {needle:?}:\n{instructions}"
            );
        }
        assert!(
            !instructions.contains("vtb gate "),
            "a whole-artifact gate offers draft commands:\n{instructions}"
        );
    }
}

#[then("the Codex gate chat should open with a hidden turn")]
async fn codex_gate_chat_opens_with_hidden_turn(_world: &mut GuiWorld) {
    let opened = gui_acceptance::wait_until(
        "hidden Codex kickoff turn",
        Duration::from_secs(10),
        || async {
            Ok::<_, String>(
                capture_lines("codex_requests.jsonl")
                    .iter()
                    .filter(|r| r["method"] == "turn/start")
                    .filter_map(|r| r.pointer("/params/input/0/text")?.as_str())
                    .any(|text| text.starts_with("<vertebrae-hidden-turn>")),
            )
        },
    )
    .await;
    assert!(
        opened.is_ok(),
        "no hidden kickoff turn reached Codex: {:#?}",
        capture_lines("codex_requests.jsonl")
    );
}

fn claude_hidden_turns(marker: &str) -> Vec<String> {
    let prefix = format!("<vertebrae-hidden-turn>\n{marker}");
    capture_lines("stdin_turns.jsonl")
        .iter()
        .filter_map(Value::as_str)
        .filter(|text| text.starts_with(&prefix))
        .map(ToOwned::to_owned)
        .collect()
}

fn claude_evaluation_turns() -> Vec<String> {
    claude_hidden_turns("[Vertebrae evaluation]")
}

#[then(
    expr = "the gate chat should receive {int} evaluation turn(s) for attempt {int} with reasons {string}"
)]
async fn gate_chat_receives_evaluation(
    world: &mut GuiWorld,
    expected: usize,
    attempt: u32,
    reasons: String,
) {
    let (_, execution_id) = waiting_gate_ids(world).await;
    let turns = wait_for_exact_count(
        "evaluation turn(s)",
        Duration::from_secs(15),
        expected,
        claude_evaluation_turns,
    )
    .await;
    for turn in &turns {
        for needle in [
            format!("attempt {attempt}"),
            reasons.clone(),
            execution_id.clone(),
        ] {
            assert!(
                turn.contains(&needle),
                "evaluation turn lacks {needle:?}:\n{turn}"
            );
        }
    }
}

#[then(expr = "the harness should have recorded exactly {int} evaluation turn(s)")]
async fn recorded_evaluation_turns(_world: &mut GuiWorld, expected: usize) {
    let turns = claude_evaluation_turns();
    assert_eq!(turns.len(), expected, "evaluation turns: {turns:#?}");
}

fn draft_gate_sessions(harness: &str, question: &str) -> Vec<String> {
    gate_session_instructions(harness)
        .into_iter()
        .filter(|i| i.contains(question) && i.contains("## Recording answers"))
        .collect()
}

#[then(expr = "the {string} harness should have started {int} draft gate chat(s) asking {string}")]
async fn harness_started_draft_gate_chats(
    world: &mut GuiWorld,
    harness: String,
    expected: usize,
    question: String,
) {
    if expected == 0 {
        let sessions = draft_gate_sessions(&harness, &question);
        assert!(
            sessions.is_empty(),
            "unexpected draft gate chats: {sessions:#?}"
        );
        return;
    }
    let (_, execution_id) = world
        .resolvable_gate_ids
        .as_ref()
        .expect("the gate's Resolve action was checked before opening the chat");
    let sessions = wait_for_exact_count(
        &format!("{harness} draft gate chat(s)"),
        Duration::from_secs(10),
        expected,
        || draft_gate_sessions(&harness, &question),
    )
    .await;
    for instructions in &sessions {
        for needle in [
            format!("vtb gate set {execution_id} --values '<JSON object>'"),
            format!("vtb gate show {execution_id}"),
            format!("vtb --json gate submit {execution_id}"),
            "[Vertebrae steering]".to_string(),
            "- approved (required, boolean): Should it ship?".to_string(),
        ] {
            assert!(
                instructions.contains(&needle),
                "{harness} draft gate instructions lack {needle:?}:\n{instructions}"
            );
        }
        assert!(
            !instructions.contains(&format!("--subject-id {execution_id}")),
            "a draftable gate offers the whole-artifact command:\n{instructions}"
        );
    }
}

#[then(
    expr = "the latest {string} gate chat asking {string} should start from the answer {string} with {string} still needed"
)]
async fn latest_gate_chat_starts_from_draft(
    _world: &mut GuiWorld,
    harness: String,
    question: String,
    answer: String,
    missing: String,
) {
    let sessions = draft_gate_sessions(&harness, &question);
    let latest = sessions
        .last()
        .unwrap_or_else(|| panic!("no {harness} draft gate chat asking {question:?}"));
    for needle in [
        "## Answers so far".to_string(),
        format!("- {answer}"),
        format!("Still needed: {missing}"),
    ] {
        assert!(
            latest.contains(&needle),
            "the latest gate chat does not start from the draft ({needle:?}):\n{latest}"
        );
    }
}

#[then(expr = "the gate chat should receive {int} steering turn(s) naming {string}")]
async fn gate_chat_receives_steering(_world: &mut GuiWorld, expected: usize, needed: String) {
    let turns = wait_for_exact_count(
        "steering turn(s)",
        Duration::from_secs(15),
        expected,
        || claude_hidden_turns("[Vertebrae steering]"),
    )
    .await;
    let latest = turns.last().expect("at least one steering turn");
    assert!(
        latest.contains(&format!("Still needed: {needed}")),
        "the latest steering turn does not name {needed:?}:\n{latest}"
    );
}

#[then(expr = "the gate chat should receive a form turn reporting {string}")]
async fn gate_chat_receives_form_turn(_world: &mut GuiWorld, answer: String) {
    let delivered =
        gui_acceptance::wait_until("gate chat form turn", Duration::from_secs(15), || async {
            Ok::<_, String>(
                claude_hidden_turns("[Vertebrae form]")
                    .iter()
                    .any(|turn| turn.contains(&answer)),
            )
        })
        .await;
    assert!(
        delivered.is_ok(),
        "no form turn reported {answer:?}: {:#?}",
        claude_hidden_turns("[Vertebrae form]")
    );
}

#[then("the gate chat should open with the recovery turn")]
async fn gate_chat_opens_with_recovery_turn(_world: &mut GuiWorld) {
    let opened = gui_acceptance::wait_until(
        "gate chat recovery turn",
        Duration::from_secs(10),
        || async {
            Ok::<_, String>(
                capture_lines("stdin_turns.jsonl")
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|text| text.contains("after the earlier chat ended")),
            )
        },
    )
    .await;
    assert!(
        opened.is_ok(),
        "no recovery turn reached Claude: {:#?}",
        capture_lines("stdin_turns.jsonl")
    );
}

#[then(expr = "the evaluation turn should present {string} as a previous answer")]
async fn evaluation_turn_presents_previous_answer(_world: &mut GuiWorld, answer: String) {
    let turns = claude_evaluation_turns();
    let latest = turns
        .last()
        .expect("no evaluation turn reached the gate chat");
    for needle in [
        "from the previous attempt".to_string(),
        format!("- {answer}"),
    ] {
        assert!(
            latest.contains(&needle),
            "the evaluation turn lacks {needle:?}:\n{latest}"
        );
    }
}

#[when(expr = "I set the waiting gate's draft to {string} via the CLI")]
async fn set_waiting_gate_draft(world: &mut GuiWorld, values: String) {
    let (_, execution_id) = waiting_gate_ids(world).await;
    world
        .run_vtb_ok(
            &["gate", "set", &execution_id, "--values", &values],
            "vtb gate set",
        )
        .await;
}

#[when("I submit the waiting gate's draft via the CLI")]
async fn submit_waiting_gate_draft(world: &mut GuiWorld) {
    let (_, execution_id) = waiting_gate_ids(world).await;
    world
        .run_vtb_ok(&["gate", "submit", &execution_id], "vtb gate submit")
        .await;
}

#[then(expr = "the gate draft progress should show {string} as {string} within {int} seconds")]
async fn gate_draft_progress_shows(
    world: &mut GuiWorld,
    field: String,
    state: String,
    timeout: u64,
) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        &format!("gate draft field {field} {state}"),
        "const row = [...document.querySelectorAll('[data-testid=\"gate-draft-field\"]')].find((r) => r.dataset.field === arguments[0]); return row?.dataset.state === arguments[1];",
        vec![field.clone().into(), state.clone().into()],
        Duration::from_secs(timeout),
    )
    .await;
    world
        .screenshot(&client, &format!("after-assert-draft-{field}-{state}"))
        .await;
}

#[given(expr = "gate chats are steered after {int}, {int} and {int} stalled turns")]
async fn gate_steering_thresholds(world: &mut GuiWorld, soft: u32, form: u32, escape: u32) {
    let wd = world.wd();
    let client = wd.lock().await;
    client
        .execute(
            r#"
              const stored = JSON.parse(window.localStorage.getItem(arguments[0]) ?? 'null') ?? { state: {}, version: 0 };
              stored.state = { ...stored.state, gateSteeringThresholds: { soft: arguments[1], form: arguments[2], escape: arguments[3] } };
              window.localStorage.setItem(arguments[0], JSON.stringify(stored));
            "#,
            vec![
                UI_STORAGE_KEY.into(),
                soft.into(),
                form.into(),
                escape.into(),
            ],
        )
        .await
        .expect("store gate steering thresholds");
}

pub async fn reset_gate_steering_thresholds(world: &GuiWorld) {
    let Some(wd) = world.webdriver.as_ref() else {
        return;
    };
    let client = wd.lock().await;
    let _ = client
        .execute(
            r#"
              const stored = JSON.parse(window.localStorage.getItem(arguments[0]) ?? 'null');
              if (stored?.state?.gateSteeringThresholds) {
                delete stored.state.gateSteeringThresholds;
                window.localStorage.setItem(arguments[0], JSON.stringify(stored));
              }
            "#,
            vec![UI_STORAGE_KEY.into()],
        )
        .await;
}

#[then(expr = "the vtb output should contain {string}")]
async fn vtb_output_contains(world: &mut GuiWorld, expected: String) {
    assert!(
        world.last_stdout.contains(&expected),
        "vtb output lacks {expected:?}:\n{}{}",
        world.last_stdout,
        world.last_stderr
    );
}

#[then(expr = "the local chat should show {int} user messages, none of them from Vertebrae")]
async fn local_chat_user_messages_exclude_hidden_turns(world: &mut GuiWorld, expected: usize) {
    let wd = world.wd();
    let client = wd.lock().await;
    let rows = client
        .execute(USER_MESSAGES_JS, vec![])
        .await
        .expect("read local chat user messages");
    world.screenshot(&client, "assert-user-messages").await;
    let rows: Vec<String> = rows
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.as_str().map(ToOwned::to_owned))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(rows.len(), expected, "unexpected user messages: {rows:#?}");
    assert!(
        rows.iter()
            .all(|row| !row.contains("[Vertebrae") && !row.contains("vertebrae-hidden-turn")),
        "a hidden Vertebrae turn rendered as a user message: {rows:#?}"
    );
}
