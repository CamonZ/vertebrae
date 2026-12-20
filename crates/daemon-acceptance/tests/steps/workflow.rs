use cucumber::given;

use crate::DaemonWorld;

#[given("a workflow with one inference step")]
pub async fn given_workflow_with_one_execute_step(world: &mut DaemonWorld) {
    create_workflow_and_step(world, None).await;
}

#[given(expr = "a workflow with one inference step using harness {string} and model {string}")]
pub async fn given_workflow_with_explicit_harness(
    world: &mut DaemonWorld,
    harness: String,
    model: String,
) {
    let workflow_id = world.create_workflow("harness", &[]).await;
    world.workflow_id = Some(workflow_id.clone());

    let run_id = world
        .add_step_ok(
            &workflow_id,
            "run",
            &["--harness", &harness, "--model", &model],
        )
        .await;
    let finish_id = world
        .add_step_ok(
            &workflow_id,
            "finish",
            &[
                "--step-type",
                "finish",
                "--order",
                "1",
                "--harness",
                "claude",
            ],
        )
        .await;

    world
        .update_step_ok(&run_id, &["--transition-to", &finish_id])
        .await;
    world.step_id = Some(run_id);
}

#[given("a workflow with one inference step using openai")]
pub async fn given_workflow_with_codex_step(world: &mut DaemonWorld) {
    create_workflow_and_step(world, None).await;
    update_current_step_openai(world, "gpt-5", &[]).await;
}

#[given(expr = "a workflow with one inference step using openai and reasoning effort {string}")]
pub async fn given_workflow_with_codex_step_and_reasoning_effort(
    world: &mut DaemonWorld,
    reasoning_effort: String,
) {
    create_workflow_and_step(world, None).await;
    update_current_step_openai(world, "gpt-5.5", &["--reasoning-effort", &reasoning_effort]).await;
}

#[given(
    expr = "a workflow with one inference step using openai, speed tier {string}, personality {string}, and verbosity {string}"
)]
pub async fn given_workflow_with_codex_step_and_model_settings(
    world: &mut DaemonWorld,
    speed_tier: String,
    personality: String,
    verbosity: String,
) {
    create_workflow_and_step(world, None).await;
    update_current_step_openai(
        world,
        "gpt-5.5",
        &[
            "--speed-tier",
            &speed_tier,
            "--personality",
            &personality,
            "--verbosity",
            &verbosity,
        ],
    )
    .await;
}

#[given(
    expr = "a workflow with one inference step using anthropic, speed tier {string}, and personality {string}"
)]
pub async fn given_workflow_with_claude_step_and_model_settings(
    world: &mut DaemonWorld,
    speed_tier: String,
    personality: String,
) {
    create_workflow_and_step(world, None).await;
    let step_id = world.step_id.as_ref().expect("step not created").clone();
    world
        .update_step_ok(
            &step_id,
            &[
                "--provider",
                "anthropic",
                "--harness",
                "claude",
                "--model",
                "claude-sonnet-4-6",
                "--speed-tier",
                &speed_tier,
                "--personality",
                &personality,
            ],
        )
        .await;
}

#[given(
    expr = "a workflow with one inference step using openai, codex model provider {string}, and model {string}"
)]
pub async fn given_workflow_with_codex_step_model_provider_and_model(
    world: &mut DaemonWorld,
    codex_model_provider: String,
    model: String,
) {
    create_workflow_and_step(world, None).await;
    update_current_step_openai(
        world,
        &model,
        &["--codex-model-provider", &codex_model_provider],
    )
    .await;
}

#[given("a workflow with one inference step and an output schema")]
pub async fn given_workflow_with_schema(world: &mut DaemonWorld) {
    let schema = serde_json::json!({
        "type": "object",
        "properties": { "answer": { "type": "string" } },
        "required": ["answer"],
        "additionalProperties": false
    });
    create_workflow_and_step(world, Some(schema.to_string())).await;
}

#[given("the run step transitions to finish")]
pub async fn run_transitions_to_finish(world: &mut DaemonWorld) {
    let workflow_id = world.workflow_id.clone().expect("workflow not created");
    let finish = world.step_id_by_name(&workflow_id, "finish").await;
    let run = world.step_id.clone().expect("run step not created");
    super::execute::connect(world, &run, &finish).await;
}

