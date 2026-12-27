use cucumber::{given, then, when};
use daemon_acceptance::{StreamedUsage, StreamingMock};
use fantoccini::Locator;
use std::time::{Duration, Instant};

use crate::GuiWorld;

#[given("the streaming step transitions to a finish step")]
pub async fn streaming_step_transitions_to_finish(world: &mut GuiWorld) {
    let workflow_id = world.workflow_id.clone().expect("no workflow ID stored");
    let step_id = world.step_id.clone().expect("no step ID stored");

    world
        .run_vtb_ok(
            &[
                "step",
                "add",
                "streaming-finish",
                "--workflow",
                &workflow_id,
                "--step-type",
                "finish",
                "--order",
                "1",
                "--harness",
                "claude",
            ],
            "vtb step add finish",
        )
        .await;

    let finish_id = world.extract_step_id_from_output().expect("finish step ID");
    world.track_step(finish_id.clone());
    world.step_id = Some(step_id.clone());

    world
        .run_vtb_ok(
            &["step", "update", &step_id, "--transition-to", &finish_id],
            "vtb step update transition",
        )
        .await;
}

#[given(expr = "the step runs on the {string} harness")]
pub async fn step_runs_on_harness(world: &mut GuiWorld, harness: String) {
    match harness.as_str() {
        "claude" => {}
        "codex" => {
            let step_id = world.step_id.clone().expect("no step ID stored");
            world
                .run_vtb_ok(
                    &[
                        "step",
                        "update",
                        &step_id,
                        "--provider",
                        "openai",
                        "--harness",
                        "codex",
                        "--model",
                        "gpt-5.5",
                    ],
                    "vtb step update --harness codex",
                )
                .await;
        }
        other => panic!("unknown harness {other:?}"),
    }
}

#[given(
    expr = "the {string} mock streams {string}, {string} and {string} reporting {int} input, {int} cached and {int} output tokens"
)]
#[allow(clippy::too_many_arguments)]
pub async fn set_streaming_prompt(
    world: &mut GuiWorld,
    harness: String,
    first: String,
    second: String,
    third: String,
    input: u64,
    cached: u64,
    output: u64,
) {
    let fragments = [format!("{first} "), format!("{second} "), third];
    let mock = StreamingMock::new(
        world.mock_response("stream"),
        &harness,
        &fragments,
        StreamedUsage {
            input,
            cached,
            output,
        },
    );
    let step_id = world.step_id.clone().expect("no step ID stored");
    world
        .run_vtb_ok(
            &["step", "update", &step_id, "--prompt", mock.prompt()],
            "vtb step update --prompt",
        )
        .await;
    world.streaming_mock = Some(mock);
}

#[when(expr = "I release the {word} text from the streaming mock")]
async fn release_stream(world: &mut GuiWorld, phase: String) {
    let mock = world
        .streaming_mock
        .as_ref()
        .expect("configured streaming mock");
    match phase.as_str() {
        "first" => mock.release_first(),
        "remaining" => mock.release_remaining(),
        _ => panic!("unknown stream checkpoint {phase}"),
    }
}

fn normalize_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[then(expr = "the only assistant message should read {string} within {int} seconds")]
pub async fn only_assistant_message_reads(world: &mut GuiWorld, expected: String, timeout: u64) {
    let wd = world.wd();
    let client = wd.lock().await;
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let mut texts = Vec::new();

    while Instant::now() < deadline {
        texts.clear();
        for element in client
            .find_all(Locator::Css(".evrow--agent .evprose"))
            .await
            .unwrap_or_default()
        {
            if let Ok(Some(text)) = element.prop("textContent").await {
                texts.push(normalize_ws(&text));
            }
        }
        if texts == [expected.as_str()] {
            world
                .screenshot(&client, &format!("assistant-message-{expected}"))
                .await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    world
        .screenshot(&client, &format!("fail-assistant-message-{expected}"))
        .await;
    panic!(
        "expected exactly one assistant message reading {expected:?} within {timeout} seconds, found {texts:?}"
    );
}

#[then(expr = "the conversation should show {string} exactly once within {int} seconds")]
pub async fn conversation_shows_once(world: &mut GuiWorld, expected: String, timeout: u64) {
    assert_message_once(world, expected, timeout, "run-pane-scroll").await;
}

#[then(expr = "the local conversation should show {string} exactly once within {int} seconds")]
async fn local_conversation_shows_once(world: &mut GuiWorld, expected: String, timeout: u64) {
    assert_message_once(world, expected, timeout, "chat-messages-scroll").await;
}

async fn assert_message_once(
    world: &mut GuiWorld,
    expected: String,
    timeout: u64,
    scroll_id: &str,
) {
    let wd = world.wd();
    let client = wd.lock().await;
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let mut occurrences = 0;

    while Instant::now() < deadline {
        let text = match client
            .find(Locator::Css(&format!("[data-testid=\"{scroll_id}\"]")))
            .await
        {
            Ok(view) => view.prop("textContent").await.ok().flatten(),
            Err(_) => None,
        };
        occurrences = text
            .map(|t| normalize_ws(&t).matches(expected.as_str()).count())
            .unwrap_or(0);
        if occurrences == 1 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    world
        .screenshot(&client, &format!("fail-conversation-once-{expected}"))
        .await;
    panic!(
        "expected the conversation to show {expected:?} exactly once within {timeout} seconds, found it {occurrences} times"
    );
}

#[then(expr = "the element with test id {string} should read {string} within {int} seconds")]
pub async fn element_reads(world: &mut GuiWorld, test_id: String, expected: String, timeout: u64) {
    let wd = world.wd();
    let client = wd.lock().await;
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let mut actual = None;

    while Instant::now() < deadline {
        actual = client
            .execute(
                "const el = document.querySelector(`[data-testid=\"${arguments[0]}\"]`); return el ? el.innerText : null;",
                vec![test_id.clone().into()],
            )
            .await
            .ok()
            .and_then(|v| v.as_str().map(normalize_ws));
        if actual.as_deref() == Some(expected.as_str()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    world
        .screenshot(&client, &format!("fail-testid-text-{test_id}"))
        .await;
    panic!("expected {test_id:?} to read {expected:?} within {timeout} seconds, found {actual:?}");
}

#[when("I reload the GUI and reopen the created task's run in the chat")]
pub async fn reload_run_chat(world: &mut GuiWorld) {
    crate::steps::daemon::open_task_run_in_chat(world).await;
}
