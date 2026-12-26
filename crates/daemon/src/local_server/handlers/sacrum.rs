//! Sacrum CRUD handlers (tasks, workflows, steps, artifacts, runs, executions,
//! daemons, and notifications) backed by `vertebrae-sacrum-client::GraphqlClient`.

use vertebrae_core::{
    CreateArtifactInput, CreateTaskOptions, CreateWorkflowOptions, NotificationPageQuery, Section,
    SectionType, StepUpdate, StopRunTarget, TaskFilter, UpdateArtifactInput, UpdateTaskOptions,
    UpdateWorkflowOptions,
};
use vertebrae_sacrum_client::daemon_service::{DaemonRename, DaemonSummary};

use crate::local_server::handlers::LocalServerState;
use crate::local_server::protocol::{
    ApiError, CreateTaskRequest, CreateWorkflowRequest, DaemonRecordSummary, LocalServerResult,
    StopRunTargetDto, UpdateStepRequest, UpdateTaskRequest, UpdateWorkflowRequest,
    WorkflowSummaryDto,
};

fn parse_id<K>(text: &str) -> Result<vertebrae_core::Id<K>, ApiError> {
    text.parse()
        .map_err(|e: vertebrae_core::InvalidId| ApiError::bad_request(e.to_string()))
}

fn map_daemon(summary: DaemonSummary) -> DaemonRecordSummary {
    DaemonRecordSummary {
        id: summary.id,
        name: summary.name.unwrap_or_default(),
        status: format!("{:?}", summary.status).to_lowercase(),
        max_concurrency: summary.max_concurrency.map(|v| v as u32),
    }
}

fn sacrum_err(err: impl ToString) -> ApiError {
    ApiError::sacrum(err.to_string())
}

// --- Tasks ---

pub(super) async fn list_tasks(state: &LocalServerState) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let tasks = client
        .list_tasks(&TaskFilter::default())
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Tasks(tasks))
}

pub(super) async fn list_ready_tasks(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    Ok(LocalServerResult::Tasks(
        client.list_ready().await.map_err(sacrum_err)?,
    ))
}

