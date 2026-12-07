import { useQuery, skipToken } from "@tanstack/react-query";
import { queryClient } from "../query/queryClient";
import {
  belongsToCurrentConnection,
  isSelectedProject,
  useConnectionGeneration,
  getConnectionGeneration,
  useSelectedProjectScope,
} from "../stores/projectSelection";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  type ProjectScope,
  type SessionLog,
  type StepExecution,
} from "../bindings";
import {
  logPartitionKey,
  type SessionLogState,
  selectSessionLogBucketsForExecutionIds,
  type ExecutionLogBucket,
} from "../stores/sessionLogStore";
import { errorMessage } from "../query/commandResult";
import {
  fetchExecutionLogs,
  observeExecutionLogs,
} from "../query/executionLogs";
import { useScopedSessionLogs } from "./useScopedSessionLogs";

export interface UseSubtreeSessionLogsResult {
  /** Map: execution_id -> SessionLog[] */
  logsByExecutionId: Record<string, SessionLog[]>;
  /** Map: execution_id -> merged logs and incrementally maintained cost. */
  logBucketsByExecutionId: Record<string, ExecutionLogBucket>;
  isLoading: boolean;
  error: string | null;
  refetch: () => void;
}

/**
 * Seeds fetched history into the same store that receives live log events.
 * Reconcile by identity, preserving updates received while a fetch is in flight;
 * row counts cannot establish whether a live bucket contains the fetched history.
 */
export function useSubtreeSessionLogs(
  executions: readonly StepExecution[],
  owner?: ProjectScope | null
): UseSubtreeSessionLogsResult {
  const selected = useSelectedProjectScope();
  const scope = owner ?? selected;
  const generation = useConnectionGeneration();
  const background = !!scope && !isSelectedProject(scope);
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const fetchSeqRef = useRef(0);

  const idsKey = executions
    .map((e) => e.id)
    .filter((id): id is string => !!id)
    .sort()
    .join("|");
  const ids = useMemo(() => (idsKey ? idsKey.split("|") : []), [idsKey]);

  const fetchAll = useCallback(async () => {
    const seq = ++fetchSeqRef.current;
    if (ids.length === 0 || (scope && !belongsToCurrentConnection(scope))) {
      setError(null);
      setIsLoading(false);
      return;
    }
    setIsLoading(true);
    setError(null);
    const isCurrent = () =>
      seq === fetchSeqRef.current && getConnectionGeneration() === generation;
    try {
      const results = await Promise.allSettled(
        ids.map((id) => fetchExecutionLogs(scope, id, isCurrent))
      );
      const failed = results.find((result) => result.status === "rejected");
      if (failed?.status === "rejected") throw failed.reason;
    } catch (error) {
      if (isCurrent()) setError(errorMessage(error));
    } finally {
      if (isCurrent()) setIsLoading(false);
    }
  }, [ids, scope, generation]);

  useEffect(() => {
    const fetchSequence = fetchSeqRef;
    void fetchAll();
    const stop =
      scope && observeExecutionLogs({ scope, ids, refetch: fetchAll });
    return () => {
      stop?.();
      ++fetchSequence.current;
    };
  }, [fetchAll, scope, ids]);

  const active = useScopedSessionLogs(background ? [] : ids);
  const retained = useQuery<SessionLogState>(
    {
      queryKey: logPartitionKey(background ? scope : null),
      queryFn: skipToken,
    },
    queryClient
  );
  const logBucketsByExecutionId = useMemo(
    () =>
      background
        ? selectSessionLogBucketsForExecutionIds(
            retained.data?.logsByExecutionId ?? {},
            ids
          )
        : active,
    [active, background, ids, retained.data]
  );

  const mergedLogsByExecutionId = useMemo(
    () =>
      Object.fromEntries(
        Object.entries(logBucketsByExecutionId).map(([id, bucket]) => [
          id,
          bucket.logs,
        ])
      ),
    [logBucketsByExecutionId]
  );

  return {
    logsByExecutionId: mergedLogsByExecutionId,
    logBucketsByExecutionId,
    isLoading,
    error,
    refetch: fetchAll,
  };
}
