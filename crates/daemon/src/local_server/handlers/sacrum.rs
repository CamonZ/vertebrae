//! Sacrum CRUD handlers (tasks, workflows, steps, artifacts, runs, executions,
//! daemons, and notifications) backed by `vertebrae-sacrum-client::GraphqlClient`.

use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;

use uuid::Uuid;
use vertebrae_core::{
    ArtifactLinkMetadata, CodeRef, CreateArtifactInput, CreateTaskOptions, CreateWorkflowOptions,
    HumanInputRejection, Level, NotificationCursor, NotificationId, NotificationPageQuery,
    ProjectId, Section, SectionType, ServiceError, Step, StepKind, StepUpdate, StopRunTarget,
    TaskFilter, TaskId, TaskRunHistoryCursor, TaskRunHistoryQuery, UpdateArtifactInput,
    UpdateTaskOptions, UpdateWorkflowOptions, apply_config_patch,
};
use vertebrae_sacrum_client::daemon_service::{
    DaemonBootstrap, DaemonCredentialMetadata, DaemonEnrollmentMetadata, DaemonRefusal,
    DaemonRename, DaemonServiceError, DaemonSummary,
};
use vertebrae_sacrum_client::{
    GraphqlClient, PlacementChange, PlacementPolicy, RepositoryChange, RequirementsDraft,
};
use vertebrae_sacrum_client::{
    PipelineStepResponse, PipelineStepTransitionResponse, PipelineWorkflowResponse,
    PipelineWorkflowTransitionResponse,
};

use crate::local_server::handlers::LocalServerState;
use crate::local_server::protocol::{
    ApiError, ArtifactAttachmentDto, CapabilityEvidenceSnapshotDto, CreateStepRequest,
    CreateTaskRequest, CreateWorkflowRequest, DaemonBootstrapDto, DaemonBootstrapResultDto,
    DaemonCredentialMetadataDto, DaemonDetailSnapshotDto, DaemonEnrollmentMetadataDto,
    DaemonEnrollmentSnapshotDto, DaemonFleetSnapshotDto, DaemonMutationResultDto,
    DaemonNameUpdateDto, DaemonRecordSummary, LocalServerResult, PipelineStepDto,
    PipelineStepTransitionDto, PipelineSummaryDto, PipelineTaskCountsDto, PipelineWorkflowDto,
    PipelineWorkflowTransitionDto, ProjectLocationMutationResultDto, ProjectLocationsSnapshotDto,
    ProjectPlacementSnapshotDto, ProjectPolicyMutationResultDto,
    ProjectRepositoryMutationResultDto, RemoteWorkspaceSnapshotDto, RequirementsMutationResultDto,
    RequirementsPreviewSnapshotDto, StopRunTargetDto, TaskPlacementPolicySnapshotDto,
    TaskPlacementResultsDto, TaskPlacementsSnapshotDto, UpdateStepRequest, UpdateTaskRequest,
    UpdateWorkflowRequest, WorkflowTransitionDetailsDto, WorkflowWithTasksDto,
};
use crate::workspace_reads::{
    WorkspaceReadError, WorkspaceReadOperation, WorkspaceReadTarget, read_from_owner,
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
        description: req.description,
        priority: req.priority,
        add_tags: req.add_tags,
        remove_tags: req.remove_tags,
        level: req.level,
        archived: req.archived,
        worktree: req.worktree,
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
    let created = client
        .add_section(parse_id(task_id)?, section)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Section(created))
}

pub(super) async fn toggle_task_section_done(
    state: &LocalServerState,
    task_id: &str,
    section_type: SectionType,
    order: u32,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let updated = client
        .toggle_section_done(parse_id(task_id)?, section_type, order)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Section(updated))
}

pub(super) async fn remove_task_section(
    state: &LocalServerState,
    task_id: &str,
    section_type: SectionType,
    order: u32,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let removed = client
        .remove_section_by_ordinal(parse_id(task_id)?, section_type, order)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Section(removed))
}

pub(super) async fn sync_dependencies(
    state: &LocalServerState,
    task_id: &str,
    depends_on_ids: &[String],
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let parsed_deps = depends_on_ids
        .iter()
        .map(|id| parse_id(id))
        .collect::<Result<Vec<_>, _>>()?;
    client
        .sync_dependencies(parse_id(task_id)?, &parsed_deps)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn edit_section(
    state: &LocalServerState,
    task_id: &str,
    section_type: SectionType,
    ordinal: u32,
    new_content: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let updated = client
        .edit_section_by_ordinal(parse_id(task_id)?, section_type, ordinal, new_content)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Section(updated))
}

