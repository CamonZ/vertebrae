import type {
  Level, PipelineStep, PipelineSummary, PipelineWorkflow, PipelineWorkflowTransition,
  Step, StepTransitionChangedEvent, TaskChangedEvent, TaskRunStepChangedEvent,
  TaskStepChangedEvent, Workflow, WorkflowTransitionChangedEvent,
} from "../bindings";
import { isActiveRunStatus } from "../utils/runState";

export const PIPELINE_LEVELS: readonly Level[] = ["epic", "ticket", "task"];

export type PipelineTaskAction =
  | { domain: "task"; type: "created"; task: { current_step_id?: string | null; level: Level | null; archived?: boolean | null } }
  | { domain: "task"; type: "updated"; event: TaskChangedEvent }
  | { domain: "task"; type: "deleted"; event: TaskChangedEvent }
  | { domain: "task"; type: "step_changed"; event: TaskStepChangedEvent }
  | { domain: "task"; type: "run_step_changed"; event: TaskRunStepChangedEvent };

export type PipelineTopologyAction =
  | { domain: "topology"; type: "workflow_created"; workflow: Workflow }
  | { domain: "topology"; type: "workflow_updated"; workflow: Workflow }
  | { domain: "topology"; type: "workflow_deleted"; workflowId: string }
  | { domain: "topology"; type: "step_created"; step: Step }
  | { domain: "topology"; type: "step_updated"; step: Step }
  | { domain: "topology"; type: "step_deleted"; stepId: string; workflowId: string };

export type PipelineTransitionAction =
  | { domain: "transition"; type: "step_upserted"; event: StepTransitionChangedEvent }
  | { domain: "transition"; type: "step_deleted"; event: StepTransitionChangedEvent }
  | { domain: "transition"; type: "workflow_created"; event: WorkflowTransitionChangedEvent }
  | { domain: "transition"; type: "workflow_deleted"; event: WorkflowTransitionChangedEvent };

export type PipelineSummaryAction = PipelineTaskAction | PipelineTopologyAction | PipelineTransitionAction;

function assertNever(value: never): never {
  throw new Error(`Unhandled pipeline summary action: ${JSON.stringify(value)}`);
}

const replaceAt = <T,>(items: readonly T[], index: number, next: T): T[] =>
  items.map((item, i) => (i === index ? next : item));

const removeAt = <T,>(items: readonly T[], index: number): T[] =>
  items.filter((_, i) => i !== index);

function insertSorted<T>(items: readonly T[], next: T, keyOf: (item: T) => number): T[] {
  const key = keyOf(next);
  const idx = items.findIndex((item) => keyOf(item) > key);
  return idx < 0 ? [...items, next] : [...items.slice(0, idx), next, ...items.slice(idx)];
}

function updateWorkflow(
  summary: PipelineSummary, workflowId: string, updater: (wf: PipelineWorkflow) => PipelineWorkflow | null,
): PipelineSummary {
  const idx = summary.workflows.findIndex((wf) => wf.id === workflowId);
  const wf = idx >= 0 ? summary.workflows[idx] : undefined;
  const next = wf ? updater(wf) : null;
  return !next || next === wf ? summary : { ...summary, workflows: replaceAt(summary.workflows, idx, next) };
}

function updateStep(
  summary: PipelineSummary, stepId: string, updater: (step: PipelineStep) => PipelineStep | null,
): PipelineSummary {
  for (const [wi, wf] of summary.workflows.entries()) {
    const si = wf.workflow_steps.findIndex((s) => s.id === stepId);
    const step = si >= 0 ? wf.workflow_steps[si] : undefined;
    if (!step) continue;
    const next = updater(step);
    if (!next || next === step) return summary;
    const nextWf: PipelineWorkflow = { ...wf, workflow_steps: replaceAt(wf.workflow_steps, si, next) };
    return { ...summary, workflows: replaceAt(summary.workflows, wi, nextWf) };
  }
  return summary;
}

