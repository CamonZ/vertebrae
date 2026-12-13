import { skipToken, useQuery, useQueryClient } from "@tanstack/react-query";
import { commands } from "../bindings";
import { queryKeys, unwrapCommand } from "../query";
import { findCachedArtifact } from "../query/artifactChanges";
import {
  SELECTED_ENTITY_SCOPE,
  type EntityPanelScope,
} from "../stores/entityPanelStore";
import {
  getConnectionGeneration,
  isCurrentProjectScopeGeneration,
  useConnectionGeneration,
  useProjectScopeGeneration,
  useSelectedProjectScope,
} from "../stores/projectSelection";

export function useArtifactPresentation(
  artifactId: string,
  target: EntityPanelScope = SELECTED_ENTITY_SCOPE
) {
  const selectedScope = useSelectedProjectScope();
  const viewGeneration = useProjectScopeGeneration();
  const connectionGeneration = useConnectionGeneration();
  const client = useQueryClient();

  const canQuery = target.kind !== "unavailable";
  const scope =
    target.kind === "project"
      ? target.scope
      : target.kind === "selected"
        ? selectedScope
        : null;
  const queryKey = queryKeys.artifacts.inspector(scope, artifactId);

  return useQuery({
    queryKey,
    queryFn: canQuery
      ? async () => {
          const current = client.getQueryState(queryKey);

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

          if (target.kind === "project") {
            return connectionGeneration === getConnectionGeneration()
              ? artifact
              : null;
          }

          return isCurrentProjectScopeGeneration(viewGeneration)
            ? artifact
            : null;
        }
      : skipToken,
  });
}
