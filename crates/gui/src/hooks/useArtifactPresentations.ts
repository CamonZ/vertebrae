import { skipToken, useQuery } from "@tanstack/react-query";
import { commands, type Artifact } from "../bindings";
import { errorMessage, queryKeys, unwrapCommand } from "../query";
import {
  SELECTED_PROJECT_TARGET,
  useProjectQueryTarget,
  type ProjectTarget,
} from "../query/projectTarget";

const NO_ARTIFACTS: Artifact[] = [];

export function useArtifactPresentations(
  target: ProjectTarget = SELECTED_PROJECT_TARGET
) {
  const { scope, canQuery, isLoadingTarget, isResultCurrent } =
    useProjectQueryTarget(target);
  const queryKey = queryKeys.artifacts.presentations(scope);

  const query = useQuery({
    queryKey,
    queryFn: canQuery
      ? async () => {
          const artifacts = await unwrapCommand(
            commands.listArtifactPresentations(scope)
          );

          return isResultCurrent() ? artifacts : [];
        }
      : skipToken,
  });

  return {
    artifacts: canQuery ? (query.data ?? NO_ARTIFACTS) : NO_ARTIFACTS,
    isLoading: isLoadingTarget || (canQuery && query.isLoading),
    error: canQuery && query.error ? errorMessage(query.error) : null,
    refetch: () => {
      if (canQuery) void query.refetch();
    },
  };
}
