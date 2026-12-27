//! Changes made after subscribing, matched to their events and to fresh reads.

use std::collections::HashMap;

use cucumber::{given, then, when};
use serde::de::DeserializeOwned;
use serde_json::Value;
use vertebrae_core::{Task, TaskRunStatus};
use vertebrae_daemon::local_server::{
    LocalServerRequest, LocalServerResult, PipelineSummaryDto, WsEventPayload,
};
use vertebrae_sacrum_realtime::RealtimeUpdate;
use vertebrae_sacrum_realtime::client::ConnectionState;
use vertebrae_sacrum_realtime::types::{
    StepChangeType, StepChangedPayload, TaskChangeType, TaskChangedPayload, TaskRunChangedPayload,
    TaskRunControlsPayload, TaskStepChangedPayload, WorkflowChangeType, WorkflowChangedPayload,
};

use crate::DaemonWorld;
use crate::steps::local_api::{EVENT_LIMIT, ok, project_id};
use crate::steps::setup::{configured_daemon_environment, create_project_and_daemon};
use crate::support::local_api::{LocalApiError, projected};
use crate::support::sacrum_link::SacrumLink;

#[derive(Default)]
pub struct RealtimeState {
    /// What the last change set, so events and reads can be told from older ones.
    task_title: String,
    workflow_name: String,
    kanban_column: String,
    step_name: String,
    /// Step IDs by the name a scenario gave them.
    steps: HashMap<String, String>,
    run_id: Option<String>,
    link: Option<SacrumLink>,
    projects: Vec<ProjectEntities>,
}

/// One project with entities named like those of the other.
#[derive(Clone, Default)]
struct ProjectEntities {
    project_id: String,
    workflow_id: String,
    task_id: String,
    title: String,
}

fn unique(prefix: &str) -> String {
    format!("{prefix}-{}", uuid::Uuid::new_v4().simple())
}

fn task_id(world: &DaemonWorld) -> String {
    world.task_id.clone().expect("task created")
}

fn workflow_id(world: &DaemonWorld) -> String {
    world.workflow_id.clone().expect("workflow created")
}

fn step_id(world: &DaemonWorld) -> String {
    world.step_id.clone().expect("step created")
}

/// Wait for the first `name` event that `matches` accepts.
async fn wait_for<T: DeserializeOwned>(
    world: &mut DaemonWorld,
    name: &str,
    entity: &str,
    matches: impl Fn(&T) -> bool,
) -> T {
    ok(world
        .local_api
        .client()
        .wait_for_event(&format!("{name} for {entity}"), EVENT_LIMIT, |event| {
            projected::<T>(event, name).filter(&matches)
        })
        .await)
}

async fn wait_for_task(world: &mut DaemonWorld, change_type: TaskChangeType) -> TaskChangedPayload {
    let (project_id, task_id) = (project_id(world), task_id(world));
    let title = world.realtime.task_title.clone();
    wait_for(
        world,
        "task-changed-event",
        &task_id,
        |change: &TaskChangedPayload| {
            change.scope.project_id == project_id
                && change.task_id == task_id
                && change.change_type == change_type
                && change.task.as_ref().is_none_or(|task| task.title == title)
        },
    )
    .await
}

async fn read(world: &mut DaemonWorld, request: LocalServerRequest) -> LocalServerResult {
    ok(world.local_api.client().rpc(request).await)
}

/// The daemon must report the entity missing, not fail for another reason.
async fn assert_not_found(world: &mut DaemonWorld, request: LocalServerRequest) {
    match world.local_api.client().rpc(request).await {
        Err(LocalApiError::Rpc { message, .. }) if message.contains("not_found") => {}
        Err(error) => panic!("expected a missing entity: {error}"),
        Ok(_) => panic!("the daemon still returns a deleted entity"),
    }
}

