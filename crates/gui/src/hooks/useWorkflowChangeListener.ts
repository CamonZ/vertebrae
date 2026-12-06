import { useRetainedEventListener } from "./useRetainedEventListener";

import {
  removeWorkflowFromQueryCache,
  upsertWorkflowInQueryCache,
} from "../query";

/** Options for the workflow change listener hook */
interface UseWorkflowChangeListenerOptions {
  /** Whether the listener is enabled (default: true) */
  enabled?: boolean;
}

/**
 * Hook that listens to WorkflowChangedEvent from Tauri and applies entity data
 * directly to the TanStack Query cache. No REST refetch is needed since WS payloads
 * carry the full entity.
 *
 * @param options - Configuration options for the listener
 */
export function useWorkflowChangeListener(
  options: UseWorkflowChangeListenerOptions = {}
) {
  const { enabled = true } = options;

  useRetainedEventListener(
    "workflowChangedEvent",
    (payload) => {
      const { scope } = payload;

      const { workflow_id, change_type, workflow } = payload;

      console.debug(
        `[WorkflowChangeListener] Received ${change_type} event for workflow ${workflow_id.slice(0, 6)}`
      );

      if (change_type === "Deleted") {
        removeWorkflowFromQueryCache(workflow_id, scope);
      } else if (workflow) {
        upsertWorkflowInQueryCache(workflow, scope);
      }
    },
    enabled
  );
}
