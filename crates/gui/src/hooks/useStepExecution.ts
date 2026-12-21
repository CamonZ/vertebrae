import { skipToken, useQuery } from "@tanstack/react-query";
import type { ProjectScope, StepExecution } from "../bindings";
import { useSelectedProjectScope } from "../stores/projectSelection";
import {
  errorMessage,
  queryKeys,
  stepExecutionQueryOptions,
} from "../query";

export interface UseStepExecutionResult {
  execution: StepExecution | null;
  isLoading: boolean;
  error: string | null;
}

export function useStepExecution(
  executionId: string | null | undefined,
  scope?: ProjectScope | null
): UseStepExecutionResult {
  const selectedScope = useSelectedProjectScope();
  const resolvedScope = scope === undefined ? selectedScope : scope;

  const query = useQuery(
    executionId
      ? stepExecutionQueryOptions(resolvedScope, executionId)
      : {
          queryKey: queryKeys.executions.byId(
            resolvedScope,
            "__vertebrae_no_execution_selected__"
          ),
          queryFn: skipToken,
        }
  );

  return {
    execution: query.data ?? null,
    isLoading: query.isLoading,
    error: query.error ? errorMessage(query.error) : null,
  };
}