async fn assert_cli_not_found(world: &mut DaemonWorld, args: &[&str]) {
    world.run_vtb(args).await;
    assert_ne!(world.last_exit_code, 0, "vtb {args:?} found the entity");
    assert!(
        world.last_stderr.to_lowercase().contains("not found"),
        "vtb {args:?} failed for another reason: {}",
        world.last_stderr
    );
}

async fn cli_json(world: &mut DaemonWorld, args: &[&str]) -> Value {
    let value = world.run_vtb_json(args).await;
    world.assert_vtb_ok(&format!("vtb {args:?}"));
    value.expect("vtb printed JSON")
}

async fn list_tasks(world: &mut DaemonWorld) -> Vec<Task> {
    let LocalServerResult::Tasks(tasks) = read(world, LocalServerRequest::ListTasks).await else {
        panic!("ListTasks did not return tasks");
    };
    tasks
}

async fn pipeline(world: &mut DaemonWorld) -> PipelineSummaryDto {
    let LocalServerResult::PipelineSummary(summary) =
        read(world, LocalServerRequest::GetPipelineSummary).await
    else {
        panic!("GetPipelineSummary did not return a summary");
    };
    summary
}

/// `(tasks, active runs)` the daemon's pipeline summary counts at `step_id`.
async fn step_counts(world: &mut DaemonWorld, step_id: &str) -> (i32, i32) {
    let summary = pipeline(world).await;
    let step = summary
        .workflows
        .iter()
        .flat_map(|workflow| &workflow.workflow_steps)
        .find(|step| step.id == step_id)
        .unwrap_or_else(|| panic!("step {step_id} is missing from the pipeline summary"));
    let counts = &step.task_counts;
    (counts.epic + counts.ticket + counts.task, step.active_count)
}

/// The task has the last title in the daemon's detail and list and in the CLI.
async fn assert_task_reads(world: &mut DaemonWorld) -> Task {
    let task_id = task_id(world);
    let title = world.realtime.task_title.clone();
    let request = LocalServerRequest::GetTask {
        task_id: task_id.clone(),
    };
    let LocalServerResult::Task(task) = read(world, request).await else {
        panic!("GetTask did not return a task");
    };
    assert_eq!(task.title, title, "GetTask");
    let titles: Vec<_> = list_tasks(world)
        .await
        .into_iter()
        .filter(|task| task.id.to_string() == task_id)
        .map(|task| task.title)
        .collect();
    assert_eq!(titles, std::slice::from_ref(&title), "ListTasks");
    assert_eq!(cli_json(world, &["show", &task_id]).await["title"], title);
    task
}

async fn create_task_in_workflow(world: &mut DaemonWorld, title: &str, workflow_id: &str) {
    world
        .run_vtb_ok(&["add", title, "--workflow", workflow_id], "task add")
        .await;
    let task_id = world
        .last_stdout
        .trim()
        .strip_prefix("Created task: ")
        .unwrap_or_else(|| panic!("unexpected task output: {}", world.last_stdout))
        .to_string();
    world.created_task_ids.push(task_id.clone());
    world.task_id = Some(task_id);
}

/// The ID that `vtb workflow add` just printed.
fn created_workflow_id(world: &DaemonWorld) -> String {
    world
        .last_stdout
        .trim()
        .strip_prefix("Created workflow: ")
        .unwrap_or_else(|| panic!("unexpected workflow output: {}", world.last_stdout))
        .to_string()
}

/// Point the CLI, and the steps that name a project, at `project_id`.
fn select_cli_project(world: &mut DaemonWorld, project_id: &str) {
    world.project_id = Some(project_id.to_string());
    world
        .env
        .insert("VTB_PROJECT_ID".to_string(), project_id.to_string());
}

#[given(expr = "a workflow with the steps {string} and {string}")]
pub async fn workflow_with_steps(world: &mut DaemonWorld, first: String, second: String) {
    let workflow_id = world.create_workflow("realtime", &[]).await;
    for (order, name) in ["0", "1"].into_iter().zip([first, second]) {
        let step_id = world
            .add_step_ok(
                &workflow_id,
                &name,
                &["--harness", "claude", "--order", order],
            )
            .await;
        world.realtime.steps.insert(name, step_id);
    }
    world.workflow_id = Some(workflow_id);
}

