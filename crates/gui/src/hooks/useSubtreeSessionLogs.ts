import { useQueries } from "@tanstack/react-query";
import { queryClient } from "../query/queryClient";
import { belongsToCurrentConnection, useSelectedProjectScope } from "../stores/projectSelection";
import type { ProjectScope, SessionLog, StepExecution } from "../bindings";
import { executionHistory, type ExecutionLogBucket } from "../query/sessionLogs";
import { errorMessage } from "../query/commandResult";
export interface UseSubtreeSessionLogsResult {
  /** Map: execution_id -> SessionLog[] */
  logsByExecutionId: Record<string, SessionLog[]>;
  /** Map: execution_id -> merged logs and incrementally maintained cost. */
  logBucketsByExecutionId: Record<string, ExecutionLogBucket>;
  isLoading: boolean;
  error: string | null;
  refetch: () => void;
}

export function useExecutionBuckets(ids: readonly string[], scope: ProjectScope | null, fetch: boolean) {
  return useQueries(
    {
      queries: ids.map((id) => ({
        ...executionHistory(scope, id),
        enabled: fetch && (!scope || belongsToCurrentConnection(scope)),
      })),
      combine: (results) => {
        const logBucketsByExecutionId: Record<string, ExecutionLogBucket> = {};
        const logsByExecutionId: Record<string, SessionLog[]> = {};
        results.forEach(({ data }, index) => {
          const id = ids[index];
          if (data && id) {
            logBucketsByExecutionId[id] = data;
            logsByExecutionId[id] = data.logs;
          }
        });
        const failure = results.find((row) => row.error);
        return {
          logsByExecutionId,
          logBucketsByExecutionId,
          isLoading: results.some((row) => row.isFetching),
          error: failure ? errorMessage(failure.error) : null,
          refetch: () => Promise.all(results.map((row) => row.refetch())),
        };
      },
    },
    queryClient
  );
}
export function useSubtreeSessionLogs(
  executions: readonly StepExecution[],
  owner?: ProjectScope | null
): UseSubtreeSessionLogsResult {
  const selected = useSelectedProjectScope();
  const ids = [...new Set(executions.flatMap((e) => (e.id ? [e.id] : [])))].sort();
  return useExecutionBuckets(ids, owner ?? selected, true);
}