function applyStepDelta(
  summary: PipelineSummary, stepId: string, level: Level, taskDelta: number, activeDelta: number,
): PipelineSummary {
  if (taskDelta === 0 && activeDelta === 0) return summary;
  return updateStep(summary, stepId, (step) => ({
    ...step,
    task_counts: { ...step.task_counts, [level]: Math.max(0, step.task_counts[level] + taskDelta) },
    pipeline_counts: {
      ...step.pipeline_counts,
      [level]: Math.max(0, step.pipeline_counts[level] + taskDelta),
      active: Math.max(0, step.pipeline_counts.active + activeDelta),
    },
    active_count: Math.max(0, step.active_count + activeDelta),
  }));
}

function applyBucketDelta(
  summary: PipelineSummary, stepId: string | null | undefined,
  level: Level | null | undefined, archived: boolean | null | undefined, delta: number,
): PipelineSummary {
  return !stepId || !level || archived ? summary : applyStepDelta(summary, stepId, level, delta, 0);
}

function applyTaskUpdated(summary: PipelineSummary, event: TaskChangedEvent): PipelineSummary {
  const { task, previous } = event;
  if (!task || !previous) return summary;
  const beforeLevel = previous.level === undefined ? task.level : previous.level;
  const afterArchived = Boolean(task.archived);
  const beforeArchived = previous.archived ?? afterArchived;
  if (beforeLevel === task.level && beforeArchived === afterArchived) return summary;
  const next = applyBucketDelta(summary, task.current_step_id, beforeLevel, beforeArchived, -1);
  return applyBucketDelta(next, task.current_step_id, task.level, afterArchived, 1);
}

function applyTaskStepChanged(summary: PipelineSummary, event: TaskStepChangedEvent): PipelineSummary {
  let current = summary;
  if (event.from_step_id) current = applyStepDelta(current, event.from_step_id, event.level, -1, 0);
  if (event.to_step_id) current = applyStepDelta(current, event.to_step_id, event.level, 1, 0);
  return current;
}

function applyTaskRunStepChanged(summary: PipelineSummary, event: TaskRunStepChangedEvent): PipelineSummary {
  const { from_step_id, to_step_id, status, level } = event;
  if (from_step_id && !to_step_id) return applyStepDelta(summary, from_step_id, level, 0, -1);
  let current = summary;
  if (from_step_id) current = applyStepDelta(current, from_step_id, level, -1, -1);
  if (to_step_id) current = applyStepDelta(current, to_step_id, level, 1, isActiveRunStatus(status) ? 1 : 0);
  return current;
}

const toPipelineWorkflow = (workflow: Workflow): PipelineWorkflow => ({
  id: workflow.id ?? "",
  name: workflow.name,
  description: workflow.description ?? null,
  initial_step_id: workflow.initial_step ?? null,
  kanban_column: workflow.kanban_column ?? null,
  factory_name: workflow.factory_name ?? null,
  is_default: workflow.is_default ?? false,
  display_order: workflow.order ?? 0,
  workflow_steps: [],
  transitions: [],
});

const toPipelineStep = (step: Step): PipelineStep => ({
  id: step.id ?? "",
  name: step.name,
  workflow_id: step.workflow_id,
  goal: step.goal ?? null,
  step_order: step.order,
  step_type: typeof step.step_type === "string" ? step.step_type : null,
  transitions_to: step.transitions_to,
  transition_sessions: step.transition_sessions ?? {},
  task_counts: { epic: 0, ticket: 0, task: 0 },
  pipeline_counts: { epic: 0, ticket: 0, task: 0, active: 0 },
  active_count: 0,
});

function applyWorkflowCreated(summary: PipelineSummary, workflow: Workflow): PipelineSummary {
  if (!workflow.id || summary.workflows.some((wf) => wf.id === workflow.id)) return summary;
  return {
    ...summary,
    workflows: insertSorted(summary.workflows, toPipelineWorkflow(workflow), (wf) => wf.display_order),
  };
}

