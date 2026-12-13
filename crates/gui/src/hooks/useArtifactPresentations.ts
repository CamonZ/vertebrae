import { skipToken, useQuery } from "@tanstack/react-query";
import { commands, type Artifact, type ProjectScope } from "../bindings";
import {
  useVtbEntityScope,
  type VtbEntityScopeResolution,
} from "../components/shared/vtbEntityScope";
import { errorMessage, queryKeys, unwrapCommand } from "../query";
import {
  getConnectionGeneration,
  isCurrentProjectScopeGeneration,
  useConnectionGeneration,
  useProjectScopeGeneration,
  useSelectedProjectScope,
} from "../stores/projectSelection";

const NO_ARTIFACTS: Artifact[] = [];

function resolvePresentationQueryTarget(
  resolution: VtbEntityScopeResolution,
  selectedScope: ProjectScope | null
): { canQuery: boolean; scope: ProjectScope | null } {
  if (resolution.kind === "project") {
    return { canQuery: true, scope: resolution.scope };
  }

  if (resolution.kind === "inherit") {
    return { canQuery: true, scope: selectedScope };
  }

  return { canQuery: false, scope: null };
}

function isResultCurrent(
  kind: VtbEntityScopeResolution["kind"],
  viewGeneration: number,
  connectionGeneration: number
): boolean {
  if (kind === "project") {
    return connectionGeneration === getConnectionGeneration();
  }

  return isCurrentProjectScopeGeneration(viewGeneration);
}

export function useArtifactPresentations(
  explicitScope?: VtbEntityScopeResolution
) {
  const inheritedScope = useVtbEntityScope();
  const resolution = explicitScope ?? inheritedScope;
  const selectedScope = useSelectedProjectScope();
  const viewGeneration = useProjectScopeGeneration();
  const connectionGeneration = useConnectionGeneration();
  const { canQuery, scope } = resolvePresentationQueryTarget(
    resolution,
    selectedScope
  );
  const queryKey = queryKeys.artifacts.presentations(scope);

  const query = useQuery({
    queryKey,
    queryFn: canQuery
      ? async () => {
          const artifacts = await unwrapCommand(
            commands.listArtifactPresentations(scope)
          );

          return isResultCurrent(
            resolution.kind,
            viewGeneration,
            connectionGeneration
          )
            ? artifacts
            : [];
        }
      : skipToken,
  });

  return {
    artifacts: canQuery ? (query.data ?? NO_ARTIFACTS) : NO_ARTIFACTS,
    isLoading: resolution.kind === "loading" || (canQuery && query.isLoading),
    error: canQuery && query.error ? errorMessage(query.error) : null,
    refetch: () => {
      if (canQuery) void query.refetch();
    },
  };
}
