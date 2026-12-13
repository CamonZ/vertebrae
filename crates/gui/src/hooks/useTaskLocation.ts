import { useQuery } from "@tanstack/react-query";
import { commands, type ProjectScope, type Task } from "../bindings";
import { queryKeys, unwrapCommand } from "../query";
import { useSelectedProjectScope } from "../stores/projectSelection";
import { resolveTaskLocation, type TaskLocation } from "../utils/taskLocation";

export function useTaskLocation(
  task: Task | null | undefined,
  owner?: ProjectScope | null
): TaskLocation {
  const selectedScope = useSelectedProjectScope();
  const scope = owner === undefined ? selectedScope : owner;
  const canQuery = owner === undefined || scope !== null;
  const stepId = task?.current_step_id ?? "";
  const workflowId = task?.workflow_id ?? "";

  const stepQuery = useQuery({
    queryKey: queryKeys.steps.byId(scope, stepId),
    queryFn: () => unwrapCommand(commands.getStep(stepId, scope)),
    enabled: canQuery && Boolean(stepId),
  });

  const workflowsQuery = useQuery({
    queryKey: queryKeys.workflows.list(scope),
    queryFn: () => unwrapCommand(commands.listWorkflows(scope)),
    enabled: canQuery && Boolean(stepId || workflowId),
  });

  const resolvedWorkflowId = task?.workflow_id ?? stepQuery.data?.workflow_id;
  const workflow = workflowsQuery.data?.find(
    (candidate) => candidate.id === resolvedWorkflowId
  );

  return resolveTaskLocation(
    task ?? { workflow_id: null, current_step_id: null },
    canQuery ? stepQuery.data : undefined,
    canQuery ? workflow : undefined
  );
}