pub(super) async fn swap_sections(
    state: &LocalServerState,
    task_id: &str,
    section_type: SectionType,
    first_ordinal: u32,
    second_ordinal: u32,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .swap_section_orders(
            parse_id(task_id)?,
            section_type,
            first_ordinal,
            second_ordinal,
        )
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn add_criterion_ref(
    state: &LocalServerState,
    task_id: &str,
    section_ordinal: u32,
    code_ref: CodeRef,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let id = parse_id(task_id)?;
    let task = client.get_task(id).await.map_err(sacrum_err)?;
    let section_index = task
        .sections
        .iter()
        .enumerate()
        .find(|(_, s)| {
            s.section_type == SectionType::TestingCriterion && s.order == Some(section_ordinal)
        })
        .map(|(idx, _)| idx)
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "Testing criterion section with ordinal {section_ordinal} not found in task {task_id}"
            ))
        })?;
    client
        .append_section_ref(id, section_index, &code_ref)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn add_code_ref(
    state: &LocalServerState,
    task_id: &str,
    reference: CodeRef,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .add_code_ref(parse_id(task_id)?, reference)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn remove_code_refs(
    state: &LocalServerState,
    task_id: &str,
    indices: Option<Vec<u32>>,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let parsed_indices = indices.map(|v| v.into_iter().map(|i| i as usize).collect());
    client
        .remove_code_refs(parse_id(task_id)?, parsed_indices)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn replace_code_refs(
    state: &LocalServerState,
    task_id: &str,
    refs: Vec<CodeRef>,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .set_code_refs(parse_id(task_id)?, &refs)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

// --- Workflows & Steps ---

pub(super) async fn list_workflows(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let workflows = client.list_workflows_full().await.map_err(sacrum_err)?;
    Ok(LocalServerResult::Workflows(workflows))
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

pub(super) async fn get_workflow_with_tasks(
    state: &LocalServerState,
    workflow_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let bundle = client
        .get_workflow_with_tasks(parse_id(workflow_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::WorkflowWithTasks(WorkflowWithTasksDto {
        workflow: bundle.workflow,
        tasks: bundle.tasks,
    }))
}

pub(super) async fn get_workflow_with_task_details(
    state: &LocalServerState,
    workflow_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let workflow = client
        .get_workflow(parse_id(workflow_id)?)
        .await
        .map_err(sacrum_err)?;
    let wf_id = workflow
        .id
        .ok_or_else(|| ApiError::sacrum("Workflow has no id"))?;
    let filter = TaskFilter::new().with_workflow_id(wf_id);
    let tasks = client.list_tasks(&filter).await.map_err(sacrum_err)?;
    Ok(LocalServerResult::WorkflowWithTasks(WorkflowWithTasksDto {
        workflow,
        tasks,
    }))
}

fn map_pipeline_workflow(wf: PipelineWorkflowResponse) -> PipelineWorkflowDto {
    PipelineWorkflowDto {
        id: wf.id,
        name: wf.name,
        description: wf.description,
        initial_step_id: wf.initial_step_id,
        kanban_column: wf.kanban_column,
        factory_name: wf.factory_name,
        is_default: wf.is_default.unwrap_or(false),
        display_order: wf.display_order.unwrap_or(0),
        workflow_steps: wf
            .workflow_steps
            .into_iter()
            .map(map_pipeline_step)
            .collect(),
        transitions: wf
            .transitions
            .into_iter()
            .map(map_pipeline_workflow_transition)
            .collect(),
    }
}

fn map_pipeline_step(step: PipelineStepResponse) -> PipelineStepDto {
    let counts = step.effective_task_counts();
    let active_count = step.effective_active_count();
    let transitions_to = step
        .transitions
        .iter()
        .map(|t| t.to_step_id.clone())
        .collect();
    let transitions = step
        .transitions
        .into_iter()
        .map(map_pipeline_step_transition)
        .collect();
    PipelineStepDto {
        id: step.id,
        name: step.name,
        goal: step.goal,
        step_order: step.step_order,
        step_type: step.step_type.unwrap_or_default(),
        workflow_id: step.workflow_id,
        task_counts: PipelineTaskCountsDto {
            epic: counts.epic,
            ticket: counts.ticket,
            task: counts.task,
        },
        transitions_to,
        transitions,
        active_count,
    }
}

fn map_pipeline_step_transition(t: PipelineStepTransitionResponse) -> PipelineStepTransitionDto {
    PipelineStepTransitionDto {
        id: t.id,
        from_step_id: t.from_step_id,
        to_step_id: t.to_step_id,
        label: t.label.unwrap_or_default(),
        session: t.session,
    }
}

fn map_pipeline_workflow_transition(
    t: PipelineWorkflowTransitionResponse,
) -> PipelineWorkflowTransitionDto {
    PipelineWorkflowTransitionDto {
        id: t.id,
        from_workflow_id: t.from_workflow_id,
        to_workflow_id: t.to_workflow_id,
        target_step_id: t.target_step_id,
        label: t.label.unwrap_or_default(),
    }
}

pub(super) async fn get_pipeline_summary(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let workflows = client.get_pipeline_summary().await.map_err(sacrum_err)?;
    Ok(LocalServerResult::PipelineSummary(PipelineSummaryDto {
        workflows: workflows.into_iter().map(map_pipeline_workflow).collect(),
    }))
}

pub(super) async fn create_workflow(
    state: &LocalServerState,
    req: CreateWorkflowRequest,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let opts = CreateWorkflowOptions {
        name: req.name,
        description: req.description,
        steps: Vec::new(),
        order: req.order,
        is_default: req.is_default,
        kanban_column: req.kanban_column,
        factory_name: req.factory_name,
    };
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
    let mut opts = UpdateWorkflowOptions::new();
    if let Some(name) = req.name {
        opts = opts.with_name(name);
    }
    if let Some(description) = req.description {
        opts = opts.with_description(description);
    } else if req.clear_description {
        opts = opts.clear_description();
    }
    if let Some(order) = req.order {
        opts = opts.with_order(order);
    }
    if let Some(is_default) = req.is_default {
        opts = opts.with_is_default(is_default);
    }
    if let Some(kanban_column) = req.kanban_column {
        opts = opts.with_kanban_column(kanban_column);
    } else if req.clear_kanban_column {
        opts = opts.clear_kanban_column();
    }
    if let Some(factory_name) = req.factory_name {
        opts = opts.with_factory_name(factory_name);
    } else if req.clear_factory_name {
        opts = opts.clear_factory_name();
    }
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
    workflow_id: Option<&str>,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let parsed_id = workflow_id.map(parse_id).transpose()?;
    let (transitions, workflow_names) = client
        .list_workflow_transitions_with_names(parsed_id)
        .await
        .map_err(sacrum_err)?;
    let details = transitions
        .into_iter()
        .map(|t| {
            let from_id = t.from_workflow.to_string();
            let to_id = t.to_workflow.to_string();
            WorkflowTransitionDetailsDto {
                id: t.id.map(|id| id.to_string()),
                from_workflow_name: workflow_names
                    .get(&t.from_workflow)
                    .cloned()
                    .unwrap_or_else(|| from_id.clone()),
                to_workflow_name: workflow_names
                    .get(&t.to_workflow)
                    .cloned()
                    .unwrap_or_else(|| to_id.clone()),
                from_workflow_id: from_id,
                to_workflow_id: to_id,
                label: t.label,
                target_step_id: t.target_step.map(|id| id.to_string()),
            }
        })
        .collect();
    Ok(LocalServerResult::WorkflowTransitions(details))
}

pub(super) async fn create_workflow_transition(
    state: &LocalServerState,
    from_workflow_id: &str,
    to_workflow_id: &str,
    label: Option<String>,
    target_step_id: Option<String>,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let target = target_step_id.as_deref().map(parse_id).transpose()?;
    client
        .create_workflow_transition(
            parse_id(from_workflow_id)?,
            parse_id(to_workflow_id)?,
            label.as_deref().unwrap_or(""),
            target,
        )
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn delete_workflow_transition(
    state: &LocalServerState,
    from_workflow_id: &str,
    to_workflow_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    client
        .delete_workflow_transition(parse_id(from_workflow_id)?, parse_id(to_workflow_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Unit)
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

pub(super) async fn create_step(
    state: &LocalServerState,
    options: CreateStepRequest,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let kind = match StepKind::default_for(&options.step_type) {
        Some(kind) => kind,
        None => StepKind::from_wire(
            &options.step_type,
            options.config.clone().map(serde_json::Value::Object),
        )
        .map_err(|e| ApiError::bad_request(format!("config: {e}")))?,
    };
    let mut step = Step::new(&options.name, options.workflow_id)
        .with_kind(kind)
        .with_order(options.order)
        .with_transitions_to(options.transitions_to);
    for (step_id, session) in options.transition_sessions {
        step = step.with_transition_session(step_id, session);
    }
    if let Some(harness) = options.harness {
        step = step.with_harness(harness);
    }
    if let Some(goal) = options.goal {
        step = step.with_goal(&goal);
    }
    if let Some(persistence_options) = options.persistence_options {
        step = step.with_persistence_options(persistence_options);
    }
    if let Some(config) = options.config {
        apply_config_patch(&mut step, &config).map_err(|e| ApiError::bad_request(e.to_string()))?;
    }
    let created = client.create_step(&step).await.map_err(sacrum_err)?;
    Ok(LocalServerResult::CreatedStep(created))
}

pub(super) async fn update_step(
    state: &LocalServerState,
    step_id: &str,
    req: UpdateStepRequest,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let mut update = StepUpdate::new();
    if let Some(name) = req.name {
        update = update.with_name(&name);
    }
    if let Some(goal) = req.goal {
        update = update.with_goal(&goal);
    }
    if let Some(harness) = req.harness {
        update = update.with_harness(harness);
    }
    update.config = req.config;
    if let Some(order) = req.order {
        update = update.with_order(order);
    }
    if req.clear_persistence_options {
        update = update.with_persistence_options(None);
    } else if let Some(persistence_options) = req.persistence_options {
        update = update.with_persistence_options(Some(persistence_options));
    }
    if let Some(transitions) = req.transitions_to {
        update = update.with_transitions_to(transitions);
    }
    for (target_step_id, session) in req.transition_sessions {
        update = update.with_transition_session(target_step_id, session);
    }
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

fn validate_artifact_filename(filename: &str) -> Result<&str, ApiError> {
    let trimmed = filename.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("Name the artifact before saving it."));
    }
    if trimmed.contains('\0') {
        return Err(ApiError::bad_request(
            "An artifact name cannot contain a NUL character.",
        ));
    }
    Ok(trimmed)
}

async fn require_active_task(
    client: &GraphqlClient,
    project_id: &str,
    task_id: &str,
    what: &str,
) -> Result<vertebrae_core::Task, ApiError> {
    let task = client
        .get_task_without_lookups(parse_id(task_id)?)
        .await
        .map_err(sacrum_err)?;
    if task
        .project_id
        .is_some_and(|id| id.to_string() != project_id)
    {
        return Err(ApiError::bad_request(format!(
            "{what} must be saved to a task in the active project."
        )));
    }
    Ok(task)
}

pub(super) struct NewArtifactParams {
    pub filename: String,
    pub body: String,
    pub attachment: ArtifactAttachmentDto,
    pub metadata: Option<ArtifactLinkMetadata>,
    pub logical_name: Option<String>,
}

pub(super) async fn create_artifact(
    state: &LocalServerState,
    params: NewArtifactParams,
) -> Result<LocalServerResult, ApiError> {
    let filename = validate_artifact_filename(&params.filename)?;
    let client = state.require_sacrum().await?;
    let (subject_type, subject_id) = match params.attachment {
        ArtifactAttachmentDto::Project => ("project", client.project_id().to_string()),
        ArtifactAttachmentDto::Task { task_id } => {
            require_active_task(&client, client.project_id(), &task_id, "Artifacts").await?;
            ("task", task_id)
        }
    };
    let mut input =
        CreateArtifactInput::new(filename, params.body).with_subject(subject_type, subject_id);
    if let Some(meta) = params.metadata {
        input = input.with_metadata(meta);
    }
    input.logical_name = params.logical_name;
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

async fn require_active_ticket(
    client: &GraphqlClient,
    project_id: &str,
    ticket_id: &str,
    what: &str,
) -> Result<(), ApiError> {
    let task = client
        .get_task_without_lookups(parse_id(ticket_id)?)
        .await
        .map_err(sacrum_err)?;
    if task
        .project_id
        .is_some_and(|id| id.to_string() != project_id)
    {
        return Err(ApiError::bad_request(format!(
            "{what} must be saved to a task in the active project."
        )));
    }
    if task.level != Level::Ticket {
        return Err(ApiError::bad_request(format!(
            "{what} must be saved to a ticket in the active project."
        )));
    }
    Ok(())
}

pub(super) async fn save_statechart_artifact(
    state: &LocalServerState,
    body: String,
    ticket_id: String,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    require_active_ticket(&client, client.project_id(), &ticket_id, "Statecharts").await?;
    let metadata = ArtifactLinkMetadata::new("statechart", "json", "chat", "rendered")
        .with_extension("statechart_format", serde_json::json!("xstate-v5"));
    let input = CreateArtifactInput::new("diagram.statechart.json", body)
        .with_subject("task", ticket_id)
        .with_metadata(metadata);
    let artifact = client.create_artifact(input).await.map_err(sacrum_err)?;
    Ok(LocalServerResult::Artifact(artifact))
}

pub(super) async fn save_flow_artifact(
    state: &LocalServerState,
    body: String,
    ticket_id: String,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    require_active_ticket(&client, client.project_id(), &ticket_id, "Flows").await?;
    let (filename, format) = if body.trim_start().starts_with('{') {
        ("diagram.flow.json", "json")
    } else {
        ("diagram.flow.yaml", "yaml")
    };
    let metadata = ArtifactLinkMetadata::new("flow", format, "chat", "rendered")
        .with_extension("flow_format", serde_json::json!("flow-v1"));
    let input = CreateArtifactInput::new(filename, body)
        .with_subject("task", ticket_id)
        .with_metadata(metadata);
    let artifact = client.create_artifact(input).await.map_err(sacrum_err)?;
    Ok(LocalServerResult::Artifact(artifact))
}

async fn artifact_presentations_filtered(
    state: &LocalServerState,
    artifact_id: Option<&str>,
) -> Result<Vec<vertebrae_core::Artifact>, ApiError> {
    let client = state.require_sacrum().await?;
    let project_id = parse_id(client.project_id())?;
    let target_id: Option<vertebrae_core::ArtifactId> = artifact_id.map(parse_id).transpose()?;
    let artifacts = client.artifact_presentations().await.map_err(sacrum_err)?;
    let mut seen = HashSet::new();
    Ok(artifacts
        .into_iter()
        .filter(|artifact| target_id.is_none_or(|id| artifact.id == id))
        .filter(|artifact| seen.insert(artifact.id))
        .map(|mut artifact| {
            artifact.project_id = Some(project_id);
            artifact
        })
        .collect())
}

pub(super) async fn list_artifact_presentations(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    let artifacts = artifact_presentations_filtered(state, None).await?;
    Ok(LocalServerResult::Artifacts(artifacts))
}

pub(super) async fn find_artifact_presentation(
    state: &LocalServerState,
    artifact_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let artifacts = artifact_presentations_filtered(state, Some(artifact_id)).await?;
    Ok(LocalServerResult::OptionalArtifact(
        artifacts.into_iter().next(),
    ))
}

// --- Runs & Executions ---

pub(super) async fn run_workflow(
    state: &LocalServerState,
    task_id: &str,
    max_concurrency: Option<i32>,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let run = client
        .run_workflow(parse_id(task_id)?, max_concurrency)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::StartedRun(run))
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

pub(super) async fn get_execution_logs(
    state: &LocalServerState,
    execution_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let logs = client
        .list_logs_for_execution(parse_id(execution_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::SessionLogs(logs))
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

pub(super) async fn get_task_subtree_execution_summary(
    state: &LocalServerState,
    task_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let summary = client
        .task_subtree_execution_summary(parse_id(task_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::TaskSubtreeExecutionSummary(summary))
}

pub(super) async fn get_task_run_history(
    state: &LocalServerState,
    include_completed: bool,
    search: Option<String>,
    after: Option<TaskRunHistoryCursor>,
    limit: Option<u32>,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let page = client
        .task_run_history(TaskRunHistoryQuery {
            after,
            limit: limit.map(|v| v as usize),
            include_completed,
            search,
        })
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::TaskRunHistory(page))
}

pub(super) async fn get_run_artifacts(
    state: &LocalServerState,
    run_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let artifacts = client
        .run_artifacts(parse_id(run_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::RunArtifacts(artifacts))
}

pub(super) async fn get_run_artifact(
    state: &LocalServerState,
    run_id: &str,
    artifact_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let artifact = client
        .run_artifact(parse_id(run_id)?, parse_id(artifact_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::OptionalArtifact(artifact))
}

pub(super) async fn get_run_log_page(
    state: &LocalServerState,
    run_id: &str,
    before: Option<String>,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let page = client
        .run_log_page(parse_id(run_id)?, before)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::RunLogPage(page))
}

pub(super) async fn get_run_tree_page(
    state: &LocalServerState,
    project_id: &str,
    root_run_id: &str,
    before: Option<String>,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let page = client
        .run_tree_page(parse_id(project_id)?, parse_id(root_run_id)?, before)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::RunTreePage(page))
}

pub(super) async fn get_run_executions_page(
    state: &LocalServerState,
    run_id: &str,
    before: Option<String>,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let page = client
        .run_executions_page(parse_id(run_id)?, before)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::RunExecutionsPage(page))
}

pub(super) async fn get_step_evidence(
    state: &LocalServerState,
    run_id: &str,
    execution_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let evidence = client
        .step_evidence(parse_id(run_id)?, parse_id(execution_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::StepEvidence(evidence))
}

pub(super) async fn get_artifact_revision(
    state: &LocalServerState,
    artifact_id: &str,
    revision: i32,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let version = client
        .artifact_revision(parse_id(artifact_id)?, revision)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::ArtifactRevision(version))
}

pub(super) async fn get_human_input_draft(
    state: &LocalServerState,
    execution_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    match client.human_input_draft(parse_id(execution_id)?).await {
        Ok(draft) => Ok(LocalServerResult::OptionalGateDraft(Some(draft.into()))),
        Err(ServiceError::HumanInputRejected(HumanInputRejection::NotDraftable { .. })) => {
            Ok(LocalServerResult::OptionalGateDraft(None))
        }
        Err(err) => Err(sacrum_err(err)),
    }
}

pub(super) async fn set_human_input_draft(
    state: &LocalServerState,
    execution_id: &str,
    values: serde_json::Map<String, serde_json::Value>,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let draft = client
        .set_human_input_draft(parse_id(execution_id)?, values)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::GateDraft(draft.into()))
}

pub(super) async fn submit_human_input_draft(
    state: &LocalServerState,
    execution_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let draft = client
        .submit_human_input_draft(parse_id(execution_id)?)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::GateDraft(draft.into()))
}

// --- Daemons & Notifications ---

fn map_credential_metadata(m: DaemonCredentialMetadata) -> DaemonCredentialMetadataDto {
    DaemonCredentialMetadataDto {
        id: m.id,
        credential_kind: m.credential_kind,
        status: m.status,
        expires_at: m.expires_at.to_rfc3339(),
        consumed_at: m.consumed_at.map(|dt| dt.to_rfc3339()),
        revoked_at: m.revoked_at.map(|dt| dt.to_rfc3339()),
        inserted_at: m.inserted_at.map(|dt| dt.to_rfc3339()),
        updated_at: m.updated_at.map(|dt| dt.to_rfc3339()),
    }
}

fn map_enrollment_metadata(m: DaemonEnrollmentMetadata) -> DaemonEnrollmentMetadataDto {
    DaemonEnrollmentMetadataDto {
        daemon_id: m.daemon_id,
        status: m.status.to_string(),
        enrolled_at: m.enrolled_at.map(|dt| dt.to_rfc3339()),
        credentials: m
            .credentials
            .into_iter()
            .map(map_credential_metadata)
            .collect(),
    }
}

fn map_bootstrap(b: DaemonBootstrap) -> DaemonBootstrapDto {
    DaemonBootstrapDto {
        daemon: b.daemon.into(),
        enrollment_token: b.enrollment_token,
        expires_at: b.expires_at.to_rfc3339(),
    }
}

fn daemon_service_err(error: DaemonServiceError) -> ApiError {
    match error {
        DaemonServiceError::AmbiguousTransport(source) => ApiError::new(
            "ambiguous_transport",
            format!(
                "network ambiguity: the daemon operation may have been applied; refresh the fleet and recover explicitly ({source})"
            ),
        ),
        DaemonServiceError::Unavailable(source) => {
            ApiError::new("unavailable", format!("backend unavailable: {source}"))
        }
        DaemonServiceError::Refused(refusal) => match refusal {
            DaemonRefusal::NotFound => ApiError::new("not_found", refusal.to_string()),
            DaemonRefusal::TerminalState => ApiError::new("terminal_state", refusal.to_string()),
            DaemonRefusal::ActiveSession => ApiError::new("active_session", refusal.to_string()),
            DaemonRefusal::OwnershipUnknown => {
                ApiError::new("ownership_unknown", refusal.to_string())
            }
            DaemonRefusal::ActiveRun => ApiError::new("active_run", refusal.to_string()),
            DaemonRefusal::Other(message) => ApiError::new("unknown_refusal", message),
        },
        unsupported @ DaemonServiceError::LocationsUnsupported => {
            ApiError::new("locations_unsupported", unsupported.to_string())
        }
        unsupported @ DaemonServiceError::PlacementPolicyUnsupported => {
            ApiError::new("placement_policy_unsupported", unsupported.to_string())
        }
        newer @ DaemonServiceError::PolicyVersionUnsupported(_) => {
            ApiError::new("policy_version_unsupported", newer.to_string())
        }
        DaemonServiceError::InvalidName(message) => ApiError::new("invalid_name", message),
        DaemonServiceError::MalformedResponse(message) => {
            ApiError::new("malformed_response", message)
        }
        DaemonServiceError::InvalidInput { field, message } => {
            ApiError::new("invalid_input", format!("invalid {field}: {message}"))
        }
    }
}

async fn with_daemon_connection<T, F, Fut>(
    state: &LocalServerState,
    expected_connection_id: &str,
    op: F,
) -> Result<(String, T), ApiError>
where
    F: FnOnce(Arc<GraphqlClient>) -> Fut,
    Fut: Future<Output = Result<T, DaemonServiceError>>,
{
    let client =
        state.sacrum_client.read().await.clone().ok_or_else(|| {
            ApiError::new("no_backend", "No Sacrum backend connection is active.")
        })?;
    let connection_id = client.connection_identity().to_string();
    if connection_id != expected_connection_id {
        return Err(ApiError::new(
            "stale_connection",
            "The Sacrum connection changed while the request was in flight; the response was discarded.",
        ));
    }
    let result = op(client).await.map_err(daemon_service_err)?;
    let still_current = state
        .sacrum_client
        .read()
        .await
        .as_ref()
        .is_some_and(|c| c.connection_identity() == connection_id);
    if !still_current {
        return Err(ApiError::new(
            "stale_connection",
            "The Sacrum connection changed while the request was in flight; the response was discarded.",
        ));
    }
    Ok((connection_id, result))
}

pub(super) async fn get_sacrum_connection_identity(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    let identity = state
        .sacrum_client
        .read()
        .await
        .as_ref()
        .map(|client| client.connection_identity().to_string());
    Ok(LocalServerResult::OptionalString(identity))
}

pub(super) async fn list_daemon_fleet(
    state: &LocalServerState,
    connection_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let (connection_id, daemons) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.list_fleet().await
        })
        .await?;
    Ok(LocalServerResult::DaemonFleet(DaemonFleetSnapshotDto {
        connection_id,
        daemons: daemons.into_iter().map(Into::into).collect(),
    }))
}

pub(super) async fn get_daemon_enrollment_metadata(
    state: &LocalServerState,
    connection_id: &str,
    daemon_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let daemon_id = daemon_id.to_owned();
    let (connection_id, metadata) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.get_enrollment_metadata(&daemon_id).await
        })
        .await?;
    Ok(LocalServerResult::DaemonEnrollment(
        DaemonEnrollmentSnapshotDto {
            connection_id,
            metadata: metadata.map(map_enrollment_metadata),
        },
    ))
}

pub(super) async fn create_daemon(
    state: &LocalServerState,
    connection_id: &str,
    name: Option<String>,
) -> Result<LocalServerResult, ApiError> {
    let (connection_id, bootstrap) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.create_daemon(name.as_deref()).await
        })
        .await?;
    Ok(LocalServerResult::DaemonBootstrap(
        DaemonBootstrapResultDto {
            connection_id,
            bootstrap: map_bootstrap(bootstrap),
        },
    ))
}

pub(super) async fn set_daemon_max_concurrency(
    state: &LocalServerState,
    connection_id: &str,
    daemon_id: &str,
    max_concurrency: i32,
) -> Result<LocalServerResult, ApiError> {
    let daemon_id = daemon_id.to_owned();
    let (connection_id, daemon) =
        with_daemon_connection(state, connection_id, |client| async move {
            client
                .set_max_concurrency(&daemon_id, max_concurrency)
                .await
        })
        .await?;
    Ok(LocalServerResult::DaemonMutation(DaemonMutationResultDto {
        connection_id,
        daemon: daemon.into(),
    }))
}

pub(super) async fn clear_daemon_max_concurrency(
    state: &LocalServerState,
    connection_id: &str,
    daemon_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let daemon_id = daemon_id.to_owned();
    let (connection_id, daemon) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.clear_max_concurrency(&daemon_id).await
        })
        .await?;
    Ok(LocalServerResult::DaemonMutation(DaemonMutationResultDto {
        connection_id,
        daemon: daemon.into(),
    }))
}

