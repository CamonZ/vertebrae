import { useQueries, useQuery } from "@tanstack/react-query";
import { commands } from "../bindings";
import type { ProjectScope, Step } from "../bindings";
import { errorMessage, queryClient, queryKeys, unwrapCommand } from "../query";
import { useSelectedProjectScope } from "../stores/projectSelection";

export function useStep(
  stepId: string | null | undefined,
  owner?: ProjectScope | null
) {
  const selectedScope = useSelectedProjectScope();
  const scope = owner === undefined ? selectedScope : owner;
  const queryKey = queryKeys.steps.byId(scope, stepId ?? "");
  const enabled = Boolean(stepId) && (owner === undefined || scope !== null);
  const query = useQuery({
    queryKey,
    queryFn: () => unwrapCommand(commands.getStep(stepId!, scope)),
    enabled,
  });

  const applyUpdate = (data: Step) => {
    if (data.id)
      queryClient.setQueryData(queryKeys.steps.byId(scope, data.id), data);
  };

  return {
    step: enabled ? (query.data ?? null) : null,
    isLoading: enabled && query.isLoading,
    error: enabled && query.error ? errorMessage(query.error) : null,
    refetch: () => {
      if (enabled) void query.refetch();
    },
    applyUpdate,
  };
}

export function useSteps(
  stepIds: string[],
  enabled = true,
  owner?: ProjectScope | null
): (Step | null)[] {
  const selectedScope = useSelectedProjectScope();
  const scope = owner === undefined ? selectedScope : owner;
  const canQuery = enabled && (owner === undefined || scope !== null);
  const queries = useQueries({
    queries: stepIds.map((stepId) => ({
      queryKey: queryKeys.steps.byId(scope, stepId),
      queryFn: () => unwrapCommand(commands.getStep(stepId, scope)),
      enabled: canQuery && Boolean(stepId),
    })),
  });

  return queries.map((query) => (canQuery ? (query.data ?? null) : null));
}
