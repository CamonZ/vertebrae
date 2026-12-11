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
    let wf_name = format!("daemon-acc-harness-{}", uuid::Uuid::new_v4().simple());
    world.run_vtb(&["workflow", "add", &wf_name]).await;
    world.assert_vtb_ok("workflow add");
    let workflow_id = world
        .last_stdout
        .trim()
        .strip_prefix("Created workflow: ")
        .unwrap_or_else(|| panic!("unexpected workflow output: {}", world.last_stdout))
        .trim()
        .to_string();
    world.workflow_id = Some(workflow_id.clone());
    world.created_workflow_ids.push(workflow_id.clone());

    world
        .run_vtb(&[
            "step",
            "add",
            "run",
            "--workflow",
            &workflow_id,
            "--harness",
            &harness,
            "--model",
            &model,
        ])
        .await;
    world.assert_vtb_ok("step add selected harness");
    world
        .run_vtb(&[
            "step",
            "add",
            "finish",
            "--workflow",
            &workflow_id,
            "--step-type",
            "finish",
            "--order",
            "1",
            "--harness",
            "claude",
        ])
        .await;
    world.assert_vtb_ok("step add finish");

    let steps = world
        .run_vtb_json(&["step", "list", &workflow_id])
        .await
        .expect("step list JSON");
    let steps = steps.as_array().expect("step list is an array");
    let run_id = steps
        .iter()
        .find(|step| step["name"] == "run")
        .expect("execute step exists")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let finish_id = steps
        .iter()
        .find(|step| step["name"] == "finish")
        .expect("finish step exists")["id"]
        .as_str()
        .unwrap()
        .to_string();
    world
        .run_vtb(&["step", "update", &run_id, "--transition-to", &finish_id])
        .await;
    world.assert_vtb_ok("step update harness transition");
    world.step_id = Some(run_id);
}

#[given("a workflow with one inference step using openai")]
pub async fn given_workflow_with_codex_step(world: &mut DaemonWorld) {
    create_workflow_and_step(world, None).await;
    update_current_step_openai(world, "gpt-5", None).await;
    world.assert_vtb_ok("step update --provider openai");
}

#[given(expr = "a workflow with one inference step using openai and reasoning effort {string}")]
pub async fn given_workflow_with_codex_step_and_reasoning_effort(
    world: &mut DaemonWorld,
    reasoning_effort: String,
) {
    create_workflow_and_step(world, None).await;
    update_current_step_openai(world, "gpt-5.5", Some(&reasoning_effort)).await;
    world.assert_vtb_ok("step update --provider openai --reasoning-effort");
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
    let step_id = world.step_id.as_ref().expect("step not created").clone();
    world
        .run_vtb(&[
            "step",
            "update",
            &step_id,
            "--provider",
            "openai",
            "--harness",
            "codex",
            "--model",
            "gpt-5.5",
            "--speed-tier",
            &speed_tier,
            "--personality",
            &personality,
            "--verbosity",
            &verbosity,
        ])
        .await;
    world.assert_vtb_ok("step update --model-settings");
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
        .run_vtb(&[
            "step",
            "update",
            &step_id,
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
        ])
        .await;
    world.assert_vtb_ok("step update --model-settings");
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
    update_current_step_openai_with_codex_model_provider(
        world,
        &model,
        &codex_model_provider,
        None,
    )
    .await;
    world.assert_vtb_ok("step update --provider openai --codex-model-provider");
}

#[given("a workflow with one inference step and an output schema")]
pub async fn given_workflow_with_schema(world: &mut DaemonWorld) {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "answer": { "type": "string" }
        },
        "required": ["answer"],
        "additionalProperties": false
    });
    create_workflow_and_step(world, Some(schema.to_string())).await;
}

#[given("the run step transitions to finish")]
pub async fn run_transitions_to_finish(world: &mut DaemonWorld) {
    let workflow_id = world.workflow_id.clone().expect("workflow not created");
    let finish = super::stop::step_id_by_name(world, &workflow_id, "finish").await;
    let run = world.step_id.as_deref().expect("run step not created");
    super::execute::connect(world, run, &finish).await;
}

