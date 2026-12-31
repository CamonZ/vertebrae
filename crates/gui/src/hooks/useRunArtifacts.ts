import { useQuery } from "@tanstack/react-query";
import { commands, type ProjectScope, type RunArtifact } from "../bindings";
import { queryClient, queryKeys, unwrapCommand } from "../query";

const NO_ARTIFACTS: RunArtifact[] = [];

/** Artifacts attached to a run or its steps, wherever the run executes. */
export function useRunArtifacts(runId: string, scope: ProjectScope | null) {
  const { data, isError, isFetching, refetch } = useQuery(
    {
      queryKey: queryKeys.artifacts.run(scope, runId),
      enabled: scope !== null,
      queryFn: () => unwrapCommand(commands.getRunArtifacts(runId)),
    },
    queryClient
  );

  return {
    artifacts: data ?? NO_ARTIFACTS,
    isError,
    isFetching,
    retry: () => { void refetch(); },
  };
}
