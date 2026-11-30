import { useEffect, useRef } from "react";
import { queryClient, queryKeys, reconcileTaskRunHistory } from "../query";
import { reconcileActiveTaskRuns } from "../query/taskRunQueries";
import { useProjectScopeGeneration } from "../stores/projectScopedStores";
import { useWebSocketStatus } from "./useWebSocketStatus";

/**
 * Realtime events keep cached run history current; a websocket outage may
 * drop some. Reconcile task projections, live runs and loaded history when
 * the socket rejoins the project.
 */
export function useTaskRunHistoryReconciliation() {
  const generation = useProjectScopeGeneration();
  const status = useWebSocketStatus();
  const previous = useRef(status);

  useEffect(() => {
    const wasDown =
      previous.current === "reconnecting" ||
      previous.current === "disconnected";
    previous.current = status;
    if (status === "connected" && wasDown) {
      void queryClient.invalidateQueries({
        queryKey: queryKeys.tasks.all(generation),
      });
      reconcileActiveTaskRuns(generation);
      reconcileTaskRunHistory(generation);
    }
  }, [generation, status]);
}