pub(super) async fn unregister_daemon(
    state: &LocalServerState,
    connection_id: &str,
    daemon_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let daemon_id = daemon_id.to_owned();
    let (connection_id, daemon) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.unregister_daemon(&daemon_id).await
        })
        .await?;
    Ok(LocalServerResult::DaemonMutation(DaemonMutationResultDto {
        connection_id,
        daemon: daemon.into(),
    }))
}

pub(super) async fn rotate_daemon_credentials(
    state: &LocalServerState,
    connection_id: &str,
    daemon_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let daemon_id = daemon_id.to_owned();
    let (connection_id, bootstrap) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.rotate_credentials(&daemon_id).await
        })
        .await?;
    Ok(LocalServerResult::DaemonBootstrap(
        DaemonBootstrapResultDto {
            connection_id,
            bootstrap: map_bootstrap(bootstrap),
        },
    ))
}

pub(super) async fn list_daemons(state: &LocalServerState) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let daemons = client.list_fleet().await.map_err(sacrum_err)?;
    Ok(LocalServerResult::Daemons(
        daemons.into_iter().map(map_daemon).collect(),
    ))
}

pub(super) async fn get_daemon(
    state: &LocalServerState,
    connection_id: &str,
    daemon_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let daemon_id = daemon_id.to_owned();
    let (connection_id, daemon) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.get_daemon(&daemon_id).await
        })
        .await?;
    Ok(LocalServerResult::DaemonDetail(DaemonDetailSnapshotDto {
        connection_id,
        daemon: daemon.map(Into::into),
    }))
}

