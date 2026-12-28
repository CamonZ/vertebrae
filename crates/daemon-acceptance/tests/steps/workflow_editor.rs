//! Workflow editor requests sent over the local API and read back by the CLI.

use std::collections::BTreeMap;

use cucumber::gherkin::Step as GherkinStep;
use cucumber::{given, then, when};
use serde_json::Value;
use vertebrae_core::{CreateWorkflowOptions, StepHarness, StepType};
use vertebrae_daemon::local_server::{
    CreateStepRequest, CreateWorkflowRequest, LocalServerRequest, LocalServerResult,
    UpdateStepRequest, UpdateWorkflowRequest,
};

use crate::DaemonWorld;
use crate::steps::hierarchy::create_task;
use crate::steps::local_api::ok;
use crate::steps::setup::create_project;
use crate::support::local_api::LocalApiError;

fn names(list: &str) -> Vec<&str> {
    list.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect()
}

fn some_text(text: &str) -> Option<String> {
    Some(text.to_owned()).filter(|text| !text.is_empty())
}

/// The table's rows without its header.
fn rows(step: &GherkinStep) -> Vec<Vec<String>> {
    let table = step.table.as_ref().expect("the step has a table");
    table.rows.iter().skip(1).cloned().collect()
}

fn array(value: &Value) -> &[Value] {
    value.as_array().expect("a JSON array")
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn missing_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn workflow_id(world: &DaemonWorld, name: &str) -> String {
    world.fixture_ids[&format!("workflow {name}")].clone()
}

fn step_id(world: &DaemonWorld, name: &str) -> String {
    world.fixture_ids[&format!("step {name}")].clone()
}

/// Name an ID the CLI returned, for readable comparisons.
fn step_name(world: &DaemonWorld, id: &str) -> String {
    world
        .fixture_ids
        .iter()
        .find_map(|(key, known)| key.strip_prefix("step ").filter(|_| known == id))
        .unwrap_or(id)
        .to_owned()
}

fn new_step(workflow_id: &str, name: &str, order: usize) -> CreateStepRequest {
    CreateStepRequest {
        workflow_id: crate::id(workflow_id),
        name: name.to_owned(),
        goal: None,
        order: i32::try_from(order).expect("a small step order"),
        transitions_to: Vec::new(),
        transition_sessions: BTreeMap::new(),
        step_type: StepType::LlmInference,
        harness: Some(StepHarness::Claude),
        config: None,
        persistence_options: None,
    }
}

fn harness(name: &str) -> StepHarness {
    serde_json::from_value(name.into()).expect("a step harness")
}

fn route(
    from: String,
    to: String,
    label: &str,
    target_step_id: Option<String>,
) -> LocalServerRequest {
    LocalServerRequest::CreateWorkflowTransition {
        from_workflow_id: from,
        to_workflow_id: to,
        label: some_text(label),
        target_step_id,
    }
}

async fn send(world: &mut DaemonWorld, request: LocalServerRequest) -> LocalServerResult {
    ok(world.local_api.client().rpc(request).await)
}

async fn cli(world: &mut DaemonWorld, args: &[&str]) -> Value {
    let output = world.run_vtb_json(args).await;
    world.assert_vtb_ok(&args.join(" "));
    output.expect("vtb prints JSON")
}

async fn update_workflow(world: &mut DaemonWorld, name: &str, request: UpdateWorkflowRequest) {
    let workflow_id = workflow_id(world, name);
    let request = LocalServerRequest::UpdateWorkflow {
        workflow_id,
        request,
    };
    let result = send(world, request).await;
    assert!(matches!(result, LocalServerResult::Workflow(_)));
}

async fn update_step(world: &mut DaemonWorld, name: &str, request: UpdateStepRequest) {
    let step_id = step_id(world, name);
    let result = send(world, LocalServerRequest::UpdateStep { step_id, request }).await;
    assert!(matches!(result, LocalServerResult::Step(Some(_))));
}

async fn add_steps(world: &mut DaemonWorld, workflow: &str, steps: &[(&str, StepHarness)]) {
    let workflow_id = workflow_id(world, workflow);
    for (order, (name, harness)) in steps.iter().enumerate() {
        let options = CreateStepRequest {
            harness: Some(*harness),
            ..new_step(&workflow_id, name, order)
        };
        let result = send(world, LocalServerRequest::CreateStep { options }).await;
        let LocalServerResult::CreatedStep(created) = result else {
            panic!("CreateStep did not return the step");
        };
        let id = created.id.expect("the created step has an ID").to_string();
        world.fixture_ids.insert(format!("step {name}"), id);
    }
}

#[when(expr = "I create the workflow {string} in factory {string} through the local API")]
pub async fn create_workflow(world: &mut DaemonWorld, name: String, factory: String) {
    let request = CreateWorkflowRequest {
        name: name.clone(),
        factory_name: some_text(&factory),
        ..Default::default()
    };
    let result = send(world, LocalServerRequest::CreateWorkflow { request }).await;
    let LocalServerResult::Workflow(workflow) = result else {
        panic!("CreateWorkflow did not return the workflow");
    };
    let id = workflow
        .id
        .expect("the created workflow has an ID")
        .to_string();
    world.created_workflow_ids.push(id.clone());
    world.fixture_ids.insert(format!("workflow {name}"), id);
}

#[when(expr = "I create the workflow {string} with the steps {string} through the local API")]
pub async fn create_workflow_with_steps(world: &mut DaemonWorld, name: String, steps: String) {
    create_workflow(world, name.clone(), String::new()).await;
    let steps: Vec<_> = names(&steps)
        .into_iter()
        .map(|step| (step, StepHarness::Claude))
        .collect();
    add_steps(world, &name, &steps).await;
}

#[when(expr = "I add these steps to the workflow {string} through the local API:")]
pub async fn add_listed_steps(world: &mut DaemonWorld, workflow: String, step: &GherkinStep) {
    let rows = rows(step);
    let steps: Vec<_> = rows
        .iter()
        .map(|row| (row[0].as_str(), harness(&row[1])))
        .collect();
    add_steps(world, &workflow, &steps).await;
}

#[when(expr = "I move the workflow {string} to factory {string} through the local API")]
pub async fn set_factory(world: &mut DaemonWorld, name: String, factory: String) {
    let request = UpdateWorkflowRequest {
        factory_name: Some(factory),
        ..Default::default()
    };
    update_workflow(world, &name, request).await;
}

#[when(expr = "I clear the factory of the workflow {string} through the local API")]
pub async fn clear_factory(world: &mut DaemonWorld, name: String) {
    let request = UpdateWorkflowRequest {
        clear_factory_name: true,
        ..Default::default()
    };
    update_workflow(world, &name, request).await;
}

#[when(expr = "I rename the workflow {string} to {string} through the local API")]
pub async fn rename_workflow(world: &mut DaemonWorld, name: String, new_name: String) {
    let request = UpdateWorkflowRequest {
        name: Some(new_name.clone()),
        ..Default::default()
    };
    update_workflow(world, &name, request).await;
    let id = workflow_id(world, &name);
    world.fixture_ids.insert(format!("workflow {new_name}"), id);
}

#[when(expr = "I change the harness of the step {string} to {string} through the local API")]
pub async fn change_harness(world: &mut DaemonWorld, name: String, new_harness: String) {
    let request = UpdateStepRequest {
        harness: Some(harness(&new_harness)),
        ..Default::default()
    };
    update_step(world, &name, request).await;
}

/// The editor saves a move as one order update per step, sent together.
#[when(expr = "I reorder the steps to {string} with overlapping local API requests")]
pub async fn reorder_steps(world: &mut DaemonWorld, order: String) {
    let mut sent = Vec::new();
    for (order, name) in (0..).zip(names(&order)) {
        let request = LocalServerRequest::UpdateStep {
            step_id: step_id(world, name),
            request: UpdateStepRequest {
                order: Some(order),
                ..Default::default()
            },
        };
        sent.push(ok(world.local_api.client().send_rpc(request).await));
    }
    for id in sent {
        ok(world.local_api.client().reply(id).await);
    }
}

#[when(expr = "I set the transitions of the step {string} to {string} through the local API")]
pub async fn set_transitions(world: &mut DaemonWorld, name: String, targets: String) {
    let targets = names(&targets)
        .into_iter()
        .map(|target| crate::id(&step_id(world, target)))
        .collect();
    let request = UpdateStepRequest {
        transitions_to: Some(targets),
        ..Default::default()
    };
    update_step(world, &name, request).await;
}

#[when(expr = "I add a route from {string} to {string} through the local API")]
pub async fn add_route(world: &mut DaemonWorld, from: String, to: String) {
    let request = route(workflow_id(world, &from), workflow_id(world, &to), "", None);
    send(world, request).await;
}

#[when(
    expr = "I add a route labelled {string} from {string} to the step {string} of {string} through the local API"
)]
pub async fn add_route_to_step(
    world: &mut DaemonWorld,
    label: String,
    from: String,
    target_step: String,
    to: String,
) {
    let target = Some(step_id(world, &target_step));
    let request = route(
        workflow_id(world, &from),
        workflow_id(world, &to),
        &label,
        target,
    );
    send(world, request).await;
}

