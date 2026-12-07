import { useQuery } from "@tanstack/react-query";
import { commands, type Artifact } from "../bindings";
import { errorMessage, queryKeys, unwrapCommand } from "../query";
import {
  isCurrentProjectScopeGeneration,
  useProjectScopeGeneration,
  useSelectedProjectScope,
} from "../stores/projectSelection";

const NO_ARTIFACTS: Artifact[] = [];

/** Fetches the active project's artifact file projections. */
export function useProjectArtifacts() {
  const scope = useSelectedProjectScope();
  const viewGeneration = useProjectScopeGeneration();
  const query = useQuery({
    queryKey: queryKeys.artifacts.project(scope),
    queryFn: async () => {
      const artifacts = await unwrapCommand(
        commands.listProjectArtifacts(scope)
      );
      return isCurrentProjectScopeGeneration(viewGeneration) ? artifacts : [];
    },
  });

  return {
    artifacts: query.data ?? NO_ARTIFACTS,
    isLoading: query.isLoading,
    error: query.error ? errorMessage(query.error) : null,
    refetch: () => void query.refetch(),
  };
}