#[given("a daemon that reaches Sacrum over a link I can cut")]
pub async fn daemon_with_link(world: &mut DaemonWorld) {
    let link = SacrumLink::open(&world.sacrum_url).await;
    world.daemon_sacrum_url = Some(link.url());
    world.realtime.link = Some(link);
    world.daemon_has_account_token = true;
    configured_daemon_environment(world).await;
}

#[given("a daemon that serves two projects")]
pub async fn daemon_with_two_projects(world: &mut DaemonWorld) {
    world.daemon_has_account_token = true;
    let (daemon_id, enrollment_token, first) = create_project_and_daemon(world).await;
    let second = crate::steps::setup::create_project(world).await;
    world
        .start_standalone_daemon_with_projects(
            &daemon_id,
            &enrollment_token,
            &[(&first, "/app"), (&second, "/tmp")],
        )
        .await;
    world.wait_for_daemon_online(&daemon_id).await;
    world.realtime.projects = [first, second]
        .map(|project_id| ProjectEntities {
            project_id,
            ..Default::default()
        })
        .to_vec();
}

#[when("I create a task in the workflow via the CLI")]
pub async fn create_task(world: &mut DaemonWorld) {
    let title = unique("realtime-task");
    let workflow_id = workflow_id(world);
    create_task_in_workflow(world, &title, &workflow_id).await;
    world.realtime.task_title = title;
}

#[when("I change the task title via the CLI")]
pub async fn change_title(world: &mut DaemonWorld) {
    let title = unique("realtime-edited");
    let task_id = task_id(world);
    world
        .run_vtb_ok(&["update", &task_id, "--title", &title], "update --title")
        .await;
    world.realtime.task_title = title;
}

#[when(expr = "I move the task to {string} via the CLI")]
pub async fn move_task(world: &mut DaemonWorld, target: String) {
    let task_id = task_id(world);
    world
        .run_vtb_ok(
            &["transition-to", &task_id, &target, "--skip-validation"],
            "transition-to",
        )
        .await;
}

#[when("I delete the task via the CLI")]
pub async fn delete_task_with_cli(world: &mut DaemonWorld) {
    let task_id = task_id(world);
    world
        .run_vtb_ok(&["delete", &task_id, "--force"], "delete")
        .await;
}

#[when("I delete the task through the local API")]
pub async fn delete_task_with_local_api(world: &mut DaemonWorld) {
    let request = LocalServerRequest::DeleteTask {
        task_id: task_id(world),
        cascade: false,
    };
    assert!(matches!(
        read(world, request).await,
        LocalServerResult::Unit
    ));
}

#[then(expr = "a task {string} event carries the task as fresh reads return it")]
pub async fn task_event_matches_reads(world: &mut DaemonWorld, change: String) {
    let change_type = match change.as_str() {
        "Created" => TaskChangeType::Created,
        "Updated" => TaskChangeType::Updated,
        other => panic!("no task content in a {other:?} event"),
    };
    let event = wait_for_task(world, change_type).await;
    let task = event.task.expect("the event carries the task");
    assert_eq!(task.title, world.realtime.task_title);
    assert_eq!(event.workflow_id, world.workflow_id);
    let read = assert_task_reads(world).await;
    // Pipeline counts are bucketed by these, so they must agree with a read.
    assert_eq!(
        (event.current_step_id, event.level, event.archived),
        (
            read.current_step_id.map(|id| id.to_string()),
            Some(read.level),
            Some(read.archived),
        )
    );
}

