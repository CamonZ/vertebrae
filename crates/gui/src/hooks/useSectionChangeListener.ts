import { useRetainedEventListener } from "./useRetainedEventListener";
import {
  queryClient,
  queryKeys,
  updateTaskSectionsInQueryCache,
} from "../query";

import { useRefreshTaskForRealtimeChange } from "./useRefreshTaskForRealtimeChange";

/** Options for the section change listener hook */
interface UseSectionChangeListenerOptions {
  /** Whether the listener is enabled (default: true) */
  enabled?: boolean;
}

/**
 * Hook that listens to SectionChangedEvent from Tauri and updates the
 * task's cached sections in TanStack Query when section payloads arrive.
 * Section payloads do not include a stable section id, and delete events carry
 * no section body, so every section event also refreshes the full task in the
 * background to reconcile ordering, refs, deletes, and task metadata.
 *
 * @param options - Configuration options for the listener
 */
export function useSectionChangeListener(
  options: UseSectionChangeListenerOptions = {}
) {
  const { enabled = true } = options;
  const fetchAndReconcileTask = useRefreshTaskForRealtimeChange(
    "SectionChangeListener"
  );

  useRetainedEventListener(
    "sectionChangedEvent",
    (payload) => {
      const { scope } = payload;
      const { task_id, change_type, section } = payload;

      console.debug(
        `[SectionChangeListener] Received ${change_type} event for task ${task_id.slice(0, 6)}`
      );

      if (section) {
        updateTaskSectionsInQueryCache(
          task_id,
          section,
          change_type === "Deleted" ? "remove" : "upsert",
          scope
        );
      }

      void fetchAndReconcileTask(task_id, scope);
    },
    enabled
  );
  useRetainedEventListener(
    "taskRelationsChangedEvent",
    (payload) => {
      if (
        queryClient.getQueryState(
          queryKeys.tasks.detail(payload.scope, payload.task_id)
        )
      ) {
        void fetchAndReconcileTask(payload.task_id, payload.scope);
      }
    },
    enabled
  );
}
