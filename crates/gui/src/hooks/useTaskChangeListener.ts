import { mergeLatestTask } from "../utils/taskMerge";
import { useRetainedEventListener } from "./useRetainedEventListener";
import { isSelectedProject } from "../stores/projectSelection";
import { recordTaskChangeDuringRead } from "../query/taskListOptions";
import {
  type TaskRunStepChangedEvent,
  type TaskStepChangedEvent,
} from "../bindings";

import {
  queryClient,
  queryKeys,
  removeTaskFromQueryCache,
  updateTaskLocationInQueryCache,
  upsertTaskInQueryCache,
} from "../query";

/** Options for the task change listener hook */
interface UseTaskChangeListenerOptions {
  /** Whether the listener is enabled (default: true) */
  enabled?: boolean;
}

/**
 * Hook that listens to complete TaskChangedEvent projections from Tauri and
 * applies them directly to the TanStack Query cache.
 *
 * @param options - Configuration options for the listener
 */
export function useTaskChangeListener(
  options: UseTaskChangeListenerOptions = {}
) {
  const { enabled = true } = options;
  useRetainedEventListener(
    "taskChangedEvent",
    (payload) => {
      recordTaskChangeDuringRead(payload);
      const { scope } = payload;
      if (
        !isSelectedProject(scope) &&
        !queryClient
          .getQueryCache()
          .find({ queryKey: queryKeys.tasks.all(scope), exact: false })
      )
        return;

      const { task_id, change_type, task, archived } = payload;

      console.debug(
        `[TaskChangeListener] Received ${change_type} event for task ${task_id.slice(0, 6)}`
      );

      if (change_type === "Deleted" || archived) {
        removeTaskFromQueryCache(task_id, scope);
      } else if (task) {
        upsertTaskInQueryCache(task, scope, mergeLatestTask);
      } else {
        console.error(
          `[TaskChangeListener] Missing task projection for ${task_id}`
        );
      }
    },
    enabled
  );

  function handleTaskStepChanged(
    payload: TaskStepChangedEvent | TaskRunStepChangedEvent
  ) {
    const { scope } = payload;
    updateTaskLocationInQueryCache(
      payload.task_id,
      payload.to_step_id,
      "workflow_id" in payload ? payload.workflow_id : undefined,
      scope
    );
  }
  useRetainedEventListener(
    "taskStepChangedEvent",
    handleTaskStepChanged,
    enabled
  );
  useRetainedEventListener(
    "taskRunStepChangedEvent",
    handleTaskStepChanged,
    enabled
  );
}
