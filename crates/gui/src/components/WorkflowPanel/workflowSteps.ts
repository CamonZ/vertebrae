import type { PipelineStep, PipelineWorkflow } from "../../bindings";

type OrderedStep = Pick<PipelineStep, "id" | "step_order">;
type NamedStep = Pick<PipelineStep, "id" | "name">;

export interface StepOrderUpdate {
  stepId: string;
  order: number;
}

export function orderedSteps(workflow: Pick<PipelineWorkflow, "workflow_steps">): PipelineStep[] {
  return workflow.workflow_steps.slice().sort((a, b) => a.step_order - b.step_order);
}

export function nextStepOrder(steps: readonly OrderedStep[]): number {
  return steps.reduce((next, step) => Math.max(next, step.step_order + 1), 0);
}

export function moveItem<T>(items: readonly T[], from: number, to: number): T[] {
  const moved = items.slice();
  const inRange = (index: number) => Number.isInteger(index) && index >= 0 && index < items.length;
  if (!inRange(from) || !inRange(to)) return moved;

  const [item] = moved.splice(from, 1) as [T];
  moved.splice(to, 0, item);

  return moved;
}

function orderSlots(steps: readonly OrderedStep[]): number[] {
  const slots = steps.map((step) => step.step_order);
  const distinct = slots.every((order, index) => index === 0 || order > (slots[index - 1] ?? order));

  return distinct ? slots : steps.map((_, index) => index);
}

export function reorderSteps(steps: readonly OrderedStep[], from: number, to: number): StepOrderUpdate[] {
  const slots = orderSlots(steps);
  const moved = moveItem(steps, from, to);

  return moved
    .map((step, index) => ({ step, order: slots[index] ?? index }))
    .filter(({ step, order }) => step.step_order !== order)
    .map(({ step, order }) => ({ stepId: step.id, order }));
}

export function transitionCandidates<S extends NamedStep>(
  steps: readonly S[],
  selfId: string | null,
  selected: readonly string[],
): S[] {
  const taken = new Set(selected);

  return steps.filter((step) => step.id !== selfId && !taken.has(step.id));
}

export function routeCandidates<W extends Pick<PipelineWorkflow, "id" | "name">>(
  workflows: readonly W[],
  workflow: Pick<PipelineWorkflow, "id" | "transitions">,
): W[] {
  const targeted = new Set(workflow.transitions.map((transition) => transition.to_workflow_id));

  return workflows
    .filter((candidate) => candidate.id !== workflow.id && !targeted.has(candidate.id))
    .sort((a, b) => a.name.localeCompare(b.name));
}

export interface InboundRoute {
  id: string;
  fromWorkflowId: string;
  label: string;
}

export function inboundRoutes(workflows: readonly PipelineWorkflow[], workflowId: string): InboundRoute[] {
  return workflows.flatMap((workflow) =>
    workflow.transitions
      .filter((transition) => transition.to_workflow_id === workflowId)
      .map((transition) => ({ id: transition.id, fromWorkflowId: transition.from_workflow_id, label: transition.label })),
  );
}

export function workflowTaskCount(workflow: Pick<PipelineWorkflow, "workflow_steps">): { total: number; running: number } {
  return workflow.workflow_steps.reduce(
    (sum, { pipeline_counts: counts }) => ({
      total: sum.total + counts.epic + counts.ticket + counts.task,
      running: sum.running + counts.active,
    }),
    { total: 0, running: 0 },
  );
}
