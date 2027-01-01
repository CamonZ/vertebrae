//! Reads of a finished run tree through the local API.

use std::time::{Duration, Instant};

use cucumber::{given, then, when};
use vertebrae_core::TaskRun;
use vertebrae_core::run_history::{Evidence, RunTreePage, StepEvidence};
use vertebrae_daemon::local_server::{LocalServerRequest, LocalServerResult};

use super::hierarchy::mock_claude_envelope;
use super::local_api::{ok, project_id};
use crate::DaemonWorld;
use crate::support::local_api::LocalApiClient;

const SETTLE_LIMIT: Duration = Duration::from_secs(30);
const READ_INTERVAL: Duration = Duration::from_millis(200);

/// Everything recorded about one run tree, newest first as Sacrum returns it.
#[derive(Debug, Clone, PartialEq)]
pub struct History {
    runs: Vec<RunRecord>,
}

#[derive(Debug, Clone, PartialEq)]
struct RunRecord {
    run: TaskRun,
    evidence: Vec<StepEvidence>,
}

impl History {
    fn run_of(&self, task_id: &str) -> &RunRecord {
        let mut runs = self
            .runs
            .iter()
            .filter(|record| record.run.task_id.to_string() == task_id);
        let record = runs.next().expect("the task has a run in the tree");

        assert!(runs.next().is_none(), "task {task_id} ran once");
        record
    }
}

impl RunRecord {
    fn step(&self, name: &str) -> &StepEvidence {
        self.evidence
            .iter()
            .find(|evidence| evidence.execution.step_name == name)
            .unwrap_or_else(|| panic!("run has no {name:?} execution: {self:?}"))
    }
}

fn parent_task(world: &DaemonWorld) -> String {
    world.parent_task_id.clone().expect("parent task created")
}

async fn read_tree(client: &mut LocalApiClient, project_id: &str, root: &TaskRun) -> RunTreePage {
    let request = LocalServerRequest::GetRunTreePage {
        project_id: project_id.to_string(),
        root_run_id: root.id.to_string(),
        before: None,
    };
    let LocalServerResult::RunTreePage(page) = ok(client.rpc(request).await) else {
        panic!("GetRunTreePage did not return a page");
    };

    page
}

async fn read_run(client: &mut LocalApiClient, run: TaskRun) -> RunRecord {
    let request = LocalServerRequest::GetRunExecutionsPage {
        run_id: run.id.to_string(),
        before: None,
    };
    let LocalServerResult::RunExecutionsPage(page) = ok(client.rpc(request).await) else {
        panic!("GetRunExecutionsPage did not return a page");
    };
    assert_eq!(page.run.id, run.id);
    assert_eq!(page.next_cursor, None);

    let mut evidence = Vec::new();
    for execution in page.executions {
        let request = LocalServerRequest::GetStepEvidence {
            run_id: run.id.to_string(),
            execution_id: execution.id.to_string(),
        };
        let LocalServerResult::StepEvidence(read) = ok(client.rpc(request).await) else {
            panic!("GetStepEvidence did not return evidence");
        };
        assert_eq!(read.execution, execution);
        evidence.push(read);
    }

    RunRecord { run, evidence }
}

/// Read the whole tree over a connection that has seen nothing before, once
/// every run in it has ended.
async fn read_history(world: &DaemonWorld) -> History {
    let endpoint = ok(world.standalone_daemon().local_api_endpoint().await);
    let mut client = ok(LocalApiClient::connect(&endpoint).await);
    let request = LocalServerRequest::GetTaskRuns {
        task_id: parent_task(world),
    };
    let LocalServerResult::TaskRuns(roots) = ok(client.rpc(request).await) else {
        panic!("GetTaskRuns did not return runs");
    };
    let [root] = roots.as_slice() else {
        panic!("expected one run of the parent task, got {roots:?}");
    };

    let project_id = project_id(world);
    let deadline = Instant::now() + SETTLE_LIMIT;
    let tree = loop {
        let tree = read_tree(&mut client, &project_id, root).await;
        if tree.runs.iter().all(|run| run.ended_at.is_some()) {
            break tree;
        }
        assert!(Instant::now() < deadline, "runs did not end: {tree:?}");
        tokio::time::sleep(READ_INTERVAL).await;
    };
    assert_eq!(tree.next_cursor, None);

    let mut runs = Vec::new();
    for run in tree.runs {
        runs.push(read_run(&mut client, run).await);
    }

    History { runs }
}

async fn set_child_prompt(world: &mut DaemonWorld, prompt: &str) {
    let workflow_id = world
        .child_workflow_id
        .clone()
        .expect("child workflow created");
    let step_id = world.step_id_by_name(&workflow_id, "run").await;
    world.update_step_ok(&step_id, &["--prompt", prompt]).await;
}

#[given("the child prompt names its task")]
async fn child_prompt_names_task(world: &mut DaemonWorld) {
    // The mock ignores fields it does not know.
    let prompt =
        mock_claude_envelope(world, "child").replacen('{', r#"{"ran_for":"{{ task.id }}","#, 1);
    set_child_prompt(world, &prompt).await;
}

#[when("I read the parent run's history")]
async fn read_parent_history(world: &mut DaemonWorld) {
    world.run_history = Some(read_history(world).await);
}

#[when("I edit the child prompt")]
async fn edit_child_prompt(world: &mut DaemonWorld) {
    set_child_prompt(world, "Written after the run").await;
}

fn history(world: &DaemonWorld) -> &History {
    world.run_history.as_ref().expect("history was read")
}

#[then("the history holds the parent run and both child runs")]
async fn holds_parent_and_children(world: &mut DaemonWorld) {
    let history = history(world);
    let parent = history.run_of(&parent_task(world));
    let waiting = &parent.step("wait_children").execution;

    assert_eq!(history.runs.len(), 1 + world.child_task_ids.len());
    assert_eq!(parent.run.parent_task_run_id, None);
    for task_id in &world.child_task_ids {
        let child = &history.run_of(task_id).run;
        assert_eq!(child.parent_task_run_id.as_ref(), Some(&parent.run.id));
        assert_eq!(
            child.triggered_by_step_execution_id.as_ref(),
            Some(&waiting.id)
        );
    }
}

#[then("each child execution keeps the prompt rendered for its own task")]
async fn children_keep_rendered_prompts(world: &mut DaemonWorld) {
    for task_id in &world.child_task_ids {
        let evidence = history(world).run_of(task_id).step("run");
        let Evidence::Recorded { value: prompt } = &evidence.prompt else {
            panic!("the prompt was not recorded: {evidence:?}");
        };
        assert!(
            prompt.contains(&format!(r#""ran_for":"{task_id}""#)),
            "prompt was not rendered for task {task_id}: {prompt}"
        );
        assert_eq!(evidence.execution.attempt, 1);
    }
}

#[then("evidence the waiting step cannot have is marked as not applicable")]
async fn waiting_step_has_no_prompt(world: &mut DaemonWorld) {
    let parent = history(world).run_of(&parent_task(world));
    let waiting = parent.step("wait_children");

    assert_eq!(waiting.prompt, Evidence::NotApplicable);
    assert_eq!(waiting.native_session_id, Evidence::NotApplicable);
}

#[then("a new connection reads the same history")]
async fn same_history(world: &mut DaemonWorld) {
    let reread = read_history(world).await;
    assert_eq!(&reread, history(world));
}