#[when(expr = "I remove the route from {string} to {string} through the local API")]
pub async fn remove_route(world: &mut DaemonWorld, from: String, to: String) {
    let request = LocalServerRequest::DeleteWorkflowTransition {
        from_workflow_id: workflow_id(world, &from),
        to_workflow_id: workflow_id(world, &to),
    };
    send(world, request).await;
}

#[when(expr = "I delete the workflow {string} through the local API")]
pub async fn delete_workflow(world: &mut DaemonWorld, name: String) {
    let workflow_id = workflow_id(world, &name);
    send(world, LocalServerRequest::DeleteWorkflow { workflow_id }).await;
}

#[when(expr = "I create {int} tasks in the workflow {string} via the CLI")]
pub async fn create_tasks(world: &mut DaemonWorld, count: usize, workflow: String) {
    let workflow_id = workflow_id(world, &workflow);
    for number in 0..count {
        let task_id = create_task(world, &format!("{workflow} task {number}"), None).await;
        world.assign_workflow(&task_id, &workflow_id).await;
    }
}

#[when(expr = "I delete the tasks of the workflow {string} via the CLI")]
pub async fn delete_tasks(world: &mut DaemonWorld, workflow: String) {
    for id in cli_task_ids(world, &workflow).await {
        world
            .run_vtb_ok(&["delete", &id, "--force"], "vtb delete")
            .await;
        world.created_task_ids.retain(|created| *created != id);
    }
}

