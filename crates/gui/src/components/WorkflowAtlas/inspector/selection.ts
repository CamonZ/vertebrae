import type { PipelineWorkflow } from "../../../bindings";
import type { Kind } from "../layout/types";

export type AtlasSelection =
  | { type: "workflow"; workflowId: string }
  | { type: "step"; workflowId: string; stepId: string };

export type WorkflowPanelSelection =
  | { type: "workflow"; workflow: PipelineWorkflow }
  | { type: "step"; workflow: PipelineWorkflow; stepId: string };

export interface WorkflowTargetIds {
  workflowId?: string | null;
  stepId?: string | null;
}

export function resolveWorkflowSelection(
  workflows: readonly PipelineWorkflow[],
  target: WorkflowTargetIds,
): WorkflowPanelSelection | null {
  const workflowId = target.workflowId?.trim() ?? "";
  const stepId = target.stepId?.trim() ?? "";

  if (stepId) {
    const candidates = workflowId ? workflows.filter((workflow) => workflow.id === workflowId) : workflows;
    const owner = candidates.find((workflow) => workflow.workflow_steps.some((step) => step.id === stepId));
    if (owner) return { type: "step", workflow: owner, stepId };
  }

  const workflow = workflowId ? workflows.find((candidate) => candidate.id === workflowId) : undefined;
  return workflow ? { type: "workflow", workflow } : null;
}

export function kindClass(kind: Kind): string {
  return "k-" + kind;
}
