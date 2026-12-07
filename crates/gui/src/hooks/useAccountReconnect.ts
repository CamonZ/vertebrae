import {
  getConnectionGeneration,
  getProjectScopeGeneration,
  getSelectedProjectScope,
} from "../stores/projectSelection";
import { recoverExecutionLogs } from "../query/executionLogs";
import { discardRetainedNotificationHistory } from "../stores/notificationStore";
import { retainedProjectScopes } from "../query/retainedProject";
import { useEffect, useRef } from "react";
import { queryClient, queryKeys } from "../query";
import { reconcileActiveTaskRuns } from "../query/taskRunQueries";
import { loadNotificationHistory } from "./useNotificationChangeListener";
import { matchQuery } from "@tanstack/react-query";
import { useWebSocketStatus } from "./useWebSocketStatus";

let recovery = 0;

export function recoverAccountConnection() {
  const selected = getSelectedProjectScope();
  if (!selected) return;
  const generation = getConnectionGeneration();
  const request = ++recovery;
  const isCurrent = () =>
    generation === getConnectionGeneration() && request === recovery;
  discardRetainedNotificationHistory(selected);
  const scopes = retainedProjectScopes(selected.connection_id);
  if (!scopes.some((scope) => scope.project_id === selected.project_id))
    scopes.push(selected);
  for (const scope of scopes) {
    recoverExecutionLogs(scope, isCurrent);
    // A delta cannot repair a summary that missed events during the outage.
    queryClient.removeQueries({
      queryKey: queryKeys.pipelineSummary(scope),
      exact: true,
      type: "inactive",
    });
    const unfiltered = {
      queryKey: queryKeys.tasks.list(scope, null),
      exact: true,
    };
    void queryClient.invalidateQueries({ ...unfiltered, refetchType: "all" });
    void queryClient.invalidateQueries({
      queryKey: queryKeys.project(scope),
      predicate: (query) =>
        !matchQuery(unfiltered, query) &&
        !matchQuery({ queryKey: queryKeys.taskRuns.all(scope) }, query) &&
        !matchQuery({ queryKey: queryKeys.currentProject(scope) }, query),
    });
    reconcileActiveTaskRuns(scope);
  }
  void loadNotificationHistory(getProjectScopeGeneration());
}

/**
 * Realtime events keep cached run history current; a websocket outage may
 * drop some. Reconcile task projections, live runs and loaded history when
 * the socket rejoins the account channel.
 */
export function useAccountReconnect() {
  const status = useWebSocketStatus();
  const needsRecovery = useRef(true);

  useEffect(() => {
    if (status === "disconnected" || status === "reconnecting") {
      needsRecovery.current = true;
    } else if (status === "connected" && needsRecovery.current) {
      needsRecovery.current = false;
      recoverAccountConnection();
    }
  }, [status]);
}
