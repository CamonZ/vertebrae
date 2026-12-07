import {
  type QueryClient,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { commands, type Artifact } from "../bindings";
import { queryKeys, unwrapCommand } from "../query";
import {
  isCurrentProjectScopeGeneration,
  useProjectScopeGeneration,
} from "../stores/projectScopedStores";

function findCachedArtifact(
  client: QueryClient,
  generation: number,
  artifactId: string
) {
  const keys = queryKeys.artifacts;
  const taskLists = client.getQueryCache().findAll({
    queryKey: keys.tasks(generation),
  });
  // Match the server's preference for project attachments, then task ID.
  const sourceKeys = [
    keys.project(generation),
    keys.presentations(generation),
    ...taskLists
      .sort((a, b) =>
        String(a.queryKey.at(-1)).localeCompare(String(b.queryKey.at(-1)))
      )
      .map((query) => query.queryKey),
  ];
  for (const key of sourceKeys) {
    const source = client.getQueryState<Artifact[]>(key);
    if (source?.isInvalidated) continue;
    const artifact = source?.data?.find((item) => item.id === artifactId);
    if (artifact) return artifact;
  }
}

export function useArtifactPresentation(artifactId: string) {
  const generation = useProjectScopeGeneration();
  const client = useQueryClient();
  const queryKey = queryKeys.artifacts.inspector(generation, artifactId);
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
        const cached = findCachedArtifact(client, generation, artifactId);
        if (cached) return cached;
      }
      const artifact = await unwrapCommand(
        commands.findArtifactPresentation(artifactId)
      );
      return isCurrentProjectScopeGeneration(generation) ? artifact : null;
    },
  });
}
