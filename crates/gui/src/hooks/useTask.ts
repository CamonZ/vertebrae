import type { ProjectScope } from "../bindings";
import { useQuery } from "@tanstack/react-query";
import { commands } from "../bindings";
import { useSelectedProjectScope } from "../stores/projectSelection";
import {
  errorMessage,
  hydrateActiveTaskRunsFromTasks,
  queryKeys,
  unwrapCommand,
} from "../query";

const NO_TASK_SELECTED_KEY = "__vertebrae_no_task_selected__";

/** The task detail query, shared by single and batched readers. */
export function taskDetailQueryOptions(
  generation: ProjectScope | null,
  id: string
) {
  return {
    queryKey: queryKeys.tasks.detail(generation, id),
    queryFn: async ({ signal }: { signal: AbortSignal }) => {
      const task = await unwrapCommand(commands.getTask(id, generation));
      signal.throwIfAborted();
      hydrateActiveTaskRunsFromTasks([task], generation);
      return task;
    },
  };
}

/**
 * Hook for fetching a single task.
 *
 * TanStack Query owns the server-state cache for task detail data.
 */
export function useTask(
  id: string | null | undefined,
  owner?: ProjectScope | null
) {
  const selected = useSelectedProjectScope();
  const viewScope = owner ?? selected;
  const taskId = id ?? NO_TASK_SELECTED_KEY;

  const query = useQuery({
    ...taskDetailQueryOptions(viewScope, taskId),
    enabled: Boolean(id),
  });

  return {
    task: query.data ?? null,
    isLoading: query.isLoading,
    error: query.error ? errorMessage(query.error) : null,
    refetch: () => {
      void query.refetch();
    },
  };
}
