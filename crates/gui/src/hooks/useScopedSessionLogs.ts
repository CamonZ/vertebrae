import { useSelectedProjectScope } from "../stores/projectSelection";
import { useExecutionBuckets } from "./useSubtreeSessionLogs";
export function useScopedSessionLogs(executionIds: readonly (string | null | undefined)[]) {
  const ids = [...new Set(executionIds.filter((id): id is string => !!id))];
  return useExecutionBuckets(ids, useSelectedProjectScope(), false).logBucketsByExecutionId;
}
