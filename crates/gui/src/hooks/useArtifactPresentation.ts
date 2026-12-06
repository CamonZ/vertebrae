import {
  type QueryClient,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { commands, type Artifact, type ProjectScope } from "../bindings";
import { queryKeys, unwrapCommand } from "../query";
import {
  isCurrentProjectScopeGeneration,
  useProjectScopeGeneration,
  useSelectedProjectScope,
} from "../stores/projectSelection";

function findCachedArtifact(
  client: QueryClient,
  scope: ProjectScope | null,
  artifactId: string
) {
  const keys = queryKeys.artifacts;
  const taskLists = client.getQueryCache().findAll({
    queryKey: keys.tasks(scope),
  });
  // Match the server's preference for project attachments, then task ID.
  const sourceKeys = [
    keys.project(scope),
    keys.presentations(scope),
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
