import { useEffect, useCallback } from "react";
import { events, type TaskRunChangedEvent } from "../bindings";
import {
  getProjectScopeGeneration,
  useProjectScopeGeneration,
} from "../stores/projectScopedStores";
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
  const projectScopeGeneration = useProjectScopeGeneration();

  const handleTaskRunChanged = useCallback(
    (event: { payload: TaskRunChangedEvent }) => {
      if (projectScopeGeneration !== getProjectScopeGeneration()) return;

      const { task_id, task_run, run_controls } = event.payload;

      if (task_run) {
        upsertTaskRunInQueryCache(task_run, projectScopeGeneration);
        upsertTaskRunInHistoryCache(task_run, projectScopeGeneration);
      }

      if (run_controls.kind === "present") {
        replaceTaskRunControlsInQueryCache(
          task_id,
          run_controls.controls,
          projectScopeGeneration
        );
      } else if (task_run && !isActiveRunStatus(task_run.status)) {
        // The terminal row retires only its own active projection. Until the
        // task fetch returns, eligibility for that projection is unknown.
        replaceTaskRunControlsInQueryCache(
          task_id,
          null,
          projectScopeGeneration,
          task_run.id
        );
        for (const queryKey of [
          queryKeys.tasks.lists(projectScopeGeneration),
          queryKeys.tasks.detail(projectScopeGeneration, task_id),
          queryKeys.tasks.ready(projectScopeGeneration),
        ]) {
          void queryClient.invalidateQueries({ queryKey });
        }
      } else {
        console.error(
          `[TaskRunChangeListener] Missing valid run_controls projection for ${task_id}`
        );
      }
    },
    [projectScopeGeneration]
  );

  useEffect(() => {
    if (!enabled) {
      return;
    }

    const unlistenPromise =
      events.taskRunChangedEvent.listen(handleTaskRunChanged);

    return () => {
      unlistenPromise.then((unlisten) => unlisten());
    };
  }, [enabled, handleTaskRunChanged]);
}