pub(super) async fn rename_daemon(
    state: &LocalServerState,
    connection_id: &str,
    daemon_id: &str,
    name: DaemonNameUpdateDto,
) -> Result<LocalServerResult, ApiError> {
    let daemon_id = daemon_id.to_owned();
    let rename = match name {
        DaemonNameUpdateDto::Unchanged => DaemonRename::Unchanged,
        DaemonNameUpdateDto::Clear => DaemonRename::Clear,
        DaemonNameUpdateDto::Set { value } => DaemonRename::Set(value),
    };
    let (connection_id, daemon) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.rename_daemon(&daemon_id, rename).await
        })
        .await?;
    Ok(LocalServerResult::DaemonMutation(DaemonMutationResultDto {
        connection_id,
        daemon: daemon.into(),
    }))
}

pub(super) async fn revoke_daemon(
    state: &LocalServerState,
    connection_id: &str,
    daemon_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let daemon_id = daemon_id.to_owned();
    let (connection_id, daemon) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.revoke_daemon(&daemon_id).await
        })
        .await?;
    Ok(LocalServerResult::DaemonMutation(DaemonMutationResultDto {
        connection_id,
        daemon: daemon.into(),
    }))
}

pub(super) async fn list_project_locations(
    state: &LocalServerState,
    connection_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let (connection_id, project_locations) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.list_project_locations().await
        })
        .await?;
    Ok(LocalServerResult::ProjectLocations(
        ProjectLocationsSnapshotDto {
            connection_id,
            project_locations,
        },
    ))
}

