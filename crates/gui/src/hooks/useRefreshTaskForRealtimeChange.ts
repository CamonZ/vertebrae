import { useCallback } from "react";
import { commands, type ProjectScope } from "../bindings";
import { upsertTaskInQueryCache } from "../query";
import { retainedProject } from "../query/retainedProject";
import { getConnectionGeneration } from "../stores/projectSelection";

const pendingRefreshes = new Map<string, { dirty: boolean }>();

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
          request.dirty = false;
          const result = await commands.getTask(taskId, scope);
          if (
            generation !== getConnectionGeneration() ||
            !retainedProject({ scope })
          )
            return;
          if (result.status === "ok") {
            if (!request.dirty) upsertTaskInQueryCache(result.data, scope);
          } else {
            console.warn(
              `[${logPrefix}] Failed to refresh task ${taskId.slice(0, 6)} after realtime change: ${result.error.message}`
            );
          }
        } while (request.dirty);
      } finally {
        pendingRefreshes.delete(key);
      }
    },
    [logPrefix]
  );
}