#[given(expr = "another project has the workflow {string}")]
#[when(expr = "another project has the workflow {string}")]
pub async fn workflow_in_another_project(world: &mut DaemonWorld, name: String) {
    let project_id = create_project(world).await;
    let client = crate::graphql_client_for(&world.sacrum_url, &world.sacrum_token, &project_id);
    let id = client
        .create_workflow(CreateWorkflowOptions::new(&name, Vec::new()))
        .await
        .expect("create a workflow in another project")
        .to_string();
    world.created_workflow_ids.push(id.clone());
    world.fixture_ids.insert(format!("workflow {name}"), id);
}

#[then(expr = "the CLI shows the workflow {string} in factory {string}")]
pub async fn cli_shows_factory(world: &mut DaemonWorld, name: String, factory: String) {
    let id = workflow_id(world, &name);
    let workflow = cli(world, &["workflow", "show", &id]).await;
    assert_eq!(workflow["name"], name.as_str());
    assert_eq!(
        workflow["factory_name"].as_str(),
        some_text(&factory).as_deref()
    );
}

#[then(expr = "the CLI lists these steps in the workflow {string}:")]
pub async fn cli_lists_steps(world: &mut DaemonWorld, workflow: String, step: &GherkinStep) {
    let id = workflow_id(world, &workflow);
    let steps = cli(world, &["step", "list", &id]).await;
    let listed: Vec<_> = array(&steps)
        .iter()
        .map(|step| {
            vec![
                text(&step["name"]).to_owned(),
                text(&step["harness"]).to_owned(),
            ]
        })
        .collect();
    assert_eq!(listed, rows(step), "steps of {workflow}");
}

