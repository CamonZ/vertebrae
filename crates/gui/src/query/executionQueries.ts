import type {
  ProjectScope,
  StepExecution,
  TaskSubtreeExecutionSummary,
} from "../bindings";
import { commands } from "../bindings";
import { unwrapCommand } from "./commandResult";
import { queryClient } from "./queryClient";
import { queryKeys } from "./queryKeys";
import { mergeFetchedStepExecutions } from "./serverCache";

export function taskExecutionsQueryOptions(
  scope: ProjectScope | null,
  taskId: string
) {
  const queryKey = queryKeys.executions.byTask(scope, taskId);

  return {
    queryKey,
    queryFn: async () => {
      const executionsAtFetchStart =
        queryClient.getQueryData<StepExecution[]>(queryKey);
      const fetchedExecutions = await unwrapCommand(
        commands.getTaskExecutions(taskId, scope)
      );
      const currentExecutions =
        queryClient.getQueryData<StepExecution[]>(queryKey);

      return mergeFetchedStepExecutions(
        fetchedExecutions,
        currentExecutions,
        executionsAtFetchStart
      );
    },
  };
}

export function stepExecutionQueryOptions(
  scope: ProjectScope | null,
  executionId: string
) {
  return {
    queryKey: queryKeys.executions.byId(scope, executionId),
    queryFn: async (): Promise<StepExecution | null> =>
      unwrapCommand(commands.getExecution(executionId, scope)),
  };
}

export function taskSubtreeExecutionSummaryQueryOptions(
  scope: ProjectScope | null,
  taskId: string
) {
  return {
    queryKey: queryKeys.executions.subtreeSummary(scope, taskId),
    queryFn: async (): Promise<TaskSubtreeExecutionSummary> =>
      unwrapCommand(commands.getTaskSubtreeExecutionSummary(taskId, scope)),
  };
}
