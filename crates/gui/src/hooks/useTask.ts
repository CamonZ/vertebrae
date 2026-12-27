import type { ProjectScope } from "../bindings";
import { useQuery } from "@tanstack/react-query";
import { commands, type Task } from "../bindings";
import { useSelectedProjectScope } from "../stores/projectSelection";
import {
  errorMessage,
  hydrateActiveTaskRunsFromTasks,
  queryClient,
  queryKeys,
  unwrapCommand,
  watchCachedTask,
} from "../query";
import { mergeLatestTask } from "../utils/taskMerge";

const NO_TASK_SELECTED_KEY = "__vertebrae_no_task_selected__";

const MAX_DETAIL_READS = 3;

/**
 * Read a task, asking again when an event overtakes the answer. A task that
 * keeps changing settles for merging the last answer with the cached copy.
 */
async function readTaskDetail(
  scope: ProjectScope | null,
  id: string,
  signal: AbortSignal
): Promise<Task> {
  for (let attempt = 1; ; attempt++) {
    const overtaken = watchCachedTask(id, scope);
    const task = await unwrapCommand(commands.getTask(id, scope));
    signal.throwIfAborted();
    if (!overtaken()) return task;
    if (attempt < MAX_DETAIL_READS) continue;
    const current = queryClient.getQueryData<Task>(
      queryKeys.tasks.detail(scope, id)
    );
    return current ? mergeLatestTask(task, current) : task;
  }
}

/** The task detail query, shared by single and batched readers. */
export function taskDetailQueryOptions(
  generation: ProjectScope | null,
  id: string
) {
  return {
    queryKey: queryKeys.tasks.detail(generation, id),
    queryFn: async ({ signal }: { signal: AbortSignal }) => {
      const task = await readTaskDetail(generation, id, signal);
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