#[then(expr = "the CLI shows the step {string} leading to {string}")]
pub async fn cli_shows_transitions(world: &mut DaemonWorld, name: String, expected: String) {
    let id = step_id(world, &name);
    let step = cli(world, &["step", "show", &id]).await;
    let mut targets: Vec<_> = array(&step["transitions_to"])
        .iter()
        .map(|target| step_name(world, text(target)))
        .collect();
    targets.sort();
    assert_eq!(targets, names(&expected), "transitions of {name}");
}

async fn cli_routes(world: &mut DaemonWorld, workflow: &str) -> Vec<Vec<String>> {
    let id = workflow_id(world, workflow);
    let routes = cli(
        world,
        &["workflow", "transition", "list", "--workflow-id", &id],
    )
    .await;
    let workflows = cli(world, &["workflow", "list"]).await;
    let mut listed: Vec<_> = array(&routes)
        .iter()
        .map(|route| {
            let target = array(&workflows)
                .iter()
                .find(|workflow| workflow["id"] == route["to_workflow"])
                .expect("the CLI lists the route's destination");
            vec![
                text(&target["name"]).to_owned(),
                text(&route["label"]).to_owned(),
                step_name(world, text(&route["target_step"])),
            ]
        })
        .collect();
    listed.sort();
    listed
}

#[then(expr = "the CLI lists these routes from the workflow {string}:")]
pub async fn cli_lists_routes(world: &mut DaemonWorld, workflow: String, step: &GherkinStep) {
    assert_eq!(cli_routes(world, &workflow).await, rows(step));
}

#[then(expr = "the CLI lists no routes from the workflow {string}")]
pub async fn cli_lists_no_routes(world: &mut DaemonWorld, workflow: String) {
    assert!(cli_routes(world, &workflow).await.is_empty());
}

#[then("the CLI lists no routes in the project")]
pub async fn cli_lists_no_project_routes(world: &mut DaemonWorld) {
    let routes = cli(world, &["workflow", "transition", "list"]).await;
    assert!(array(&routes).is_empty(), "{routes}");
}

#[then(expr = "the CLI lists the workflow {string} but not {string}")]
pub async fn cli_lists_one_not_other(world: &mut DaemonWorld, kept: String, deleted: String) {
    let workflows = cli(world, &["workflow", "list"]).await;
    let listed: Vec<_> = array(&workflows)
        .iter()
        .map(|workflow| text(&workflow["name"]))
        .collect();
    assert!(listed.contains(&kept.as_str()), "{listed:?}");
    assert!(!listed.contains(&deleted.as_str()), "{listed:?}");
}

async fn cli_task_ids(world: &mut DaemonWorld, workflow: &str) -> Vec<String> {
    let id = workflow_id(world, workflow);
    let tasks = cli(world, &["list", "--workflow", &id]).await;
    array(&tasks)
        .iter()
        .map(|task| text(&task["id"]).to_owned())
        .collect()
}

/// The delete confirmation counts the tasks `GetWorkflowWithTasks` returns.
#[then(expr = "the local API and the CLI both count {int} tasks in the workflow {string}")]
pub async fn task_counts_agree(world: &mut DaemonWorld, expected: usize, workflow: String) {
    let workflow_id = workflow_id(world, &workflow);
    let result = send(
        world,
        LocalServerRequest::GetWorkflowWithTasks { workflow_id },
    )
    .await;
    let LocalServerResult::WorkflowWithTasks(bundle) = result else {
        panic!("GetWorkflowWithTasks did not return the workflow");
    };
    let mut counted: Vec<_> = bundle
        .tasks
        .iter()
        .map(|task| task.id.to_string())
        .collect();
    let mut listed = cli_task_ids(world, &workflow).await;
    counted.sort();
    listed.sort();
    assert_eq!(counted, listed, "tasks of {workflow}");
    assert_eq!(counted.len(), expected, "task count of {workflow}");
}

