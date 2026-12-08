import { readListSnapshot } from "../query/listSnapshot";
import { useQuery } from "@tanstack/react-query";
import type { WorkflowTransitionDetails } from "../bindings";
import { commands } from "../bindings";
import { errorMessage, queryKeys, unwrapCommand } from "../query";
import { useSelectedProjectScope } from "../stores/projectSelection";
import { useWorkflows } from "./useWorkflows";

export function useWorkflowTransitions() {
  const generation = useSelectedProjectScope();
  const queryKey = queryKeys.workflowTransitions.list(generation);
  const query = useQuery({
    queryKey,
    queryFn: ({ signal }) =>
      readListSnapshot(queryKey, signal, () =>
        unwrapCommand(commands.listWorkflowTransitions(generation))
      ),
  });

  // Workflow names are canonical Workflow query data. The transition payload's
  // denormalized names are retained only for transport compatibility.
  const {
    workflows,
    isLoading: workflowsLoading,
    error: workflowsError,
  } = useWorkflows();
  const workflowNames = new Map(
    workflows.map((workflow) => [workflow.id, workflow.name])
  );
  const transitions = (query.data ?? []).map(
    (transition): WorkflowTransitionDetails => ({
      ...transition,
      from_workflow_name:
        workflowNames.get(transition.from_workflow_id) ??
        transition.from_workflow_id,
      to_workflow_name:
        workflowNames.get(transition.to_workflow_id) ??
        transition.to_workflow_id,
    })
  );

  return {
    transitions,
    isLoading: query.isLoading || workflowsLoading,
    error: query.error ? errorMessage(query.error) : workflowsError,
    refetch: () => {
      void query.refetch();
    },
  };
}