#[given(expr = "the step is configured with persistence logical name {string}")]
pub async fn given_step_persistence_options(world: &mut DaemonWorld, logical_name: String) {
    let step_id = world.step_id.as_ref().expect("step not created").clone();
    let persistence = format!(r#"{{"artifact":{{"logical_name":"{}"}}}}"#, logical_name);
    world
        .update_step_ok(&step_id, &["--persistence-options", &persistence])
        .await;
}

#[given(expr = "the task has an existing artifact named {string}")]
pub async fn given_task_existing_artifact(world: &mut DaemonWorld, logical_name: String) {
    let task_id = world.task_id.as_ref().expect("task not created").clone();
    world
        .run_vtb_ok(
            &[
                "artifact",
                "add",
                "existing.json",
                "--body",
                r#"{"answer":"old"}"#,
                "--subject-type",
                "task",
                "--subject-id",
                &task_id,
                "--logical-name",
                &logical_name,
            ],
            "artifact add existing task artifact",
        )
        .await;
}

#[given("a workflow with one inference step using openai and an output schema")]
pub async fn given_workflow_with_codex_schema_step(world: &mut DaemonWorld) {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "verdict": { "type": "string" },
            "score": { "type": "number" }
        },
        "required": ["verdict", "score"],
        "additionalProperties": false
    });
    create_workflow_and_step(world, Some(schema.to_string())).await;
    update_current_step_openai(world, "gpt-5", &[]).await;
}

async fn update_current_step_openai(world: &mut DaemonWorld, model: &str, extra: &[&str]) {
    let step_id = world.step_id.as_ref().expect("step not created").clone();
    let mut args = vec![
        "--provider",
        "openai",
        "--harness",
        "codex",
        "--model",
        model,
    ];
    args.extend_from_slice(extra);
    world.update_step_ok(&step_id, &args).await;
}

#[given(expr = "the step is configured with agent_config {string}")]
pub async fn step_has_agent_config(world: &mut DaemonWorld, json: String) {
    let step_id = world.step_id.as_ref().expect("step not created").clone();
    world
        .update_step_ok(&step_id, &["--agent-config", &json])
        .await;
}

#[given(expr = "the task has worktree {string}")]
pub async fn task_has_worktree(world: &mut DaemonWorld, path: String) {
    let task_id = world.task_id.as_ref().expect("task not created").clone();
    world
        .run_vtb_ok(
            &["update", &task_id, "--worktree", &path],
            "update --worktree",
        )
        .await;
}

pub(crate) async fn create_workflow_and_step(
    world: &mut DaemonWorld,
    output_schema: Option<String>,
) {
    let wf_id = world
        .create_workflow("wf", &["--step", "run:claude-sonnet-4-6"])
        .await;
    world.workflow_id = Some(wf_id.clone());

    world
        .add_step_ok(
            &wf_id,
            "finish",
            &[
                "--step-type",
                "finish",
                "--order",
                "1",
                "--harness",
                "claude",
            ],
        )
        .await;

    let step_id = world.step_id_by_name(&wf_id, "run").await;
    world.step_id = Some(step_id.clone());

    let mut args = vec!["--harness", "claude"];
    if let Some(schema) = &output_schema {
        args.extend(["--output-schema", schema.as_str()]);
    }
    world.update_step_ok(&step_id, &args).await;
}

#[given("a task assigned to the workflow")]
pub async fn given_task_assigned_to_workflow(world: &mut DaemonWorld) {
    let wf_id = world
        .workflow_id
        .as_ref()
        .expect("workflow not created")
        .clone();

    world
        .run_vtb_ok(
            &["add", "daemon-acc-task", "-d", "scripted task"],
            "task add",
        )
        .await;
    let task_id = world
        .last_stdout
        .trim()
        .strip_prefix("Created task: ")
        .unwrap_or_else(|| panic!("unexpected task output: {}", world.last_stdout))
        .trim()
        .to_string();
    world.task_id = Some(task_id.clone());
    world.created_task_ids.push(task_id.clone());

    world.assign_workflow(&task_id, &wf_id).await;
}