#[given(expr = "the step is configured with persistence logical name {string}")]
pub async fn given_step_persistence_options(world: &mut DaemonWorld, logical_name: String) {
    let step_id = world.step_id.as_ref().expect("step not created").clone();
    let persistence = format!(r#"{{"artifact":{{"logical_name":"{}"}}}}"#, logical_name);
    world
        .run_vtb(&[
            "step",
            "update",
            &step_id,
            "--persistence-options",
            &persistence,
        ])
        .await;
    world.assert_vtb_ok("step update --persistence-options");
}

#[given(expr = "the task has an existing artifact named {string}")]
pub async fn given_task_existing_artifact(world: &mut DaemonWorld, logical_name: String) {
    let task_id = world.task_id.as_ref().expect("task not created").clone();
    world
        .run_vtb(&[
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
        ])
        .await;
    world.assert_vtb_ok("artifact add existing task artifact");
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
    update_current_step_openai(world, "gpt-5", None).await;
    world.assert_vtb_ok("step update --provider openai");
}

async fn update_current_step_openai(
    world: &mut DaemonWorld,
    model: &str,
    reasoning_effort: Option<&str>,
) {
    let step_id = world.step_id.as_ref().expect("step not created").clone();
    let mut args = vec![
        "step",
        "update",
        step_id.as_str(),
        "--provider",
        "openai",
        "--harness",
        "codex",
        "--model",
        model,
    ];
    if let Some(reasoning_effort) = reasoning_effort {
        args.push("--reasoning-effort");
        args.push(reasoning_effort);
    }
    world.run_vtb(&args).await;
}

async fn update_current_step_openai_with_codex_model_provider(
    world: &mut DaemonWorld,
    model: &str,
    codex_model_provider: &str,
    reasoning_effort: Option<&str>,
) {
    let step_id = world.step_id.as_ref().expect("step not created").clone();
    let mut args = vec![
        "step",
        "update",
        step_id.as_str(),
        "--provider",
        "openai",
        "--harness",
        "codex",
        "--codex-model-provider",
        codex_model_provider,
        "--model",
        model,
    ];
    if let Some(reasoning_effort) = reasoning_effort {
        args.push("--reasoning-effort");
        args.push(reasoning_effort);
    }
    world.run_vtb(&args).await;
}

#[given(expr = "the step is configured with agent_config {string}")]
pub async fn step_has_agent_config(world: &mut DaemonWorld, json: String) {
    let step_id = world.step_id.as_ref().expect("step not created").clone();
    world
        .run_vtb(&["step", "update", &step_id, "--agent-config", &json])
        .await;
    world.assert_vtb_ok("step update --agent-config");
}

#[given(expr = "the task has worktree {string}")]
pub async fn task_has_worktree(world: &mut DaemonWorld, path: String) {
    let task_id = world.task_id.as_ref().expect("task not created").clone();
    world
        .run_vtb(&["update", &task_id, "--worktree", &path])
        .await;
    world.assert_vtb_ok("update --worktree");
}

pub(crate) async fn create_workflow_and_step(
    world: &mut DaemonWorld,
    output_schema: Option<String>,
) {
    let wf_name = format!("daemon-acc-wf-{}", uuid::Uuid::new_v4().simple());
    world
        .run_vtb(&[
            "workflow",
            "add",
            &wf_name,
            "--step",
            "run:claude-sonnet-4-6",
        ])
        .await;
    world.assert_vtb_ok("workflow add");
    let wf_id = world
        .last_stdout
        .trim()
        .strip_prefix("Created workflow: ")
        .unwrap_or_else(|| panic!("unexpected workflow output: {}", world.last_stdout))
        .trim()
        .to_string();
    world.workflow_id = Some(wf_id.clone());
    world.created_workflow_ids.push(wf_id.clone());

    world
        .run_vtb(&[
            "step",
            "add",
            "finish",
            "-w",
            &wf_id,
            "--step-type",
            "finish",
            "--order",
            "1",
            "--harness",
            "claude",
        ])
        .await;
    world.assert_vtb_ok("step add finish");

    let json = world
        .run_vtb_json(&["step", "list", &wf_id])
        .await
        .expect("step list JSON");
    let arr = json.as_array().expect("array");
    let step = arr
        .iter()
        .find(|v| v["name"].as_str() == Some("run"))
        .unwrap_or_else(|| panic!("step 'run' not found in list: {arr:?}"));
    let step_id = step["id"].as_str().unwrap().to_string();
    world.step_id = Some(step_id.clone());

    world
        .run_vtb(&["step", "update", &step_id, "--harness", "claude"])
        .await;
    world.assert_vtb_ok("step update --harness claude");

    if let Some(schema_json) = output_schema {
        world
            .run_vtb(&["step", "update", &step_id, "--output-schema", &schema_json])
            .await;
        world.assert_vtb_ok("step update --output-schema");
    }
}

#[given("a task assigned to the workflow")]
pub async fn given_task_assigned_to_workflow(world: &mut DaemonWorld) {
    let wf_id = world
        .workflow_id
        .as_ref()
        .expect("workflow not created")
        .clone();

    world
        .run_vtb(&["add", "daemon-acc-task", "-d", "scripted task"])
        .await;
    world.assert_vtb_ok("task add");
    let task_id = world
        .last_stdout
        .trim()
        .strip_prefix("Created task: ")
        .unwrap_or_else(|| panic!("unexpected task output: {}", world.last_stdout))
        .trim()
        .to_string();
    world.task_id = Some(task_id.clone());
    world.created_task_ids.push(task_id.clone());

    world
        .run_vtb(&["workflow", "assign", &task_id, &wf_id])
        .await;
    world.assert_vtb_ok("workflow assign");
}
