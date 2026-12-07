import {
  listenUntilDisposed,
  getConnectionGeneration,
  useConnectionGeneration,
} from "../stores/projectSelection";
import { retainedProject } from "../query/retainedProject";
import { useEffect, useCallback } from "react";
import { events, type TaskRunChangedEvent } from "../bindings";

import {
  queryClient,
  queryKeys,
  replaceTaskRunControlsInQueryCache,
  upsertTaskRunInHistoryCache,
  upsertTaskRunInQueryCache,
} from "../query";
import { isActiveRunStatus } from "../utils/runState";

interface UseTaskRunChangeListenerOptions {
  /** Whether the listener is enabled (default: true) */
  enabled?: boolean;
}

/**
 * Applies TaskRun websocket payloads directly to GUI state. The server-provided
 * TaskRun and task projections feed the run history and task surfaces.
 * Eligibility is always supplied by Sacrum.
 */
export function useTaskRunChangeListener(
  options: UseTaskRunChangeListenerOptions = {}
) {
  const { enabled = true } = options;
  const connection = useConnectionGeneration();

  const handleTaskRunChanged = useCallback(
    (event: { payload: TaskRunChangedEvent }) => {
      if (connection !== getConnectionGeneration()) return;
      const scope = retainedProject(event.payload);
      if (!scope) return;

      const { task_id, task_run, run_controls } = event.payload;

      if (task_run) {
        upsertTaskRunInQueryCache(task_run, scope);
        upsertTaskRunInHistoryCache(task_run, scope);
      }

      if (run_controls.kind === "present") {
        replaceTaskRunControlsInQueryCache(
          task_id,
          run_controls.controls,
          scope
        );
      } else if (task_run && !isActiveRunStatus(task_run.status)) {
        // The terminal row retires only its own active projection. Until the
        // task fetch returns, eligibility for that projection is unknown.
        replaceTaskRunControlsInQueryCache(task_id, null, scope, task_run.id);
        for (const queryKey of [
          queryKeys.tasks.lists(scope),
          queryKeys.tasks.detail(scope, task_id),
          queryKeys.tasks.ready(scope),
        ]) {
          void queryClient.invalidateQueries({ queryKey });
        }
      } else {
        console.error(
          `[TaskRunChangeListener] Missing valid run_controls projection for ${task_id}`
        );
      }
    },
    [connection]
  );

  useEffect(() => {
    if (!enabled) {
      return;
    }

    return listenUntilDisposed(
      events.taskRunChangedEvent,
      handleTaskRunChanged
    );
  }, [enabled, handleTaskRunChanged]);
}
