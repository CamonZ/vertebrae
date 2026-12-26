import { useContext, useSyncExternalStore } from "react";
import { QueryClientContext } from "@tanstack/react-query";
import type { ProjectScope, Task } from "../bindings";
import { queryClient } from "../query/queryClient";
import { queryKeys } from "../query/queryKeys";
import { useSelectedProjectScope } from "../stores/projectSelection";

function findTaskKey(tasks: readonly Task[] | undefined, taskId: string): string | null {
  return tasks?.find((task) => task.id === taskId)?.key ?? null;
}

function readCachedTaskKey(
  client: typeof queryClient,
  scope: ProjectScope | null,
  taskId: string | null | undefined
): string | null {
  if (!taskId) return null;
  const detailKey = client.getQueryData<Task>(queryKeys.tasks.detail(scope, taskId))?.key;
  if (detailKey) return detailKey;
  for (const [, tasks] of client.getQueriesData<Task[]>({
    queryKey: queryKeys.tasks.lists(scope),
  })) {
    const key = findTaskKey(tasks, taskId);
    if (key) return key;
  }
  return findTaskKey(client.getQueryData<Task[]>(queryKeys.tasks.ready(scope)), taskId);
}

/**
 * Reactively reads a cached task's readable key (`VTB-N`) from TanStack Query
 * without issuing an extra IPC request. Updates in place when realtime events
 * or refreshed task lists replace cached records.
 */
export function useCachedTaskKey(
  taskId: string | null | undefined,
  scope?: ProjectScope | null
): string | null {
  const client = useContext(QueryClientContext) ?? queryClient;
  const selectedScope = useSelectedProjectScope();
  const effectiveScope = scope === undefined ? selectedScope : scope;

  return useSyncExternalStore(
    (onStoreChange) => {
      if (!taskId) return () => {};
      return client.getQueryCache().subscribe(onStoreChange);
    },
    () => readCachedTaskKey(client, effectiveScope, taskId),
    () => null
  );
}
