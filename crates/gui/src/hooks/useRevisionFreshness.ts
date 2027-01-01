import { keepPreviousData, useQuery } from "@tanstack/react-query";
import {
  commands,
  type ProjectRevisions,
  type TargetObservation,
} from "../bindings";
import { queryKeys, unwrapCommand } from "../query";

/** Nothing announces a fetch. The daemon asks a remote less often than this. */
const REFRESH_MS = 15_000;

/**
 * Where the reported commits of each project stand against its integration
 * branch, as this machine's daemon knows it; null until it has answered.
 * It is read apart from the locations, which never wait for a remote.
 */
export function useRevisionFreshness(
  connectionId: string,
  projects: ProjectRevisions[]
): (projectId: string) => TargetObservation | null {
  const { data, isError } = useQuery({
    queryKey: queryKeys.daemons.revisionFreshness(connectionId, projects),
    enabled: projects.length > 0,
    refetchInterval: REFRESH_MS,
    placeholderData: keepPreviousData,
    queryFn: () => unwrapCommand(commands.compareRevisions(projects)),
  });

  return (projectId) => {
    if (isError) return { state: "unknown", reason: "daemon_unavailable" };
    return data?.find((each) => each.project_id === projectId)?.target ?? null;
  };
}