function applyWorkflowUpdated(summary: PipelineSummary, workflow: Workflow): PipelineSummary {
  if (!workflow.id) return summary;
  const idx = summary.workflows.findIndex((wf) => wf.id === workflow.id);
  const existing = idx >= 0 ? summary.workflows[idx] : undefined;
  if (!existing) return applyWorkflowCreated(summary, workflow);
  const updated: PipelineWorkflow = {
    ...existing,
    name: workflow.name,
    description: workflow.description ?? null,
    initial_step_id: workflow.initial_step ?? null,
    kanban_column: workflow.kanban_column ?? null,
    factory_name: workflow.factory_name ?? null,
    is_default: workflow.is_default ?? existing.is_default,
    display_order: workflow.order ?? existing.display_order,
  };
  return { ...summary, workflows: insertSorted(removeAt(summary.workflows, idx), updated, (wf) => wf.display_order) };
}

function applyStepUpdated(summary: PipelineSummary, step: Step): PipelineSummary {
  if (!step.id) return summary;
  for (const [wi, wf] of summary.workflows.entries()) {
    const si = wf.workflow_steps.findIndex((s) => s.id === step.id);
    const existing = si >= 0 ? wf.workflow_steps[si] : undefined;
    if (!existing) continue;
    const updated: PipelineStep = {
      ...existing,
      name: step.name,
      goal: step.goal ?? null,
      step_order: step.order,
      step_type: typeof step.step_type === "string" ? step.step_type : existing.step_type,
    };
    const nextWf: PipelineWorkflow = { ...wf, workflow_steps: insertSorted(removeAt(wf.workflow_steps, si), updated, (s) => s.step_order) };
    return { ...summary, workflows: replaceAt(summary.workflows, wi, nextWf) };
  }
  return summary;
}

function withoutSession(
  sessions: PipelineStep["transition_sessions"], toStepId: string,
): PipelineStep["transition_sessions"] {
  return toStepId in sessions ? Object.fromEntries(Object.entries(sessions).filter(([key]) => key !== toStepId)) : sessions;
}

function withSession(
  sessions: PipelineStep["transition_sessions"], toStepId: string, session: StepTransitionChangedEvent["session"],
): PipelineStep["transition_sessions"] {
  if (!session) return withoutSession(sessions, toStepId);
  const current = sessions[toStepId];
  if (current && current.mode === session.mode && current.step_id === session.step_id) return sessions;
  return { ...sessions, [toStepId]: session };
}

function applyStepDeleted(summary: PipelineSummary, stepId: string, workflowId: string): PipelineSummary {
  return updateWorkflow(summary, workflowId, (wf) => {
    if (!wf.workflow_steps.some((s) => s.id === stepId)) return null;
    const workflow_steps = wf.workflow_steps
      .filter((s) => s.id !== stepId)
      .map((s) =>
        s.transitions_to.includes(stepId)
          ? {
              ...s,
              transitions_to: s.transitions_to.filter((id) => id !== stepId),
              transition_sessions: withoutSession(s.transition_sessions, stepId),
            }
          : s,
      );
    return { ...wf, workflow_steps };
  });
}

function applyStepTransition(summary: PipelineSummary, event: StepTransitionChangedEvent, mode: "upsert" | "delete"): PipelineSummary {
  const { from_step_id, to_step_id } = event;
  if (!from_step_id || !to_step_id) return summary;
  return updateStep(summary, from_step_id, (step) => {
    const hasEdge = step.transitions_to.includes(to_step_id);
    const nextTransitions =
      mode === "upsert"
        ? hasEdge ? step.transitions_to : [...step.transitions_to, to_step_id]
        : hasEdge ? step.transitions_to.filter((id) => id !== to_step_id) : step.transitions_to;
    const nextSessions =
      mode === "upsert"
        ? withSession(step.transition_sessions, to_step_id, event.session)
        : withoutSession(step.transition_sessions, to_step_id);
    return nextTransitions === step.transitions_to && nextSessions === step.transition_sessions
      ? null
      : { ...step, transitions_to: nextTransitions, transition_sessions: nextSessions };
  });
}

