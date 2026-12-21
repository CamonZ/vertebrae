import { skipToken, useQueries, useQuery } from "@tanstack/react-query";
import { commands, type Step } from "../bindings";
import { errorMessage, queryClient, queryKeys, unwrapCommand } from "../query";
import {
  SELECTED_PROJECT_TARGET,
  useProjectQueryTarget,
  type ProjectTarget,
} from "../query/projectTarget";

function enabledQueryState<T>(
  enabled: boolean,
  query: { data: T | undefined; isLoading: boolean; error: unknown }
) {
  if (!enabled) return { data: null, isLoading: false, error: null };
  return {
    data: query.data ?? null,
    isLoading: query.isLoading,
    error: query.error ? errorMessage(query.error) : null,
  };
}

export function useStep(
  stepId: string | null | undefined,
  target: ProjectTarget = SELECTED_PROJECT_TARGET
) {
  const { scope, canQuery } = useProjectQueryTarget(target);
  const queryKey = queryKeys.steps.byId(scope, stepId ?? "");
  const enabled = Boolean(stepId) && canQuery;
  const query = useQuery({
    queryKey,
    queryFn:
      stepId && canQuery
        ? () => unwrapCommand(commands.getStep(stepId, scope))
        : skipToken,
  });

  const applyUpdate = (data: Step) => {
    if (data.id) {
      queryClient.setQueryData(queryKeys.steps.byId(scope, data.id), data);
    }
  };

  const state = enabledQueryState(enabled, query);
  return {
    step: state.data,
    isLoading: state.isLoading,
    error: state.error,
    refetch: () => {
      if (enabled) void query.refetch();
    },
    applyUpdate,
  };
}

export function useStepDetails(
  stepIds: string[],
  enabled = true,
  target: ProjectTarget = SELECTED_PROJECT_TARGET
): { steps: (Step | null)[]; isLoading: boolean } {
  const { scope, canQuery } = useProjectQueryTarget(target);
  const active = enabled && canQuery;
  const queries = useQueries({
    queries: stepIds.map((stepId) => ({
      queryKey: queryKeys.steps.byId(scope, stepId),
      queryFn: () => unwrapCommand(commands.getStep(stepId, scope)),
      enabled: active && Boolean(stepId),
    })),
  });

  return {
    steps: queries.map((query) => (active ? (query.data ?? null) : null)),
    isLoading: queries.some((query) => query.isLoading),
  };
}

export function useSteps(
  stepIds: string[],
  enabled = true,
  target: ProjectTarget = SELECTED_PROJECT_TARGET
): (Step | null)[] {
  return useStepDetails(stepIds, enabled, target).steps;
}
