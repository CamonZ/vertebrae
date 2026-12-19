import { skipToken, useQuery } from "@tanstack/react-query";
import { commands, type Artifact } from "../bindings";
import { errorMessage, queryKeys, unwrapCommand } from "../query";
import {
  SELECTED_PROJECT_TARGET,
  useProjectQueryTarget,
  type ProjectTarget,
} from "../query/projectTarget";

const NO_ARTIFACTS: Artifact[] = [];

function artifactsQueryState(
  enabled: boolean,
  query: { data: Artifact[] | undefined; isLoading: boolean; error: unknown }
) {
  if (!enabled) {
    return { artifacts: NO_ARTIFACTS, isLoading: false, error: null };
  }
  return {
    artifacts: query.data ?? NO_ARTIFACTS,
    isLoading: query.isLoading,
    error: query.error ? errorMessage(query.error) : null,
  };
}

export function useTaskArtifacts(
  taskId: string | null | undefined,
  target: ProjectTarget = SELECTED_PROJECT_TARGET
) {
  const { scope, canQuery, isResultCurrent } = useProjectQueryTarget(target);
  const enabled = Boolean(taskId) && canQuery;

  const query = useQuery({
    queryKey: queryKeys.artifacts.task(scope, taskId ?? ""),
    queryFn:
      taskId && canQuery
        ? async () => {
            const artifacts = await unwrapCommand(
              commands.listTaskArtifacts(taskId, scope)
            );

            return isResultCurrent() ? artifacts : [];
          }
        : skipToken,
  });

  return {
    ...artifactsQueryState(enabled, query),
    refetch: () => {
      if (enabled) void query.refetch();
    },
  };
}
