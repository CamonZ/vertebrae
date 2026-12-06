import { useQueries, useQuery } from "@tanstack/react-query";
import { commands } from "../bindings";
import type { Step } from "../bindings";
import { errorMessage, queryClient, queryKeys, unwrapCommand } from "../query";
import { useSelectedProjectScope } from "../stores/projectSelection";

/**
 * Hook for fetching a single step with its configuration.
 * Reads from the generation-scoped TanStack Query cache so WebSocket updates
 * and normal fetches share one source of truth.
 *
 * @param stepId - The step ID to fetch. If null/undefined, no fetch is performed.
 * @returns Object containing step data, loading state, error state, and refetch function
 */
export function useStep(stepId: string | null | undefined) {
  const generation = useSelectedProjectScope();
  const queryKey = queryKeys.steps.byId(generation, stepId ?? "");
  const query = useQuery({
    queryKey,
    queryFn: () => unwrapCommand(commands.getStep(stepId!, generation)),
    enabled: Boolean(stepId),
  });

  /** Apply a full step payload received from a WebSocket event directly. */
  const applyUpdate = (data: Step) => {
    if (data.id)
      queryClient.setQueryData(queryKeys.steps.byId(generation, data.id), data);
  };

  return {
    step: query.data ?? null,
    isLoading: query.isLoading,
    error: query.error ? errorMessage(query.error) : null,
    refetch: () => {
      void query.refetch();
    },
    applyUpdate,
  };
}

/**
 * Fetch several steps through the same per-step cache as {@link useStep}, so
 * WebSocket step updates reach every reader. Returns one entry per id, null
 * until loaded (or when `enabled` is false).
 */
export function useSteps(stepIds: string[], enabled = true): (Step | null)[] {
  const generation = useSelectedProjectScope();
  const queries = useQueries({
    queries: stepIds.map((stepId) => ({
      queryKey: queryKeys.steps.byId(generation, stepId),
      queryFn: () => unwrapCommand(commands.getStep(stepId, generation)),
      enabled: enabled && Boolean(stepId),
    })),
  });
  return queries.map((query) => query.data ?? null);
}