/// Everything the editor can change, as the CLI reads it.
async fn cli_snapshot(world: &mut DaemonWorld) -> Vec<Value> {
    let workflows = cli(world, &["workflow", "list"]).await;
    let mut snapshot = vec![cli(world, &["workflow", "transition", "list"]).await];
    for workflow in array(&workflows) {
        snapshot.push(cli(world, &["step", "list", text(&workflow["id"])]).await);
    }
    snapshot.push(workflows);
    snapshot
}

fn invalid_request(world: &DaemonWorld, description: &str) -> LocalServerRequest {
    let workflow = |name: &str| workflow_id(world, name);
    let connect = |target: &str| LocalServerRequest::UpdateStep {
        step_id: step_id(world, "Plan"),
        request: UpdateStepRequest {
            transitions_to: Some(vec![crate::id(target)]),
            ..Default::default()
        },
    };
    let rename = |workflow_id: String| LocalServerRequest::UpdateWorkflow {
        workflow_id,
        request: UpdateWorkflowRequest {
            name: Some("Renamed".to_owned()),
            ..Default::default()
        },
    };

    match description {
        "connect Plan to a step of Foreign" => connect(&step_id(world, "Elsewhere")),
        "connect Plan to a missing step" => connect(&missing_id()),
        "add a step connected to Foreign" => LocalServerRequest::CreateStep {
            options: CreateStepRequest {
                transitions_to: vec![crate::id(&step_id(world, "Elsewhere"))],
                ..new_step(&workflow("Source"), "Rejected", 2)
            },
        },
        "add a step to a missing workflow" => LocalServerRequest::CreateStep {
            options: new_step(&missing_id(), "Rejected", 0),
        },
        "update a missing step" => LocalServerRequest::UpdateStep {
            step_id: missing_id(),
            request: UpdateStepRequest {
                order: Some(5),
                ..Default::default()
            },
        },
        "update a missing workflow" => rename(missing_id()),
        "update a workflow with a malformed ID" => rename("not-an-id".to_owned()),
        "delete a missing workflow" => LocalServerRequest::DeleteWorkflow {
            workflow_id: missing_id(),
        },
        "route Source to a missing workflow" => route(workflow("Source"), missing_id(), "", None),
        "route Source to Outside" => route(workflow("Source"), workflow("Outside"), "", None),
        "route Foreign to a missing step" => route(
            workflow("Foreign"),
            workflow("Source"),
            "",
            Some(missing_id()),
        ),
        "route Source to Foreign again" => route(workflow("Source"), workflow("Foreign"), "", None),
        "remove a route Foreign does not have" => LocalServerRequest::DeleteWorkflowTransition {
            from_workflow_id: workflow("Foreign"),
            to_workflow_id: workflow("Source"),
        },
        other => panic!("unknown invalid request {other:?}"),
    }
}

#[then("the local API refuses these requests and the CLI sees no change:")]
pub async fn refuses_invalid_references(world: &mut DaemonWorld, step: &GherkinStep) {
    let before = cli_snapshot(world).await;
    let mut unexpected = Vec::new();
    for row in rows(step) {
        let [description, code, message] = row.as_slice() else {
            panic!("expected a request, a code and a message: {row:?}");
        };
        let request = invalid_request(world, description);
        match world.local_api.client().rpc(request).await {
            Err(LocalApiError::Rpc {
                code: actual,
                message: reason,
            }) if actual == *code && reason.contains(message) => {}
            Err(error) => unexpected.push(format!("{description}: {error}")),
            Ok(_) => unexpected.push(format!("{description}: accepted")),
        }
        assert_eq!(cli_snapshot(world).await, before, "after: {description}");
    }
    assert!(unexpected.is_empty(), "{}", unexpected.join("\n"));
}