#[then(expr = "a task move event goes from {string} to {string}")]
pub async fn task_moved(world: &mut DaemonWorld, from: String, to: String) {
    let (project_id, task_id) = (project_id(world), task_id(world));
    let event = wait_for(
        world,
        "task-step-changed-event",
        &task_id,
        |change: &TaskStepChangedPayload| {
            change.scope.project_id == project_id
                && change.task_id == task_id
                && change.from_step_id.is_some()
        },
    )
    .await;
    let steps = &world.realtime.steps;
    assert_eq!(event.from_step_id.as_ref(), Some(&steps[&from]));
    assert_eq!(event.to_step_id.as_ref(), Some(&steps[&to]));
    assert_eq!(Some(event.workflow_id), world.workflow_id);
}

#[then(expr = "a task {string} event arrives and fresh reads no longer find the task")]
pub async fn task_is_gone(world: &mut DaemonWorld, change: String) {
    assert_eq!(change, "Deleted");
    wait_for_task(world, TaskChangeType::Deleted).await;
    let task_id = task_id(world);
    let request = LocalServerRequest::GetTask {
        task_id: task_id.clone(),
    };
    assert_not_found(world, request).await;
    let tasks = list_tasks(world).await;
    assert!(tasks.iter().all(|task| task.id.to_string() != task_id));
    assert_cli_not_found(world, &["show", &task_id]).await;
}

#[then(expr = "the pipeline counts {int} task(s) at {string} and {int} at {string}")]
pub async fn pipeline_counts_tasks(
    world: &mut DaemonWorld,
    first_count: i32,
    first: String,
    second_count: i32,
    second: String,
) {
    for (name, expected) in [(first, first_count), (second, second_count)] {
        let step_id = world.realtime.steps[&name].clone();
        let (tasks, _) = step_counts(world, &step_id).await;
        assert_eq!(tasks, expected, "tasks at {name}");
    }
}

#[when("I create a workflow with a kanban column via the CLI")]
pub async fn create_workflow(world: &mut DaemonWorld) {
    let (name, column) = (unique("realtime-workflow"), unique("column"));
    world
        .run_vtb_ok(
            &["workflow", "add", &name, "--kanban-column", &column],
            "workflow add",
        )
        .await;
    let workflow_id = created_workflow_id(world);
    world.created_workflow_ids.push(workflow_id.clone());
    world.workflow_id = Some(workflow_id);
    world.realtime.workflow_name = name;
    world.realtime.kanban_column = column;
}

#[when("I change the workflow name and kanban column via the CLI")]
pub async fn change_workflow(world: &mut DaemonWorld) {
    let (name, column) = (unique("realtime-renamed"), unique("column"));
    let workflow_id = workflow_id(world);
    world
        .run_vtb_ok(
            &[
                "workflow",
                "update",
                &workflow_id,
                "--name",
                &name,
                "--kanban-column",
                &column,
            ],
            "workflow update",
        )
        .await;
    world.realtime.workflow_name = name;
    world.realtime.kanban_column = column;
}

#[when("I delete the workflow via the CLI")]
pub async fn delete_workflow(world: &mut DaemonWorld) {
    let workflow_id = workflow_id(world);
    world
        .run_vtb_ok(&["workflow", "delete", &workflow_id], "workflow delete")
        .await;
}

async fn wait_for_workflow(
    world: &mut DaemonWorld,
    change_type: WorkflowChangeType,
) -> WorkflowChangedPayload {
    let (project_id, workflow_id) = (project_id(world), workflow_id(world));
    let name = world.realtime.workflow_name.clone();
    wait_for(
        world,
        "workflow-changed-event",
        &workflow_id,
        |change: &WorkflowChangedPayload| {
            change.scope.project_id == project_id
                && change.workflow_id == workflow_id
                && change.change_type == change_type
                && change.workflow.as_ref().is_none_or(|w| w.name == name)
        },
    )
    .await
}

