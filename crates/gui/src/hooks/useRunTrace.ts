import { skipToken, useQuery } from "@tanstack/react-query";
import {
  commands,
  type SessionLog,
  type StepExecution,
  type TaskRunTrace,
  type ProjectScope,
} from "../bindings";
import {
  getConnectionGeneration,
  useSelectedProjectScope,
} from "../stores/projectSelection";
import {
  sessionLogs,
  type ExecutionLogBucket,
} from "../query/sessionLogs";
import { mergeFetchedSessionLogs } from "../query/mergeFetchedSessionLogs";
import { useSubtreeSessionLogs } from "./useSubtreeSessionLogs";
import {
  errorMessage,
  mergeFetchedTaskRunTrace,
  queryClient,
  queryKeys,
  unwrapCommand,
} from "../query";

function seedSessionLogs(
  logs: readonly SessionLog[],
  logsByExecutionIdAtFetchStart: Record<string, SessionLog[]>,
  scope: ProjectScope | null
) {
  if (logs.length === 0) return;
  const logsByExecutionId = new Map<string, SessionLog[]>();
  for (const log of logs) {
    if (!log.step_execution_id) continue;
    const bucket = logsByExecutionId.get(log.step_execution_id) ?? [];
    bucket.push(log);
    logsByExecutionId.set(log.step_execution_id, bucket);
  }
  for (const [executionId, bucket] of logsByExecutionId) {
    const currentLogs = queryClient.getQueryData<ExecutionLogBucket>(queryKeys.executionLogs(scope,executionId))?.logs;
    const logsAtFetchStart = logsByExecutionIdAtFetchStart[executionId];
    // Preserve both live events and fuller execution-history responses that
    // arrived while this run snapshot was in flight.
    sessionLogs.setLogs(
      executionId,
      mergeFetchedSessionLogs(bucket, currentLogs, logsAtFetchStart),scope
    );
  }
}

export interface UseRunTraceResult {
  /** Step executions belonging to the selected single TaskRun. */
  stepExecutions: StepExecution[];
  /** Session logs keyed by `step_execution_id` for the run's executions. */
  logsByExecutionId: Record<string, SessionLog[]>;
  /** Session-log buckets keyed by `step_execution_id`. */
  logBucketsByExecutionId: Record<string, ExecutionLogBucket>;
  isLoading: boolean;
  error: string | null;
  refetch: () => void;
}

const NO_EXECUTIONS: readonly StepExecution[] = [];

/**
 * SINGLE-RUN trace data path.
 *
 * `getTaskRunTrace(runId)` is single-run scoped. The `root_task_run_id`
 * command argument and response field names are legacy Sacrum names; callers
 * pass the concrete run id they want to display.
 * Status-only consumers can opt out of per-execution log history and subscriptions.
 */
export function useRunTrace(
  _taskId: string | null | undefined,
  activeRunId: string | null | undefined,
  options: { includeExecutionLogs?: boolean; scope?: ProjectScope | null } = {}
): UseRunTraceResult {
  const selected = useSelectedProjectScope();
  const scope = options.scope ?? selected;
  const queryKey = queryKeys.executions.byRun(
    scope,
    activeRunId ?? "__vertebrae_no_run_selected__"
  );

  const query = useQuery({
    queryKey,
    queryFn: activeRunId
      ? async ({ signal }) => {
          const generation = getConnectionGeneration();
          const traceAtFetchStart =
            queryClient.getQueryData<TaskRunTrace>(queryKey);
          const logsByExecutionIdAtFetchStart = Object.fromEntries(
            Object.entries(sessionLogs.read(scope).logsByExecutionId).map(
              ([executionId, bucket]) => [executionId, bucket.logs]
            )
          );
          const fetchedTrace = await unwrapCommand(
            commands.getTaskRunTrace(activeRunId, scope)
          );
          signal.throwIfAborted();
          if (generation === getConnectionGeneration()) {
            seedSessionLogs(
              fetchedTrace.session_logs ?? [],
              logsByExecutionIdAtFetchStart,
              scope
            );
          }
          const traceWithoutSessionLogs = {
            ...fetchedTrace,
            session_logs: [],
          };
          const currentTrace = queryClient.getQueryData<TaskRunTrace>(queryKey);
          return mergeFetchedTaskRunTrace(
            traceWithoutSessionLogs,
            currentTrace,
            traceAtFetchStart
          );
        }
      : skipToken,
  });

  const stepExecutions = query.data?.step_executions ?? [];
  const { logsByExecutionId, logBucketsByExecutionId } = useSubtreeSessionLogs(
    options.includeExecutionLogs === false ? NO_EXECUTIONS : stepExecutions,
    scope
  );

  return {
    stepExecutions,
    logsByExecutionId,
    logBucketsByExecutionId,
    isLoading: query.isLoading,
    error: query.error ? errorMessage(query.error) : null,
    refetch: () => {
      void query.refetch();
    },
  };
}