pub(super) async fn get_task(
    state: &LocalServerState,
    task_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let task = client
        .get_task(parse_id(task_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Task(task))
}

pub(super) async fn create_task(
    state: &LocalServerState,
    req: CreateTaskRequest,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let mut opts = CreateTaskOptions::new(req.title);
    opts.description = req.description;
    opts.level = req.level;
    opts.priority = req.priority;
    opts.tags = req.tags;
    if let Some(parent_id) = req.parent_id {
        opts.parent_id = Some(parse_id(&parent_id)?);
    }
    let id = client.create_task(opts).await.map_err(sacrum_err)?;
    Ok(LocalServerResult::TaskId(id.to_string()))
}

pub(super) async fn update_task(
    state: &LocalServerState,
    task_id: &str,
    req: UpdateTaskRequest,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let opts = UpdateTaskOptions {
        title: req.title,
        description: req.description.map(Some),
        priority: req.priority.map(Some),
        level: req.level,
        archived: req.archived,
        ..Default::default()
    };
    client
        .update_task(parse_id(task_id)?, opts)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn delete_task(
    state: &LocalServerState,
    task_id: &str,
    cascade: bool,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .delete_task(parse_id(task_id)?, cascade)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn assign_workflow(
    state: &LocalServerState,
    task_id: &str,
    workflow_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .assign_workflow(parse_id(task_id)?, parse_id(workflow_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn set_task_parent(
    state: &LocalServerState,
    task_id: &str,
    parent_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .set_parent(parse_id(task_id)?, parse_id(parent_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn remove_task_parent(
    state: &LocalServerState,
    task_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .remove_parent(parse_id(task_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn add_task_dependency(
    state: &LocalServerState,
    task_id: &str,
    blocker_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .add_dependency(parse_id(task_id)?, parse_id(blocker_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn remove_task_dependency(
    state: &LocalServerState,
    task_id: &str,
    blocker_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .remove_dependency(parse_id(task_id)?, parse_id(blocker_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn add_task_section(
    state: &LocalServerState,
    task_id: &str,
    section_type: SectionType,
    content: String,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let section = Section::new(section_type, content);
    client
        .add_section(parse_id(task_id)?, section)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn toggle_task_section_done(
    state: &LocalServerState,
    task_id: &str,
    section_type: SectionType,
    order: u32,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .toggle_section_done(parse_id(task_id)?, section_type, order)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn remove_task_section(
    state: &LocalServerState,
    task_id: &str,
    section_type: SectionType,
    order: u32,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .remove_section_by_ordinal(parse_id(task_id)?, section_type, order)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

// --- Workflows & Steps ---

pub(super) async fn list_workflows(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let mapped = client
        .list_workflows()
        .await
        .map_err(sacrum_err)?
        .into_iter()
        .map(|w| WorkflowSummaryDto {
            id: w.id.to_string(),
            name: w.name,
            description: w.description,
            step_count: w.step_count as u32,
            is_default: w.is_default,
        })
        .collect();
    Ok(LocalServerResult::Workflows(mapped))
}

pub(super) async fn get_workflow(
    state: &LocalServerState,
    workflow_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let wf = client
        .get_workflow(parse_id(workflow_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Workflow(wf))
}

pub(super) async fn create_workflow(
    state: &LocalServerState,
    req: CreateWorkflowRequest,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let mut opts = CreateWorkflowOptions::new(req.name, Vec::new());
    opts.description = req.description;
    let id = client.create_workflow(opts).await.map_err(sacrum_err)?;
    let wf = client.get_workflow(id).await.map_err(sacrum_err)?;
    Ok(LocalServerResult::Workflow(wf))
}

pub(super) async fn update_workflow(
    state: &LocalServerState,
    workflow_id: &str,
    req: UpdateWorkflowRequest,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let opts = UpdateWorkflowOptions {
        name: req.name,
        description: req.description.map(Some),
        ..Default::default()
    };
    let id = parse_id(workflow_id)?;
    client.update_workflow(id, opts).await.map_err(sacrum_err)?;
    let wf = client.get_workflow(id).await.map_err(sacrum_err)?;
    Ok(LocalServerResult::Workflow(wf))
}

pub(super) async fn delete_workflow(
    state: &LocalServerState,
    workflow_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .delete_workflow(parse_id(workflow_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn list_workflow_transitions(
    state: &LocalServerState,
    workflow_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let transitions = client
        .list_workflow_transitions(Some(parse_id(workflow_id)?))
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::WorkflowTransitions(transitions))
}

pub(super) async fn list_steps_for_workflow(
    state: &LocalServerState,
    workflow_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let steps = client
        .list_steps_for_workflow(parse_id(workflow_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Steps(steps))
}

pub(super) async fn get_step(
    state: &LocalServerState,
    step_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let step = client
        .get_step(parse_id(step_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Step(step))
}

pub(super) async fn update_step(
    state: &LocalServerState,
    step_id: &str,
    req: UpdateStepRequest,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let update = StepUpdate {
        name: req.name,
        goal: req.goal,
        config: req.config,
        ..Default::default()
    };
    let id = parse_id(step_id)?;
    let _workflow_id = client.update_step(id, &update).await.map_err(sacrum_err)?;
    let step = client.get_step(id).await.map_err(sacrum_err)?;
    Ok(LocalServerResult::Step(step))
}

pub(super) async fn delete_step(
    state: &LocalServerState,
    step_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .delete_step(parse_id(step_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

// --- Artifacts ---

pub(super) async fn list_project_artifacts(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let artifacts = client.list_artifacts().await.map_err(sacrum_err)?;
    Ok(LocalServerResult::Artifacts(artifacts))
}

pub(super) async fn list_task_artifacts(
    state: &LocalServerState,
    task_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let artifacts = client
        .list_task_artifacts(parse_id(task_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Artifacts(artifacts))
}

pub(super) async fn create_artifact(
    state: &LocalServerState,
    filename: String,
    body: String,
    task_id: Option<String>,
    logical_name: Option<String>,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let mut input = CreateArtifactInput::new(filename, body);
    input.logical_name = logical_name;
    if let Some(tid) = task_id {
        input.subject_type = Some("task".to_string());
        input.subject_id = Some(tid);
    }
    let artifact = client.create_artifact(input).await.map_err(sacrum_err)?;
    Ok(LocalServerResult::Artifact(artifact))
}

pub(super) async fn update_artifact(
    state: &LocalServerState,
    artifact_id: &str,
    body: Option<String>,
    filename: Option<String>,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let input = UpdateArtifactInput {
        body,
        filename,
        ..Default::default()
    };
    let artifact = client
        .update_artifact(parse_id(artifact_id)?, input)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Artifact(artifact))
}

pub(super) async fn delete_artifact(
    state: &LocalServerState,
    artifact_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let artifact = client
        .delete_artifact(parse_id(artifact_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Artifact(artifact))
}

// --- Runs & Executions ---

pub(super) async fn run_workflow(
    state: &LocalServerState,
    task_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .run_workflow(parse_id(task_id)?, None)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn orchestrate_task(
    state: &LocalServerState,
    task_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .orchestrate_task(parse_id(task_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn stop_run(
    state: &LocalServerState,
    target: StopRunTargetDto,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let core_target = match target {
        StopRunTargetDto::Task(id) => StopRunTarget::TaskId(parse_id(&id)?),
        StopRunTargetDto::TaskRun(id) => StopRunTarget::TaskRunId(parse_id(&id)?),
    };
    let run = client.stop_run(core_target).await.map_err(sacrum_err)?;
    Ok(LocalServerResult::TaskRun(run))
}

pub(super) async fn stop_orchestrator(
    state: &LocalServerState,
    task_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .stop_orchestrator(parse_id(task_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn get_task_executions(
    state: &LocalServerState,
    task_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let execs = client
        .list_executions_for_task(parse_id(task_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Executions(execs))
}

pub(super) async fn get_execution(
    state: &LocalServerState,
    execution_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let exec = client
        .get_execution(parse_id(execution_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Execution(exec))
}

pub(super) async fn get_active_run(
    state: &LocalServerState,
    task_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let run = client
        .active_run(parse_id(task_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::TaskRun(run))
}

pub(super) async fn get_task_runs(
    state: &LocalServerState,
    task_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let runs = client
        .task_runs(parse_id(task_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::TaskRuns(runs))
}

pub(super) async fn get_task_run_trace(
    state: &LocalServerState,
    run_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let trace = client
        .task_run_trace(parse_id(run_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::TaskRunTrace(trace))
}

// --- Daemons & Notifications ---

pub(super) async fn list_daemons(state: &LocalServerState) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let daemons = client.list_fleet().await.map_err(sacrum_err)?;
    Ok(LocalServerResult::Daemons(
        daemons.into_iter().map(map_daemon).collect(),
    ))
}

pub(super) async fn get_daemon(
    state: &LocalServerState,
    daemon_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let daemon = client.get_daemon(daemon_id).await.map_err(sacrum_err)?;
    Ok(LocalServerResult::Daemon(daemon.map(map_daemon)))
}

pub(super) async fn rename_daemon(
    state: &LocalServerState,
    daemon_id: &str,
    name: String,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let daemon = client
        .rename_daemon(daemon_id, DaemonRename::Set(name))
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Daemon(Some(map_daemon(daemon))))
}

pub(super) async fn revoke_daemon(
    state: &LocalServerState,
    daemon_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let daemon = client.revoke_daemon(daemon_id).await.map_err(sacrum_err)?;
    Ok(LocalServerResult::Daemon(Some(map_daemon(daemon))))
}

pub(super) async fn list_notifications(
    state: &LocalServerState,
    limit: Option<u32>,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let page = client
        .list_notifications(NotificationPageQuery {
            limit: limit.map(|v| v as usize),
            ..Default::default()
        })
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Notifications(page.notifications))
}

pub(super) async fn mark_notifications_read(
    state: &LocalServerState,
    ids: &[String],
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let parsed = ids
        .iter()
        .map(|id| parse_id(id))
        .collect::<Result<Vec<_>, _>>()?;
    client
        .mark_notifications_read(&parsed)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}
