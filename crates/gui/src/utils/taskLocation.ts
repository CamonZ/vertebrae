import type { Step, StepType, Task, Workflow } from "../bindings";

export type TaskLocationStatus = "assigned" | "unassigned" | "unavailable";

export interface TaskLocation {
  status: TaskLocationStatus;
  workflowId: string | null;
  workflowName: string | null;
  stepId: string | null;
  stepName: string | null;
  stepType: StepType | null;
}

const UNASSIGNED_LOCATION: TaskLocation = {
  status: "unassigned",
  workflowId: null,
  workflowName: null,
  stepId: null,
  stepName: null,
  stepType: null,
};

const stepFields = (stepId: string | null, step: Step | null | undefined) =>
  stepId && step
    ? { assigned: true, stepName: step.name, stepType: step.step_type }
    : { assigned: false, stepName: null, stepType: null };

const locationStatus = (
  assignedStep: boolean,
  workflowId: string | null,
  workflow: Workflow | null | undefined
): TaskLocationStatus => (assignedStep && workflowId && workflow ? "assigned" : "unavailable");

export function resolveTaskLocation(
  task: Pick<Task, "workflow_id" | "current_step_id">,
  step: Step | null | undefined,
  workflow: Workflow | null | undefined
): TaskLocation {
  const stepId = task.current_step_id ?? null;
  const workflowId = task.workflow_id ?? step?.workflow_id ?? null;
  if (!stepId && !workflowId) return UNASSIGNED_LOCATION;
  const { assigned, stepName, stepType } = stepFields(stepId, step);
  return {
    status: locationStatus(assigned, workflowId, workflow),
    workflowId,
    workflowName: workflow?.name ?? null,
    stepId,
    stepName,
    stepType,
  };
}

export const taskLocationWorkflowLabel = (location: TaskLocation): string =>
  location.status === "unassigned" ? "Unassigned" : (location.workflowName ?? "Unavailable");

export const taskLocationStepLabel = (location: TaskLocation): string =>
  location.status === "unassigned" ? "Unassigned" : (location.stepName ?? "Unavailable");
