use cucumber::{given, when};
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};

use crate::SmokeWorld;

struct WorkflowFixtureStep {
    name: String,
    step_type: Option<String>,
}

fn assert_ok(world: &SmokeWorld, context: &str) {
    assert_eq!(
        world.last_exit_code, 0,
        "{context}: {}{}",
        world.last_stdout, world.last_stderr
    );
}

#[given("a configured Sacrum client")]
async fn configured_client(world: &mut SmokeWorld) {
    let api_token = std::env::var("VTB_TOKEN").expect("VTB_TOKEN must be set for acceptance tests");
    let base_url = std::env::var("VTB_URL").unwrap_or_else(|_| "http://localhost:4000".to_string());
    let slug = format!("test-{}", uuid::Uuid::new_v4());

    let client = GraphqlClient::new(SacrumConfig::new(
        base_url.clone(),
        api_token.clone(),
        String::new(),
    ));
    let project: vertebrae_sacrum_client::ProjectResponse = client
        .execute(
            vertebrae_sacrum_client::queries::projects::CREATE_PROJECT,
            serde_json::json!({ "name": slug, "slug": slug, "codexInstalled": true, "claudeInstalled": true }),
            "createProject",
        )
        .await
        .expect("failed to create test project");

    let project_id = project.id;
    world.track_project(project_id.clone());
    world
        .stored_ids
        .insert("project_id".to_string(), project_id.clone());
    world.graphql_client = Some(GraphqlClient::new(SacrumConfig::new(
        base_url.clone(),
        api_token.clone(),
        project_id.clone(),
    )));
    world.env.insert("VTB_TOKEN".to_string(), api_token);
    world.env.insert("VTB_URL".to_string(), base_url);
    world.env.insert("VTB_PROJECT_ID".to_string(), project_id);
    world.vtb_binary = vtb_binary();
}

pub(crate) fn vtb_binary() -> std::path::PathBuf {
    std::env::var("VTB_BINARY")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("target/debug/vtb")
        })
}

#[given(expr = "I store the task ID as {string}")]
#[when(expr = "I store the task ID as {string}")]
async fn store_task_id(world: &mut SmokeWorld, name: String) {
    let task_id = world.task_id.as_ref().expect("no task ID to store").clone();
    world.stored_ids.insert(name, task_id);
}

