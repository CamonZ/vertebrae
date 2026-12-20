import { commands, type PipelineStep, type ProjectScope } from "../../bindings";
import { queryClient, queryKeys, unwrapCommand } from "../../query";
import { useProjectQueryTarget, type ProjectTarget } from "../../query/projectTarget";
import { requireProjectScope } from "../../stores/projectSelection";
import { workflowUpdate, type WorkflowPatch } from "./workflowFields";
import { reorderSteps } from "./workflowSteps";

export function refreshWorkflowTopology(scope: ProjectScope) {
  return queryClient.invalidateQueries({ queryKey: queryKeys.pipelineSummary(scope), exact: true });
}

function stepOrderUpdate(stepId: string, order: number) {
  return {
    step_id: stepId,
    name: null,
    goal: null,
    harness: null,
    order,
    transitions_to: null,
  };
}

export function useWorkflowEdits(workflowId: string, target: ProjectTarget) {
  const { scope } = useProjectQueryTarget(target);

  const mutate = async (change: (owner: ProjectScope) => Promise<unknown>) => {
    const owner = requireProjectScope(scope);
    await change(owner);
    await refreshWorkflowTopology(owner);
  };

  const save = (patch: WorkflowPatch) =>
    mutate((owner) => unwrapCommand(commands.updateWorkflow(owner, workflowUpdate(workflowId, patch))));

  const remove = () => mutate((owner) => unwrapCommand(commands.deleteWorkflow(owner, workflowId)));

  const reorder = (steps: readonly PipelineStep[], from: number, to: number) =>
    mutate((owner) =>
      Promise.all(
        reorderSteps(steps, from, to).map(({ stepId, order }) =>
          unwrapCommand(commands.updateStep(stepOrderUpdate(stepId, order), owner)),
        ),
      ),
    );

  const refresh = () => refreshWorkflowTopology(requireProjectScope(scope));

  const removeStep = (stepId: string) => mutate((owner) => unwrapCommand(commands.deleteStep(stepId, owner)));

  const addRoute = (toWorkflowId: string) =>
    mutate((owner) => unwrapCommand(commands.createWorkflowTransition(owner, workflowId, toWorkflowId, null, null)));

  const removeRoute = (toWorkflowId: string) =>
    mutate((owner) => unwrapCommand(commands.deleteWorkflowTransition(owner, workflowId, toWorkflowId)));

  return { scope, save, remove, reorder, refresh, removeStep, addRoute, removeRoute };
}
