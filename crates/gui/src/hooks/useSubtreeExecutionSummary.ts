import { useCallback } from "react";
import { skipToken, useQuery } from "@tanstack/react-query";
import type { ProjectScope, TaskSubtreeExecutionSummary } from "../bindings";
import { useSelectedProjectScope } from "../stores/projectSelection";
import {
  errorMessage,
  queryKeys,
  taskSubtreeExecutionSummaryQueryOptions,
} from "../query";

export interface UseSubtreeExecutionSummaryResult {
  summary: TaskSubtreeExecutionSummary | null;
  isLoading: boolean;
  error: string | null;
  refetch: () => void;
}

export function useSubtreeExecutionSummary(
  rootTaskId: string | null | undefined,
  scope?: ProjectScope | null
): UseSubtreeExecutionSummaryResult {
  const selectedScope = useSelectedProjectScope();
  const resolvedScope = scope === undefined ? selectedScope : scope;

  const query = useQuery(
    rootTaskId
      ? taskSubtreeExecutionSummaryQueryOptions(resolvedScope, rootTaskId)
      : {
          queryKey: queryKeys.executions.subtreeSummary(
            resolvedScope,
            "__vertebrae_no_task_selected__"
          ),
          queryFn: skipToken,
        }
  );

  const refetch = useCallback(() => {
    void query.refetch();
  }, [query]);

  return {
    summary: query.data ?? null,
    isLoading: query.isLoading,
    error: query.error ? errorMessage(query.error) : null,
    refetch,
  };
}
