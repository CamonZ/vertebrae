import { useQuery } from "@tanstack/react-query";
import { commands, type ProjectScope, type Step, type Task, type Workflow } from "../bindings";
import { queryKeys, unwrapCommand } from "../query";
import {
  SELECTED_PROJECT_TARGET,
  useProjectQueryTarget,
  type ProjectTarget,
} from "../query/projectTarget";
import { resolveTaskLocation, type TaskLocation } from "../utils/taskLocation";

export const stepQueryOptions = (scope: ProjectScope | null, stepId: string) => ({
  queryKey: queryKeys.steps.byId(scope, stepId),
  queryFn: () => unwrapCommand(commands.getStep(stepId, scope)),
});

export const workflowsQueryOptions = (scope: ProjectScope | null) => ({
  queryKey: queryKeys.workflows.list(scope),
  queryFn: () => unwrapCommand(commands.listWorkflows(scope)),
});

function selectTaskLocation(
  task: Task | null | undefined,
  canQuery: boolean,
  step: Step | null | undefined,
  workflows: readonly Workflow[] | undefined
): TaskLocation {
  const resolvedWorkflowId = task?.workflow_id ?? step?.workflow_id;
  const workflow = workflows?.find(
    (candidate) => candidate.id === resolvedWorkflowId
  );
  return resolveTaskLocation(
    task ?? { workflow_id: null, current_step_id: null },
    canQuery ? step : undefined,
    canQuery ? workflow : undefined
  );
}

export function useTaskLocation(
  task: Task | null | undefined,
  target: ProjectTarget = SELECTED_PROJECT_TARGET
): TaskLocation {
  const { scope, canQuery } = useProjectQueryTarget(target);
  const stepId = task?.current_step_id ?? "";
  const workflowId = task?.workflow_id ?? "";

  const stepQuery = useQuery({
    ...stepQueryOptions(scope, stepId),
    enabled: canQuery && Boolean(stepId),
  });

  const workflowsQuery = useQuery({
    ...workflowsQueryOptions(scope),
    enabled: canQuery && Boolean(stepId || workflowId),
  });

  return selectTaskLocation(
    task,
    canQuery,
    stepQuery.data,
    workflowsQuery.data
  );
}