pub(super) async fn set_project_location(
    state: &LocalServerState,
    connection_id: &str,
    project_id: ProjectId,
    location_id: Uuid,
    enabled: bool,
) -> Result<LocalServerResult, ApiError> {
    let (connection_id, ()) = with_daemon_connection(state, connection_id, |client| async move {
        client
            .set_project_location(project_id, location_id, enabled)
            .await
    })
    .await?;
    Ok(LocalServerResult::ProjectLocationMutation(
        ProjectLocationMutationResultDto { connection_id },
    ))
}

pub(super) async fn list_task_placements(
    state: &LocalServerState,
    connection_id: &str,
    task_ids: &[TaskId],
) -> Result<LocalServerResult, ApiError> {
    let (connection_id, placements) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.task_placements(task_ids).await
        })
        .await?;
    Ok(LocalServerResult::TaskPlacements(
        TaskPlacementsSnapshotDto {
            connection_id,
            placements,
        },
    ))
}

pub(super) async fn place_tasks(
    state: &LocalServerState,
    connection_id: &str,
    task_ids: &[TaskId],
    change: &PlacementChange,
) -> Result<LocalServerResult, ApiError> {
    let (connection_id, results) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.place_tasks(task_ids, change).await
        })
        .await?;
    Ok(LocalServerResult::TaskPlacementResults(
        TaskPlacementResultsDto {
            connection_id,
            results,
        },
    ))
}

