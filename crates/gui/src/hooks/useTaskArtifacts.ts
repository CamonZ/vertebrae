import { useQuery } from "@tanstack/react-query";
import { commands, type Artifact } from "../bindings";
import { errorMessage, queryKeys, unwrapCommand } from "../query";
import {
  isCurrentProjectScopeGeneration,
  useProjectScopeGeneration,
  useSelectedProjectScope,
} from "../stores/projectSelection";

const NO_ARTIFACTS: Artifact[] = [];

/** Fetches the artifact projections attached to one task. */
export function useTaskArtifacts(taskId: string | null | undefined) {
  const scope = useSelectedProjectScope();
  const viewGeneration = useProjectScopeGeneration();
  const query = useQuery({
    queryKey: queryKeys.artifacts.task(scope, taskId ?? ""),
    enabled: Boolean(taskId),
    queryFn: async () => {
      const artifacts = await unwrapCommand(
        commands.listTaskArtifacts(taskId!, scope)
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
