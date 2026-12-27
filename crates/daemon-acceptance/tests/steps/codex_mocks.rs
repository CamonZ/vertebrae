use cucumber::when;
use serde_json::json;

use super::mocks::set_prompt;
use crate::DaemonWorld;

pub(crate) fn notification(method: &str, params: serde_json::Value) -> String {
    liquid_safe(&json!({"method": method, "params": params}))
}

/// Encode a fixture line without the `}}` that `MockResponse` rejects.
pub(crate) fn liquid_safe(value: &serde_json::Value) -> String {
    let mut encoded = value.to_string();
    while encoded.contains("}}") {
        encoded = encoded.replace("}}", "} }");
    }
    encoded
}

pub(crate) fn usage_updated(input_tokens: i64, output_tokens: i64) -> String {
    notification(
        "thread/tokenUsage/updated",
        json!({
            "tokenUsage": {
                "total": {
                    "inputTokens": input_tokens,
                    "cachedInputTokens": 200,
                    "outputTokens": output_tokens,
                    "reasoningTokens": 0
                },
                "last": {
                    "totalTokens": input_tokens + output_tokens,
                    "inputTokens": input_tokens,
                    "cachedInputTokens": 200,
                    "outputTokens": output_tokens,
                    "reasoningTokens": 0
                },
                "modelContextWindow": 258400
            }
        }),
    )
}

pub(crate) fn completed_turn() -> String {
    notification(
        "turn/completed",
        json!({"turn": {"status": "completed", "durationMs": 1234}}),
    )
}

async fn script_codex_agent_message(
    world: &mut DaemonWorld,
    mock_name: &str,
    text: &str,
    input: i64,
    output: i64,
) {
    let builder = world
        .mock_response(mock_name)
        .with_stdout_line(notification(
            "item/completed",
            json!({"item": {"id": "m1", "type": "agentMessage", "text": text}}),
        ))
        .with_stdout_line(usage_updated(input, output))
        .with_stdout_line(completed_turn());
    set_prompt(world, builder).await;
}

#[when("the codex mock is scripted to succeed with full metrics")]
pub async fn script_codex_success_with_metrics(world: &mut DaemonWorld) {
    script_codex_agent_message(world, "codex-happy", "codex-final-answer", 1500, 800).await;
}

#[when("the codex mock is scripted to succeed without an agent_message")]
pub async fn script_codex_success_without_agent_message(world: &mut DaemonWorld) {
    let builder = world.mock_response("codex-no-message");
    set_prompt(world, builder).await;
}

#[when("the codex mock is scripted to emit three jsonl item events")]
pub async fn script_codex_three_item_events(world: &mut DaemonWorld) {
    let builder = world
        .mock_response("codex-three-events")
        .with_stdout_line(notification(
            "item/started",
            json!({"item": {"id": "c1", "type": "commandExecution", "command": "ls"}}),
        ))
        .with_stdout_line(notification(
            "item/completed",
            json!({"item": {"id": "c1", "type": "commandExecution", "output": "listed", "status": "completed"}}),
        ))
        .with_stdout_line(notification(
            "item/completed",
            json!({"item": {"id": "m1", "type": "agentMessage", "text": "three-events-done"}}),
        ));
    set_prompt(world, builder).await;
}

#[when("the codex mock is scripted to emit an error event")]
pub async fn script_codex_emits_error_event(world: &mut DaemonWorld) {
    let builder = world
        .mock_response("codex-error-event")
        .with_exit_code(1)
        .with_stdout_line(notification(
            "error",
            json!({"message": "codex-mock-thread-failure"}),
        ))
        .with_stderr_line("codex: thread failed");
    set_prompt(world, builder).await;
}

#[when("the codex mock is scripted to emit a turn.failed event")]
pub async fn script_codex_emits_turn_failed(world: &mut DaemonWorld) {
    let builder = world
        .mock_response("codex-turn-failed")
        .with_exit_code(1)
        .with_stdout_line(notification(
            "turn/completed",
            json!({"turn": {"status": "failed", "error": {"message": "codex-mock-turn-failure"}}}),
        ));
    set_prompt(world, builder).await;
}

#[when("the codex mock is scripted to emit a structured JSON agent_message")]
pub async fn script_codex_structured_json_agent_message(world: &mut DaemonWorld) {
    script_codex_agent_message(
        world,
        "codex-structured-ok",
        r#"{"verdict":"approved","score":0.92}"#,
        120,
        40,
    )
    .await;
}

#[when("the codex mock is scripted to emit a malformed JSON agent_message")]
pub async fn script_codex_malformed_json_agent_message(world: &mut DaemonWorld) {
    script_codex_agent_message(
        world,
        "codex-structured-bad",
        "definitely not valid json {",
        120,
        40,
    )
    .await;
}