pub(super) async fn get_project_placement(
    state: &LocalServerState,
    connection_id: &str,
    project_id: ProjectId,
) -> Result<LocalServerResult, ApiError> {
    let (connection_id, placement) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.project_placement(project_id).await
        })
        .await?;
    Ok(LocalServerResult::ProjectPlacement(
        ProjectPlacementSnapshotDto {
            connection_id,
            placement,
        },
    ))
}

pub(super) async fn set_project_placement_policy(
    state: &LocalServerState,
    connection_id: &str,
    project_id: ProjectId,
    policy: Option<&PlacementPolicy>,
) -> Result<LocalServerResult, ApiError> {
    let (connection_id, policy) =
        with_daemon_connection(state, connection_id, |client| async move {
            client
                .set_project_placement_policy(project_id, policy)
                .await
        })
        .await?;
    Ok(LocalServerResult::ProjectPolicyMutation(
        ProjectPolicyMutationResultDto {
            connection_id,
            policy,
        },
    ))
}

pub(super) async fn get_task_placement_policy(
    state: &LocalServerState,
    connection_id: &str,
    task_id: TaskId,
) -> Result<LocalServerResult, ApiError> {
    let (connection_id, policy) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.task_placement_policy(task_id).await
        })
        .await?;
    Ok(LocalServerResult::TaskPlacementPolicy(
        TaskPlacementPolicySnapshotDto {
            connection_id,
            policy,
        },
    ))
}

