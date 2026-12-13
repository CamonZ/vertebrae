import { skipToken, useQuery } from "@tanstack/react-query";
import { commands, type Artifact } from "../bindings";
import { errorMessage, queryKeys, unwrapCommand } from "../query";
import {
  SELECTED_PROJECT_TARGET,
  useProjectQueryTarget,
  type ProjectTarget,
} from "../query/projectTarget";

const NO_ARTIFACTS: Artifact[] = [];

export function useTaskArtifacts(
  taskId: string | null | undefined,
  target: ProjectTarget = SELECTED_PROJECT_TARGET
) {
  const { scope, canQuery, isResultCurrent } = useProjectQueryTarget(target);
  const enabled = Boolean(taskId) && canQuery;

  const query = useQuery({
    queryKey: queryKeys.artifacts.task(scope, taskId ?? ""),
    queryFn: enabled
      ? async () => {
          const artifacts = await unwrapCommand(
            commands.listTaskArtifacts(taskId!, scope)
          );

          return isResultCurrent() ? artifacts : [];
        }
      : skipToken,
  });

  return {
    artifacts: enabled ? (query.data ?? NO_ARTIFACTS) : NO_ARTIFACTS,
    isLoading: enabled && query.isLoading,
    error: enabled && query.error ? errorMessage(query.error) : null,
    refetch: () => {
      if (enabled) void query.refetch();
    },
  };
}
