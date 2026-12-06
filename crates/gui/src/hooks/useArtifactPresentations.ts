import { useQuery } from "@tanstack/react-query";
import { commands, type Artifact } from "../bindings";
import { errorMessage, queryKeys, unwrapCommand } from "../query";
import {
  isCurrentProjectScopeGeneration,
  useProjectScopeGeneration,
  useSelectedProjectScope,
} from "../stores/projectSelection";

const NO_ARTIFACTS: Artifact[] = [];

/** Shares project and ticket attachment presentations for inline entity links. */
export function useArtifactPresentations() {
  const scope = useSelectedProjectScope();
  const viewGeneration = useProjectScopeGeneration();
  const queryKey = queryKeys.artifacts.presentations(scope);
  const query = useQuery({
    queryKey,
    queryFn: async () => {
      const request = commands.listArtifactPresentations(scope);
      const artifacts = await unwrapCommand(request);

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