pub(super) async fn set_task_placement_additions(
    state: &LocalServerState,
    connection_id: &str,
    task_id: TaskId,
    additions: Option<&PlacementPolicy>,
) -> Result<LocalServerResult, ApiError> {
    let (connection_id, policy) =
        with_daemon_connection(state, connection_id, |client| async move {
            client
                .set_task_placement_additions(task_id, additions)
                .await
        })
        .await?;
    Ok(LocalServerResult::TaskPlacementPolicy(
        TaskPlacementPolicySnapshotDto {
            connection_id,
            policy,
        },
    ))
}

pub(super) async fn preview_requirements(
    state: &LocalServerState,
    connection_id: &str,
    draft: &RequirementsDraft,
) -> Result<LocalServerResult, ApiError> {
    let (connection_id, preview) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.preview_requirements(draft).await
        })
        .await?;
    Ok(LocalServerResult::RequirementsPreview(
        RequirementsPreviewSnapshotDto {
            connection_id,
            preview,
        },
    ))
}

pub(super) async fn save_requirements(
    state: &LocalServerState,
    connection_id: &str,
    draft: &RequirementsDraft,
) -> Result<LocalServerResult, ApiError> {
    let (connection_id, saved) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.save_requirements(draft).await
        })
        .await?;
    Ok(LocalServerResult::RequirementsMutation(
        RequirementsMutationResultDto {
            connection_id,
            saved,
        },
    ))
}

