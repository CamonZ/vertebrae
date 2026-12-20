import { useMemo } from "react";
import type { PipelineWorkflow } from "../../bindings";
import type { ProjectTarget } from "../../query/projectTarget";
import { useUIStore } from "../../stores/uiStore";

export interface WorkflowNavigation {
  openWorkflow: (workflowId: string) => void;
  openStep: (workflowId: string, stepId: string) => void;
  workflowName: (workflowId: string) => string;
}

export function useWorkflowNavigation(workflows: readonly PipelineWorkflow[], target: ProjectTarget): WorkflowNavigation {
  return useMemo(() => {
    const names = new Map(workflows.map((workflow) => [workflow.id, workflow.name.trim() || "Unnamed workflow"]));

    return {
      openWorkflow: (workflowId) => { useUIStore.getState().openWorkflow(workflowId, target); },
      openStep: (workflowId, stepId) => { useUIStore.getState().openStep(stepId, workflowId, target); },
      workflowName: (workflowId) => names.get(workflowId) ?? workflowId,
    };
  }, [workflows, target]);
}