#[then(expr = "a workflow {string} event carries the workflow as fresh reads return it")]
pub async fn workflow_event_matches_reads(world: &mut DaemonWorld, change: String) {
    let change_type = match change.as_str() {
        "Created" => WorkflowChangeType::Created,
        "Updated" => WorkflowChangeType::Updated,
        other => panic!("no workflow content in a {other:?} event"),
    };
    let event = wait_for_workflow(world, change_type).await;
    let workflow_id = workflow_id(world);
    let name = world.realtime.workflow_name.clone();
    let column = Some(world.realtime.kanban_column.clone());
    let carried = event.workflow.expect("the event carries the workflow");
    assert_eq!((&carried.name, &carried.kanban_column), (&name, &column));

    let request = LocalServerRequest::GetWorkflow {
        workflow_id: workflow_id.clone(),
    };
    let LocalServerResult::Workflow(workflow) = read(world, request).await else {
        panic!("GetWorkflow did not return a workflow");
    };
    assert_eq!((&workflow.name, &workflow.kanban_column), (&name, &column));
    let summary = pipeline(world).await;
    let entry = summary
        .workflows
        .iter()
        .find(|workflow| workflow.id == workflow_id)
        .expect("the pipeline summary lists the workflow");
    assert_eq!((&entry.name, &entry.kanban_column), (&name, &column));
    let shown = cli_json(world, &["workflow", "show", &workflow_id]).await;
    assert_eq!(shown["name"], name);
    assert_eq!(shown["kanban_column"].as_str(), column.as_deref());
}

#[then(expr = "a workflow {string} event arrives and fresh reads no longer find the workflow")]
pub async fn workflow_is_gone(world: &mut DaemonWorld, change: String) {
    assert_eq!(change, "Deleted");
    wait_for_workflow(world, WorkflowChangeType::Deleted).await;
    let workflow_id = workflow_id(world);
    let request = LocalServerRequest::GetWorkflow {
        workflow_id: workflow_id.clone(),
    };
    assert_not_found(world, request).await;
    let summary = pipeline(world).await;
    assert!(summary.workflows.iter().all(|w| w.id != workflow_id));
    assert_cli_not_found(world, &["workflow", "show", &workflow_id]).await;
}

#[when("I add a step to the workflow via the CLI")]
pub async fn add_step(world: &mut DaemonWorld) {
    let name = unique("realtime-step");
    let workflow_id = workflow_id(world);
    let step_id = world
        .add_step_ok(&workflow_id, &name, &["--harness", "claude"])
        .await;
    world.step_id = Some(step_id);
    world.realtime.step_name = name;
}

#[when("I rename the step via the CLI")]
pub async fn rename_step(world: &mut DaemonWorld) {
    let name = unique("realtime-step-renamed");
    let step_id = step_id(world);
    world.update_step_ok(&step_id, &["--name", &name]).await;
    world.realtime.step_name = name;
}

#[when("I delete the workflow step via the CLI")]
pub async fn delete_step(world: &mut DaemonWorld) {
    let step_id = step_id(world);
    world
        .run_vtb_ok(&["step", "delete", &step_id, "--force"], "step delete")
        .await;
}

async fn wait_for_step(world: &mut DaemonWorld, change_type: StepChangeType) -> StepChangedPayload {
    let (project_id, step_id) = (project_id(world), step_id(world));
    let name = world.realtime.step_name.clone();
    let event = wait_for(
        world,
        "step-changed-event",
        &step_id,
        |change: &StepChangedPayload| {
            change.scope.project_id == project_id
                && change.step_id == step_id
                && change.change_type == change_type
                && change.step.as_ref().is_none_or(|step| step.name == name)
        },
    )
    .await;
    assert_eq!(event.workflow_id, workflow_id(world));
    event
}

/// Names the pipeline summary gives the current step, if it lists it.
async fn pipeline_step_names(world: &mut DaemonWorld) -> Vec<String> {
    let (workflow_id, step_id) = (workflow_id(world), step_id(world));
    pipeline(world)
        .await
        .workflows
        .into_iter()
        .filter(|workflow| workflow.id == workflow_id)
        .flat_map(|workflow| workflow.workflow_steps)
        .filter(|step| step.id == step_id)
        .map(|step| step.name)
        .collect()
}

