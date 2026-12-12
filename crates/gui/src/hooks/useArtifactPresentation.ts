import { useQuery, useQueryClient } from "@tanstack/react-query";
import { commands } from "../bindings";
import { queryKeys, unwrapCommand } from "../query";
import { findCachedArtifact } from "../query/artifactChanges";
import {
  isCurrentProjectScopeGeneration,
  useProjectScopeGeneration,
  useSelectedProjectScope,
} from "../stores/projectSelection";

export function useArtifactPresentation(artifactId: string) {
  const scope = useSelectedProjectScope();
  const viewGeneration = useProjectScopeGeneration();
  const client = useQueryClient();
  const queryKey = queryKeys.artifacts.inspector(scope, artifactId);
  return useQuery({
    queryKey,
    queryFn: async () => {
      const current = client.getQueryState(queryKey);
      // Reuse cached lists on first load. CDC invalidation and explicit retries
      // resolve through Sacrum instead of recycling a previous list snapshot.
      if (
        current?.status === "pending" &&
        !current.isInvalidated &&
        current.errorUpdateCount === 0
      ) {
        const cached = findCachedArtifact(client, scope, artifactId);
        if (cached) return cached;
      }
      const artifact = await unwrapCommand(
        commands.findArtifactPresentation(artifactId, scope)
      );
      return isCurrentProjectScopeGeneration(viewGeneration) ? artifact : null;
    },
  });
}
