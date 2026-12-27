import { useCallback } from "react";
import { commands, type ProjectScope } from "../bindings";
import { upsertTaskInQueryCache, watchCachedTask } from "../query";
import { retainedProject } from "../query/retainedProject";
import { getConnectionGeneration } from "../stores/projectSelection";

const pendingRefreshes = new Map<string, { dirty: boolean }>();

function isDirty(request: { dirty: boolean }): boolean {
  return request.dirty;
}

async function refreshTaskOnce(
  taskId: string,
  scope: ProjectScope,
  generation: number,
  request: { dirty: boolean },
  logPrefix: string
): Promise<boolean> {
  request.dirty = false;
  const overtaken = watchCachedTask(taskId, scope);
  const result = await commands.getTask(taskId, scope);
  if (generation !== getConnectionGeneration() || !retainedProject({ scope }))
    return false;
  if (result.status !== "ok") {
    console.warn(
      `[${logPrefix}] Failed to refresh task ${taskId.slice(0, 6)} after realtime change: ${result.error.message}`
    );
    return true;
  }
  // An event may have changed or deleted the task after this answer was read.
  if (overtaken()) request.dirty = true;
  if (!isDirty(request)) upsertTaskInQueryCache(result.data, scope);
  return true;
}

export function useRefreshTaskForRealtimeChange(logPrefix: string) {
  return useCallback(
    async (taskId: string, scope: ProjectScope) => {
      const generation = getConnectionGeneration();
      const key = JSON.stringify([
        generation,
        scope.connection_id,
        scope.project_id,
        taskId,
      ]);
      const pending = pendingRefreshes.get(key);
      if (pending) {
        pending.dirty = true;
        return;
      }
      const request = { dirty: false };
      pendingRefreshes.set(key, request);
      try {
        do {
          const keepGoing = await refreshTaskOnce(
            taskId,
            scope,
            generation,
            request,
            logPrefix
          );
          if (!keepGoing) return;
        } while (isDirty(request));
      } finally {
        pendingRefreshes.delete(key);
      }
    },
    [logPrefix]
  );
}
