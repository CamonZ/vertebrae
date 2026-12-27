import {
  getConnectionGeneration,
  getProjectScopeGeneration,
  getSelectedProjectScope,
} from "../stores/projectSelection";
import { executionHistory } from "../query/sessionLogs";
import { discardRetainedNotificationHistory } from "../stores/notificationStore";
import { retainedProjectScopes } from "../query/retainedProject";
import { useEffect, useRef } from "react";
import { queryClient, queryKeys } from "../query";
import { reconcileActiveTaskRuns } from "../query/taskRunQueries";
import { loadNotificationHistory } from "./useNotificationChangeListener";
import { matchQuery, type Query } from "@tanstack/react-query";
import { useWebSocketStatus } from "./useWebSocketStatus";

let recovery = 0;

/**
 * Invalidating a query that has never loaded joins the read already in flight,
 * as does refetching an unwatched one. That read may predate changes missed
 * during the outage, so replace every read the recovery did not renew.
 */
function renewPendingReads(
  matches: (query: Query) => boolean,
  recover: () => void
) {
  const pending = queryClient
    .getQueryCache()
    .findAll({ fetchStatus: "fetching", predicate: matches })
    .map((query) => ({ query, read: query.promise }));
  recover();
  for (const { query, read } of pending) {
    if (query.promise !== read) continue;
    // Silent cancellation hands callers of the old read the new answer.
    void query.cancel({ silent: true });
    // A failed read is reported through the query's own error state.
    void query.fetch().catch(() => undefined);
  }
}

/** Reads already in flight are kept if the socket was never seen down. */
export function recoverAccountConnection(afterOutage = true) {
  const selected = getSelectedProjectScope();
  if (!selected) return;
  const generation = getConnectionGeneration();
  const request = ++recovery;
  const isCurrent = () => generation === getConnectionGeneration() && request === recovery;
  discardRetainedNotificationHistory(selected);
  const scopes = retainedProjectScopes(selected.connection_id);
  if (!scopes.some((scope) => scope.project_id === selected.project_id)) scopes.push(selected);
  for (const scope of scopes) {
    for (const { queryKey } of queryClient
      .getQueryCache()
      .findAll({ queryKey: queryKeys.executionLogs(scope) })) {
      const id = queryKey.at(-1);
      if (typeof id !== "string") continue;
      void queryClient
        .cancelQueries({ queryKey })
        .then(async () => {
          if (isCurrent()) await queryClient.fetchQuery(executionHistory(scope, id));
        })
        .catch((error: unknown) => {
          console.warn("Could not recover execution logs", error);
        });
    }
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
    const recoverable = (query: Query) =>
      matchQuery({ queryKey: queryKeys.project(scope) }, query) &&
      !matchQuery({ queryKey: queryKeys.executionLogs(scope) }, query) &&
      !matchQuery({ queryKey: queryKeys.currentProject(scope) }, query);
    const recover = () => {
      void queryClient.invalidateQueries({ ...unfiltered, refetchType: "all" });
      void queryClient.invalidateQueries({
        predicate: (query) =>
          recoverable(query) &&
          !matchQuery(unfiltered, query) &&
          !matchQuery({ queryKey: queryKeys.taskRuns.all(scope) }, query),
      });
      reconcileActiveTaskRuns(scope);
    };
    if (afterOutage) renewPendingReads(recoverable, recover);
    else recover();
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
  const sawOutage = useRef(false);

  useEffect(() => {
    if (status === "disconnected" || status === "reconnecting") {
      needsRecovery.current = true;
      sawOutage.current = true;
    } else if (status === "connected" && needsRecovery.current) {
      needsRecovery.current = false;
      recoverAccountConnection(sawOutage.current);
      sawOutage.current = false;
    }
  }, [status]);
}
