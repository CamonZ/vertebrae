import { useRetainedEventListener } from "./useRetainedEventListener";
import { refreshPlacementsOf } from "./useTaskPlacements";
import {
  invalidateSubtreeExecutionSummaries,
  queryClient,
  queryKeys,
  reloadRunHistory,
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

  useRetainedEventListener(
    "taskRunChangedEvent",
    ({ scope, task_id, task_run_id, task_run, run_controls }) => {
      reloadRunHistory(scope, task_run_id, task_run);
      // Events do not say what a run waits for or where it executes.
      refreshPlacementsOf(task_id);
      if (task_run) {
        upsertTaskRunInQueryCache(task_run, scope);
        upsertTaskRunInHistoryCache(task_run, scope);
        invalidateSubtreeExecutionSummaries(scope);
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
    enabled
  );
}
