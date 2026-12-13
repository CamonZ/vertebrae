import { skipToken, useQuery } from "@tanstack/react-query";
import { commands, type Artifact, type ProjectScope } from "../bindings";
import { errorMessage, queryKeys, unwrapCommand } from "../query";
import {
  getConnectionGeneration,
  isCurrentProjectScopeGeneration,
  useConnectionGeneration,
  useProjectScopeGeneration,
  useSelectedProjectScope,
} from "../stores/projectSelection";

const NO_ARTIFACTS: Artifact[] = [];

function acceptTaskArtifacts(
  artifacts: Artifact[],
  hasExplicitOwner: boolean,
  viewGeneration: number,
  connectionGeneration: number
): Artifact[] {
  const current = hasExplicitOwner
    ? connectionGeneration === getConnectionGeneration()
    : isCurrentProjectScopeGeneration(viewGeneration);

  return current ? artifacts : [];
}

function resolveTaskArtifactTarget(
  taskId: string | null | undefined,
  owner: ProjectScope | null | undefined,
  selectedScope: ProjectScope | null
): { scope: ProjectScope | null; hasExplicitOwner: boolean; canQuery: boolean } {
  const hasExplicitOwner = owner !== undefined;
  const scope = hasExplicitOwner ? owner : selectedScope;
  const canQuery = Boolean(taskId) && (!hasExplicitOwner || scope !== null);

  return { scope, hasExplicitOwner, canQuery };
}

export function useTaskArtifacts(
  taskId: string | null | undefined,
  owner?: ProjectScope | null
) {
  const selectedScope = useSelectedProjectScope();
  const viewGeneration = useProjectScopeGeneration();
  const connectionGeneration = useConnectionGeneration();
  const { scope, hasExplicitOwner, canQuery } = resolveTaskArtifactTarget(
    taskId,
    owner,
    selectedScope
  );

  const query = useQuery({
    queryKey: queryKeys.artifacts.task(scope, taskId ?? ""),
    queryFn: canQuery
      ? async () => {
          const artifacts = await unwrapCommand(
            commands.listTaskArtifacts(taskId!, scope)
          );

          return acceptTaskArtifacts(
            artifacts,
            hasExplicitOwner,
            viewGeneration,
            connectionGeneration
          );
        }
      : skipToken,
  });

  return {
    artifacts: canQuery ? (query.data ?? NO_ARTIFACTS) : NO_ARTIFACTS,
    isLoading: canQuery && query.isLoading,
    error: canQuery && query.error ? errorMessage(query.error) : null,
    refetch: () => {
      if (canQuery) void query.refetch();
    },
  };
}
