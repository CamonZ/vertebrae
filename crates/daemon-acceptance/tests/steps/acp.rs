use cucumber::{given, when};

use crate::DaemonWorld;

const PROVIDERS: &str = r#"
[providers.mock-acp]
harness = "acp"
executable = "/usr/local/bin/mock-acp"

[providers.mock-acp-no-http]
harness = "acp"
executable = "/usr/local/bin/mock-acp"
args = ["--no-http"]
"#;

#[given("a configured daemon test environment with the mock ACP agent")]
pub async fn configured_daemon_environment_with_acp(world: &mut DaemonWorld) {
    world.daemon_providers = PROVIDERS.to_string();
    super::setup::configured_daemon_environment(world).await;
}

#[given(expr = "a workflow with one ACP inference step using {string} and an output schema")]
pub async fn given_workflow_with_acp_schema_step(world: &mut DaemonWorld, provider: String) {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "verdict": { "type": "string" },
            "score": { "type": "number" }
        },
        "required": ["verdict", "score"],
        "additionalProperties": false
    });
    super::workflow::create_workflow_and_step(world, Some(schema.to_string())).await;

    let step_id = world.step_id.clone().expect("step not created");
    world
        .run_vtb(&[
            "step",
            "update",
            &step_id,
            "--harness",
            "acp",
            "--provider",
            &provider,
            "--model",
            "mock-model",
        ])
        .await;
    world.assert_vtb_ok("step update --harness acp");
}

#[when(expr = "the ACP agent submits {string} and then {string} after the nudge")]
pub async fn script_acp_submissions(world: &mut DaemonWorld, attempts: String, nudge: String) {
    let step_id = world.step_id.clone().expect("step not created");
    let prompt = format!(
        "Review the task and answer through StructuredOutput. acp-attempts={attempts} acp-nudge={nudge}"
    );
    world
        .run_vtb(&["step", "update", &step_id, "--prompt", &prompt])
        .await;
    world.assert_vtb_ok("step update --prompt");
}
