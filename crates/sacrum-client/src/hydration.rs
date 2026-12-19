use std::collections::HashMap;

use serde::Deserialize;
use vertebrae_core::models::{StepType, Task, Workflow};
use vertebrae_core::workflow_service::WorkflowInfo;
use vertebrae_core::{ServiceError, ServiceResult, StepId, WorkflowId, WorkflowSummary};

/// The step selection of `WorkflowFields`: enough to name and order steps
/// without decoding their configs.
#[derive(Debug, Clone, Deserialize)]
struct StepSummary {
    id: StepId,
    name: String,
    #[serde(default)]
    step_type: Option<String>,
    #[serde(default)]
    step_order: i32,
}

/// A `WorkflowFields` payload: the core workflow plus its step summaries.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct WorkflowWithStepSummaries {
    #[serde(flatten)]
    pub(crate) workflow: Workflow,
    #[serde(default)]
    workflow_steps: Vec<StepSummary>,
}

impl WorkflowWithStepSummaries {
    pub(crate) fn id(&self) -> ServiceResult<WorkflowId> {
        self.workflow.id.ok_or_else(|| {
            ServiceError::validation_failed(format!(
                "Workflow payload {:?} has no id",
                self.workflow.name
            ))
        })
    }

    pub(crate) fn summary(&self) -> ServiceResult<WorkflowSummary> {
        Ok(WorkflowSummary {
            id: self.id()?,
            name: self.workflow.name.clone(),
            description: self.workflow.description.clone(),
            step_count: self.workflow_steps.len(),
            is_default: self.workflow.is_default,
        })
    }

    pub(crate) fn task_progress(self, step: Option<StepId>) -> ServiceResult<WorkflowInfo> {
        let id = self.id()?;
        Ok(self.progress(id, StepSelection::Task(step)))
    }

    pub(crate) fn navigation(self, id: WorkflowId, step: Option<StepId>) -> WorkflowInfo {
        self.progress(id, StepSelection::Navigation(step))
    }

    fn progress(self, id: WorkflowId, selection: StepSelection) -> WorkflowInfo {
        let mut steps = self.workflow_steps;
        steps.sort_by_key(|step| step.step_order);

        let requested = match selection {
            StepSelection::Navigation(None) => steps.first().map(|step| step.id),
            StepSelection::Navigation(id) | StepSelection::Task(id) => id,
        };
        let position = requested.and_then(|id| steps.iter().position(|step| step.id == id));
        let current = position.map(|i| &steps[i]);
        let current_step_index = position.unwrap_or_default();
        let name_at = |i: usize| steps.get(i).map(|step| step.name.clone());

        let (current_step_id, next_step_name) = match selection {
            StepSelection::Task(id) => (id, name_at(current_step_index + 1)),
            StepSelection::Navigation(_) => (
                current.map(|step| step.id),
                position.and_then(|i| name_at(i + 1)),
            ),
        };

        WorkflowInfo {
            id: self.workflow.id.unwrap_or(id),
            name: self.workflow.name,
            current_step_id,
            current_step_name: current.map(|step| step.name.clone()).unwrap_or_default(),
            current_step_index,
            total_steps: steps.len(),
            prev_step_name: current_step_index.checked_sub(1).and_then(name_at),
            next_step_name,
        }
    }
}

#[derive(Clone, Copy)]
enum StepSelection {
    Task(Option<StepId>),
    Navigation(Option<StepId>),
}

#[derive(Default)]
pub(crate) struct WorkflowIndex {
    workflow_names: HashMap<WorkflowId, String>,
    step_names: HashMap<StepId, String>,
    step_types: HashMap<StepId, StepType>,
}

impl WorkflowIndex {
    pub(crate) fn new(workflows: Vec<WorkflowWithStepSummaries>) -> Self {
        let mut index = Self::default();
        for row in workflows {
            if let Some(id) = row.workflow.id {
                index.workflow_names.insert(id, row.workflow.name);
            }

            for step in row.workflow_steps {
                index.step_names.insert(step.id, step.name);
                if let Some(kind) = step.step_type {
                    index
                        .step_types
                        .insert(step.id, StepType::from_wire_str(&kind));
                }
            }
        }
        index
    }

    pub(crate) fn hydrate(&self, mut task: Task) -> Task {
        hydrate_task(
            &mut task,
            Some(&self.workflow_names),
            Some(&self.step_names),
            Some(&self.step_types),
        );
        task
    }

    pub(crate) fn hydrate_all(&self, tasks: Vec<Task>) -> Vec<Task> {
        tasks.into_iter().map(|task| self.hydrate(task)).collect()
    }
}

pub(crate) fn hydrate_task(
    task: &mut Task,
    workflow_names: Option<&HashMap<WorkflowId, String>>,
    step_names: Option<&HashMap<StepId, String>>,
    step_types: Option<&HashMap<StepId, StepType>>,
) {
    fn lookup<K: Eq + std::hash::Hash>(
        names: Option<&HashMap<K, String>>,
        id: Option<&K>,
    ) -> Option<String> {
        id.and_then(|id| names.and_then(|names| names.get(id).cloned()))
    }
    task.workflow_name = lookup(workflow_names, task.workflow_id.as_ref());
    task.step_name = lookup(step_names, task.current_step_id.as_ref());
    task.step_type = task
        .current_step_id
        .as_ref()
        .and_then(|id| step_types.and_then(|types| types.get(id).cloned()));
    if !task.blockers.is_empty() {
        task.dependency_ids = task.blockers.iter().map(|b| b.id).collect();
    }
    for related in task
        .blockers
        .iter_mut()
        .chain(task.dependents.iter_mut())
        .chain(task.children.iter_mut())
    {
        hydrate_task(related, workflow_names, step_names, step_types);
    }
}