#[then(expr = "a step {string} event carries the step as fresh reads return it")]
pub async fn step_event_matches_reads(world: &mut DaemonWorld, change: String) {
    let change_type = match change.as_str() {
        "Created" => StepChangeType::Created,
        "Updated" => StepChangeType::Updated,
        other => panic!("no step content in a {other:?} event"),
    };
    let event = wait_for_step(world, change_type).await;
    let step_id = step_id(world);
    let name = world.realtime.step_name.clone();
    assert_eq!(event.step.expect("the event carries the step").name, name);

    let request = LocalServerRequest::GetStep {
        step_id: step_id.clone(),
    };
    let LocalServerResult::Step(Some(step)) = read(world, request).await else {
        panic!("GetStep did not return the step");
    };
    assert_eq!(step.name, name, "GetStep");
    assert_eq!(
        pipeline_step_names(world).await,
        std::slice::from_ref(&name)
    );
    let shown = cli_json(world, &["step", "show", &step_id]).await;
    assert_eq!(shown["name"], name);
}

#[then(expr = "a step {string} event arrives and fresh reads no longer find the step")]
pub async fn step_is_gone(world: &mut DaemonWorld, change: String) {
    assert_eq!(change, "Deleted");
    wait_for_step(world, StepChangeType::Deleted).await;
    let step_id = step_id(world);
    let request = LocalServerRequest::GetStep {
        step_id: step_id.clone(),
    };
    assert!(matches!(
        read(world, request).await,
        LocalServerResult::Step(None)
    ));
    assert!(pipeline_step_names(world).await.is_empty());
    assert_cli_not_found(world, &["step", "show", &step_id]).await;
}

#[when("I stop the TaskRun via the CLI")]
pub async fn stop_run(world: &mut DaemonWorld) {
    let task_id = task_id(world);
    world
        .run_vtb_ok(&["stop-taskrun", &task_id], "stop-taskrun")
        .await;
}

/// Wait for the current run to report `status`. The first event names the run.
async fn wait_for_run(world: &mut DaemonWorld, status: &str) -> TaskRunChangedPayload {
    let status = TaskRunStatus::parse(status).expect("a TaskRun status");
    let (project_id, task_id) = (project_id(world), task_id(world));
    let run_id = world.realtime.run_id.clone();
    let event = wait_for(
        world,
        "task-run-changed-event",
        &format!("{task_id} with status {status}"),
        |change: &TaskRunChangedPayload| {
            change.scope.project_id == project_id
                && change.task_id == task_id
                && change.status == status
                && run_id.as_ref().is_none_or(|id| *id == change.task_run_id)
        },
    )
    .await;
    world.realtime.run_id = Some(event.task_run_id.clone());
    event
}

#[then(expr = "a run event with status {string} offers to stop the run")]
pub async fn run_can_be_stopped(world: &mut DaemonWorld, status: String) {
    let event = wait_for_run(world, &status).await;
    let TaskRunControlsPayload::Present(controls) = event.run_controls else {
        panic!("the run event has no controls");
    };
    assert!(controls.stoppable && !controls.runnable, "{controls:?}");
    let active = controls.active_run.expect("the controls name the run");
    assert_eq!(active.id.to_string(), event.task_run_id);
}

#[then(expr = "a run event with status {string} offers to start a run")]
pub async fn run_can_be_started(world: &mut DaemonWorld, status: String) {
    let event = wait_for_run(world, &status).await;
    let TaskRunControlsPayload::Present(controls) = event.run_controls else {
        panic!("the run event has no controls");
    };
    assert!(controls.runnable && !controls.stoppable, "{controls:?}");
    assert!(controls.active_run.is_none(), "{controls:?}");
}

