import { skipToken, useQuery, useQueryClient } from "@tanstack/react-query";
import { commands, type Artifact } from "../bindings";
import { queryKeys, unwrapCommand } from "../query";
import { findCachedArtifact } from "../query/artifactChanges";
import type { LatestArtifactSource } from "../query/artifactSource";
import {
  SELECTED_PROJECT_TARGET,
  useProjectQueryTarget,
  type ProjectTarget,
} from "../query/projectTarget";

export function useArtifactPresentation(
  artifactId: string,
  source: LatestArtifactSource,
  target: ProjectTarget = SELECTED_PROJECT_TARGET
) {
  const { scope, canQuery, isResultCurrent } = useProjectQueryTarget(target);
  const client = useQueryClient();
  const queryKey = queryKeys.artifacts.inspector(scope, artifactId, source);

  async function readFromRun(runId: string): Promise<Artifact | null> {
    const attachment = await unwrapCommand(
      commands.getRunArtifact(runId, artifactId)
    );

    return isResultCurrent() ? attachment : null;
  }

  async function readFromProject(): Promise<Artifact | null> {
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

  function readArtifact(): Promise<Artifact | null> {
    switch (source.kind) {
      case "project":
        return readFromProject();
      case "run":
        return readFromRun(source.runId);
    }
  }

  return useQuery({
    queryKey,
    queryFn: canQuery ? readArtifact : skipToken,
  });
}