function applyWorkflowTransitionCreated(summary: PipelineSummary, event: WorkflowTransitionChangedEvent): PipelineSummary {
  const { transition_id, from_workflow_id, to_workflow_id, target_step_id, label } = event;
  if (!from_workflow_id || !to_workflow_id) return summary;
  return updateWorkflow(summary, from_workflow_id, (wf) => {
    if (wf.transitions.some((t) => t.id === transition_id)) return null;
    const next: PipelineWorkflowTransition = {
      id: transition_id, from_workflow_id, to_workflow_id,
      target_step_id: target_step_id ?? null, label: label ?? "",
    };
    return { ...wf, transitions: [...wf.transitions, next] };
  });
}

function applyWorkflowTransitionDeleted(summary: PipelineSummary, event: WorkflowTransitionChangedEvent): PipelineSummary {
  const { transition_id, from_workflow_id } = event;
  for (const [wi, wf] of summary.workflows.entries()) {
    if (from_workflow_id && wf.id !== from_workflow_id) continue;
    const idx = wf.transitions.findIndex((t) => t.id === transition_id);
    if (idx < 0) {
      if (from_workflow_id) return summary;
      continue;
    }
    return { ...summary, workflows: replaceAt(summary.workflows, wi, { ...wf, transitions: removeAt(wf.transitions, idx) }) };
  }
  return summary;
}

function reduceTaskAction(summary: PipelineSummary, action: PipelineTaskAction): PipelineSummary {
  switch (action.type) {
    case "created": return applyBucketDelta(summary, action.task.current_step_id, action.task.level, action.task.archived, 1);
    case "updated": return applyTaskUpdated(summary, action.event);
    case "deleted": return applyBucketDelta(summary, action.event.current_step_id, action.event.level, action.event.archived, -1);
    case "step_changed": return applyTaskStepChanged(summary, action.event);
    case "run_step_changed": return applyTaskRunStepChanged(summary, action.event);
    default: return assertNever(action);
  }
}

function reduceTopologyAction(summary: PipelineSummary, action: PipelineTopologyAction): PipelineSummary {
  switch (action.type) {
    case "workflow_created": return applyWorkflowCreated(summary, action.workflow);
    case "workflow_updated": return applyWorkflowUpdated(summary, action.workflow);
    case "workflow_deleted": {
      const idx = summary.workflows.findIndex((wf) => wf.id === action.workflowId);
      return idx < 0 ? summary : { ...summary, workflows: removeAt(summary.workflows, idx) };
    }
    case "step_created": {
      const { step } = action;
      if (!step.id) return summary;
      return updateWorkflow(summary, step.workflow_id, (wf) =>
        wf.workflow_steps.some((s) => s.id === step.id)
          ? null
          : { ...wf, workflow_steps: insertSorted(wf.workflow_steps, toPipelineStep(step), (s) => s.step_order) },
      );
    }
    case "step_updated": return applyStepUpdated(summary, action.step);
    case "step_deleted": return applyStepDeleted(summary, action.stepId, action.workflowId);
    default: return assertNever(action);
  }
}

function reduceTransitionAction(summary: PipelineSummary, action: PipelineTransitionAction): PipelineSummary {
  switch (action.type) {
    case "step_upserted": return applyStepTransition(summary, action.event, "upsert");
    case "step_deleted": return applyStepTransition(summary, action.event, "delete");
    case "workflow_created": return applyWorkflowTransitionCreated(summary, action.event);
    case "workflow_deleted": return applyWorkflowTransitionDeleted(summary, action.event);
    default: return assertNever(action);
  }
}

export function reducePipelineSummary(summary: PipelineSummary, action: PipelineSummaryAction): PipelineSummary {
  switch (action.domain) {
    case "task": return reduceTaskAction(summary, action);
    case "topology": return reduceTopologyAction(summary, action);
    case "transition": return reduceTransitionAction(summary, action);
    default: return assertNever(action);
  }
}