#[then(expr = "a run event with status {string} ends the run")]
pub async fn run_ended(world: &mut DaemonWorld, status: String) {
    let event = wait_for_run(world, &status).await;
    let run = event.task_run.expect("the event carries the run");
    assert!(run.ended_at.is_some(), "{run:?}");
}

#[then(expr = "fresh reads find the run {word} and {string}")]
pub async fn run_reads(world: &mut DaemonWorld, activity: String, status: String) {
    let task_id = task_id(world);
    let run_id = world.realtime.run_id.clone().expect("a run event arrived");
    let active = match activity.as_str() {
        "active" => Some(run_id.clone()),
        "ended" => None,
        other => panic!("a run is active or ended, not {other:?}"),
    };
    let request = LocalServerRequest::GetActiveRun {
        task_id: task_id.clone(),
    };
    let LocalServerResult::TaskRun(run) = read(world, request).await else {
        panic!("GetActiveRun did not return a run");
    };
    assert_eq!(run.map(|run| run.id.to_string()), active, "GetActiveRun");
    let request = LocalServerRequest::GetTaskRuns {
        task_id: task_id.clone(),
    };
    let LocalServerResult::TaskRuns(from_daemon) = read(world, request).await else {
        panic!("GetTaskRuns did not return runs");
    };
    let from_sacrum = crate::steps::stop::list_task_runs(world, &task_id).await;
    for runs in [from_daemon, from_sacrum] {
        let runs: Vec<_> = runs
            .iter()
            .map(|run| (run.id.to_string(), run.status.as_str()))
            .collect();
        assert_eq!(runs, [(run_id.clone(), status.as_str())]);
    }
}

#[then(expr = "the pipeline counts {int} active run(s) at the run step")]
pub async fn pipeline_counts_active(world: &mut DaemonWorld, expected: i32) {
    let step_id = step_id(world);
    let (_, active) = step_counts(world, &step_id).await;
    assert_eq!(active, expected, "active runs");
}

fn link(world: &DaemonWorld) -> &SacrumLink {
    world.realtime.link.as_ref().expect("the daemon has a link")
}

#[when("the link to Sacrum is cut")]
pub async fn cut_link(world: &mut DaemonWorld) {
    link(world).cut();
    ok(world
        .local_api
        .client()
        .wait_for_event("lost Sacrum connection", EVENT_LIMIT, |event| {
            let WsEventPayload::Realtime(RealtimeUpdate::StateChanged { state, .. }) = event else {
                return None;
            };
            (*state != ConnectionState::Connected).then_some(())
        })
        .await);
}

#[when("the link to Sacrum is restored")]
pub async fn restore_link(world: &mut DaemonWorld) {
    link(world).restore();
}

#[then("a resync event arrives and fresh reads return the changed task")]
pub async fn resync_then_read(world: &mut DaemonWorld) {
    ok(world
        .local_api
        .client()
        .wait_for_event("resync_required", EVENT_LIMIT, |event| {
            matches!(
                event,
                WsEventPayload::Realtime(RealtimeUpdate::ResyncRequired { .. })
            )
            .then_some(())
        })
        .await);
    assert_task_reads(world).await;
}

#[when("I disconnect from the local API")]
pub async fn disconnect(world: &mut DaemonWorld) {
    world.local_api.disconnect();
}

#[then("fresh reads return the changed task")]
pub async fn reads_return_task(world: &mut DaemonWorld) {
    assert_task_reads(world).await;
}

#[when("I create the same workflow and task in both projects via the CLI")]
pub async fn create_in_both(world: &mut DaemonWorld) {
    let (name, title) = (unique("realtime-shared"), unique("realtime-shared-task"));
    for index in 0..world.realtime.projects.len() {
        let project_id = world.realtime.projects[index].project_id.clone();
        select_cli_project(world, &project_id);
        world
            .run_vtb_ok(&["workflow", "add", &name], "workflow add")
            .await;
        let workflow_id = created_workflow_id(world);
        world
            .add_step_ok(&workflow_id, "First", &["--harness", "claude"])
            .await;
        create_task_in_workflow(world, &title, &workflow_id).await;
        let task_id = task_id(world);
        world.realtime.projects[index] = ProjectEntities {
            project_id,
            workflow_id,
            task_id,
            title: title.clone(),
        };
    }
}