#[given(expr = "a workflow {string} with steps {string}")]
async fn given_workflow_with_steps(world: &mut SmokeWorld, name: String, steps_str: String) {
    let step_specs: Vec<WorkflowFixtureStep> = steps_str
        .split(',')
        .map(|raw| {
            let raw = raw.trim();
            let (name, step_type) = raw
                .split_once(':')
                .map(|(n, t)| (n.trim(), Some(t.trim().to_string())))
                .unwrap_or((raw, None));
            assert!(
                !name.is_empty(),
                "workflow fixture step name cannot be empty"
            );
            if let Some(st) = &step_type {
                assert!(
                    !st.is_empty(),
                    "workflow fixture step type cannot be empty for '{name}'"
                );
            }
            WorkflowFixtureStep {
                name: name.to_string(),
                step_type,
            }
        })
        .collect();

    let is_typed =
        |s: &WorkflowFixtureStep| s.step_type.as_deref().is_some_and(|t| t != "llm_inference");
    let untyped_count = step_specs.iter().take_while(|s| !is_typed(s)).count();
    assert!(
        step_specs[untyped_count..].iter().all(is_typed),
        "typed steps must follow llm_inference steps"
    );

    let step_args: Vec<String> = step_specs[..untyped_count]
        .iter()
        .flat_map(|s| ["--step".to_string(), format!("{}:default", s.name)])
        .collect();
    let mut args = vec!["workflow", "add", &name];
    args.extend(step_args.iter().map(String::as_str));

    world.run_vtb(&args).await;
    assert_ok(world, "failed to create workflow");

    let wf_id = world
        .last_stdout
        .trim()
        .strip_prefix("Created workflow: ")
        .unwrap_or_else(|| panic!("unexpected workflow output: {}", world.last_stdout))
        .trim()
        .to_string();

    let json = world
        .run_vtb_json(&["step", "list", &wf_id])
        .await
        .expect("list steps");
    for s in json.as_array().expect("steps array") {
        world.stored_ids.insert(
            format!("step:{}", s["name"].as_str().unwrap()),
            s["id"].as_str().unwrap().to_string(),
        );
    }

    let mut next_id: Option<String> = None;
    for (index, spec) in step_specs.iter().enumerate().skip(untyped_count).rev() {
        let step_type = spec.step_type.as_deref().expect("typed step");
        let order = index.to_string();
        let mut add_args = vec![
            "step",
            "add",
            spec.name.as_str(),
            "--workflow",
            wf_id.as_str(),
            "--step-type",
            step_type,
            "--order",
            order.as_str(),
        ];
        if let Some(next_id) = &next_id {
            add_args.extend(["--transition-to", next_id.as_str()]);
        }
        world
            .run_vtb(&super::step::with_step_harness(&add_args))
            .await;
        assert_ok(
            world,
            &format!("failed to add {step_type} step '{}'", spec.name),
        );

        let step_id = world
            .last_stdout
            .trim()
            .strip_prefix("Created step: ")
            .unwrap_or_else(|| panic!("unexpected step add output: {}", world.last_stdout))
            .trim()
            .to_string();
        world
            .stored_ids
            .insert(format!("step:{}", spec.name), step_id.clone());
        next_id = Some(step_id);
    }

    if let (Some(first_typed_id), Some(last_untyped)) = (
        &next_id,
        untyped_count.checked_sub(1).map(|i| &step_specs[i]),
    ) {
        let last_untyped_id = world.stored_ids[&format!("step:{}", last_untyped.name)].clone();
        world
            .run_vtb(&[
                "step",
                "update",
                &last_untyped_id,
                "--transition-to",
                first_typed_id,
            ])
            .await;
        assert_ok(
            world,
            &format!("failed to link '{}' to typed steps", last_untyped.name),
        );
    }

    world.track_workflow(wf_id);
}

#[given("I assign the workflow to the task")]
async fn given_assign_workflow_to_task(world: &mut SmokeWorld) {
    let task_id = world.task_id.as_ref().expect("no task ID").clone();
    let wf_id = world.workflow_id.as_ref().expect("no workflow ID").clone();
    world
        .run_vtb(&["workflow", "assign", &task_id, &wf_id])
        .await;
    assert_ok(world, "failed to assign workflow");
    let project_id = world.env["VTB_PROJECT_ID"].clone();
    world.start_daemon(&project_id).await;
    world.lifecycle_task_id = Some(task_id);
}

#[given(expr = "I create a task with:")]
async fn given_create_task_with_table(world: &mut SmokeWorld, step: &cucumber::gherkin::Step) {
    crate::steps::task::do_create_task(world, step).await;
    assert_ok(world, "failed to create fixture task");
}

#[given(expr = "I run depend {string} --on {string}")]
async fn given_run_depend(world: &mut SmokeWorld, task_ref: String, blocker_ref: String) {
    crate::steps::dependencies::do_run_depend(world, task_ref, blocker_ref).await;
}

#[given(expr = "I archive the task")]
async fn given_archive_current_task(world: &mut SmokeWorld) {
    let task_id = world.task_id.as_ref().expect("no task ID").clone();
    world.run_vtb(&["archive", &task_id]).await;
    assert_ok(world, "failed to archive task");
}

#[given(expr = "I archive task {string}")]
async fn given_archive_task_by_ref(world: &mut SmokeWorld, task_ref: String) {
    let task_id = world.resolve_vars(&task_ref);
    world.run_vtb(&["archive", &task_id]).await;
    assert_ok(world, "failed to archive task");
}

#[given(expr = "I run depend {string} --on the lifecycle task")]
async fn given_run_depend_on_lifecycle_task(world: &mut SmokeWorld, task_ref: String) {
    let task_id = world.resolve_vars(&task_ref);
    let lifecycle_id = world
        .lifecycle_task_id
        .as_ref()
        .expect("no lifecycle task ID")
        .clone();
    world
        .run_vtb(&["depend", &task_id, "--on", &lifecycle_id])
        .await;
    assert_ok(world, "failed to create dependency on lifecycle task");
}