pub(super) async fn change_project_repository(
    state: &LocalServerState,
    connection_id: &str,
    change: &RepositoryChange,
) -> Result<LocalServerResult, ApiError> {
    let (connection_id, repository) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.change_project_repository(change).await
        })
        .await?;
    Ok(LocalServerResult::ProjectRepositoryMutation(
        ProjectRepositoryMutationResultDto {
            connection_id,
            repository,
        },
    ))
}

pub(super) async fn list_capability_evidence(
    state: &LocalServerState,
    connection_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let (connection_id, daemons) =
        with_daemon_connection(state, connection_id, |client| async move {
            client.capability_evidence().await
        })
        .await?;
    Ok(LocalServerResult::CapabilityEvidence(
        CapabilityEvidenceSnapshotDto {
            connection_id,
            daemons,
        },
    ))
}

pub(super) async fn read_remote_workspace(
    state: &LocalServerState,
    connection_id: &str,
    target: WorkspaceReadTarget,
    operation: WorkspaceReadOperation,
) -> Result<LocalServerResult, ApiError> {
    let (connection_id, answer) =
        with_daemon_connection(state, connection_id, |client| async move {
            Ok(read_from_owner(&client, target, operation).await)
        })
        .await?;
    let answer = answer.map_err(|error| {
        let code = match &error {
            WorkspaceReadError::Transport(_) => "unavailable",
            WorkspaceReadError::Unavailable => "location_unavailable",
            WorkspaceReadError::TimedOut => "location_timed_out",
            WorkspaceReadError::Malformed => "malformed_response",
        };
        ApiError::new(code, error.to_string())
    })?;
    Ok(LocalServerResult::RemoteWorkspace(
        RemoteWorkspaceSnapshotDto {
            connection_id,
            answer,
        },
    ))
}

pub(super) async fn list_notifications(
    state: &LocalServerState,
    after_inserted_at: Option<String>,
    after_id: Option<NotificationId>,
    limit: Option<u32>,
    unread_only: bool,
) -> Result<LocalServerResult, ApiError> {
    let after = match (after_inserted_at, after_id) {
        (Some(inserted_at), Some(id)) => Some(NotificationCursor {
            inserted_at: chrono::DateTime::parse_from_rfc3339(&inserted_at)
                .map_err(|error| {
                    ApiError::bad_request(format!("Invalid notification cursor timestamp: {error}"))
                })?
                .to_utc(),
            id,
        }),
        (None, None) => None,
        _ => {
            return Err(ApiError::bad_request(
                "after_inserted_at and after_id must be provided together",
            ));
        }
    };
    let client = state.require_sacrum().await?;
    let page = client
        .list_notifications(NotificationPageQuery {
            after,
            limit: limit.map(|v| v as usize),
            unread_only,
        })
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::NotificationPage(page))
}

pub(super) async fn mark_notifications_read(
    state: &LocalServerState,
    ids: &[NotificationId],
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let updated = client
        .mark_notifications_read(ids)
        .await
        .map_err(sacrum_err)?;
    Ok(LocalServerResult::Notifications(updated))
}