#[then("each project's events name that project and its own entities")]
pub async fn events_name_project(world: &mut DaemonWorld) {
    // Entity IDs differ, so matching on the ID alone would hide a wrong scope.
    for project in world.realtime.projects.clone() {
        let workflow = wait_for(
            world,
            "workflow-changed-event",
            &project.workflow_id,
            |change: &WorkflowChangedPayload| {
                change.workflow_id == project.workflow_id
                    && change.change_type == WorkflowChangeType::Created
            },
        )
        .await;
        assert_eq!(workflow.scope.project_id, project.project_id);
        let task = wait_for(
            world,
            "task-changed-event",
            &project.task_id,
            |change: &TaskChangedPayload| {
                change.task_id == project.task_id && change.change_type == TaskChangeType::Created
            },
        )
        .await;
        assert_eq!(task.scope.project_id, project.project_id);
        assert_eq!(task.task.map(|task| task.title), Some(project.title));
    }
}

#[then("fresh reads of each project return only its own entities")]
pub async fn reads_are_separate(world: &mut DaemonWorld) {
    // Ends with the first project selected, as the next steps expect.
    for project in world.realtime.projects.clone().into_iter().rev() {
        select_daemon_project(world, &project.project_id).await;
        assert_eq!(
            task_titles(world).await,
            [(project.task_id.clone(), project.title.clone())]
        );
        let summary = pipeline(world).await;
        let own = |workflow_id: &str| summary.workflows.iter().any(|w| w.id == workflow_id);
        for other in &world.realtime.projects {
            assert_eq!(
                own(&other.workflow_id),
                other.project_id == project.project_id,
                "workflow {} in project {}",
                other.workflow_id,
                project.project_id
            );
        }
    }
}

async fn select_daemon_project(world: &mut DaemonWorld, project_id: &str) {
    let request = LocalServerRequest::SetCurrentProject {
        project_id: project_id.to_string(),
    };
    let LocalServerResult::CurrentProject(Some(selected)) = read(world, request).await else {
        panic!("SetCurrentProject did not select a project");
    };
    assert_eq!(selected.project_id, project_id);
}

async fn task_titles(world: &mut DaemonWorld) -> Vec<(String, String)> {
    list_tasks(world)
        .await
        .into_iter()
        .map(|task| (task.id.to_string(), task.title))
        .collect()
}

#[when("I change the task title in the project that is not selected")]
pub async fn change_unselected(world: &mut DaemonWorld) {
    let other = world.realtime.projects[1].clone();
    select_cli_project(world, &other.project_id);
    world.task_id = Some(other.task_id);
    change_title(world).await;
    world.realtime.projects[1].title = world.realtime.task_title.clone();
}

#[then("only that project's task has an update event and a new title")]
pub async fn only_other_changed(world: &mut DaemonWorld) {
    wait_for_task(world, TaskChangeType::Updated).await;
    let [selected, other] = &world.realtime.projects[..] else {
        panic!("the scenario has two projects");
    };
    let (selected, other) = (selected.clone(), other.clone());
    let misplaced = world.local_api.client().has_buffered_event(|event| {
        projected::<TaskChangedPayload>(event, "task-changed-event").filter(|change| {
            let task = change.task.as_ref();
            change.scope.project_id == selected.project_id
                && (change.task_id == other.task_id
                    || task.is_some_and(|task| task.title == other.title))
        })
    });
    assert!(!misplaced, "the selected project got the other's change");
    assert_eq!(
        task_titles(world).await,
        [(selected.task_id, selected.title)]
    );
    select_daemon_project(world, &other.project_id).await;
    assert_eq!(task_titles(world).await, [(other.task_id, other.title)]);
}
