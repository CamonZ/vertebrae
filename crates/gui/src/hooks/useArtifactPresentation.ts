import { skipToken, useQuery, useQueryClient } from "@tanstack/react-query";
import { commands } from "../bindings";
import { queryKeys, unwrapCommand } from "../query";
import { findCachedArtifact } from "../query/artifactChanges";
import {
  SELECTED_PROJECT_TARGET,
  useProjectQueryTarget,
  type ProjectTarget,
} from "../query/projectTarget";

export function useArtifactPresentation(
  artifactId: string,
  target: ProjectTarget = SELECTED_PROJECT_TARGET,
  runId?: string
) {
  const { scope, canQuery, isResultCurrent } = useProjectQueryTarget(target);
  const client = useQueryClient();
  const queryKey = queryKeys.artifacts.inspector(scope, artifactId, runId);

  return useQuery({
    queryKey,
    queryFn: canQuery
      ? async () => {
          if (runId) {
            const attachment = await unwrapCommand(
              commands.getRunArtifact(runId, artifactId)
            );
            return isResultCurrent() ? attachment : null;
          }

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

          return isResultCurrent() ? artifact : null;
        }
      : skipToken,
  });
}
