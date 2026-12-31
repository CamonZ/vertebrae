import { useMutation } from "@tanstack/react-query";
import { commands, type ProjectLocations } from "../bindings";
import { assertCurrentDaemonSnapshot } from "../daemons/errors";
import {
  useDaemonQuery,
  type DaemonReadResult,
} from "../daemons/useDaemonQuery";
import { queryClient, queryKeys, unwrapCommand } from "../query";

/** Sacrum announces neither memberships nor checkout reports. */
const REFRESH_MS = 15_000;

export function useProjectLocations(): DaemonReadResult<ProjectLocations> {
  return useDaemonQuery({
    queryKey: queryKeys.daemons.projectLocations,
    refetchInterval: (errorKind) =>
      errorKind === "locations_unsupported" ? false : REFRESH_MS,
    invoke: (captured) => unwrapCommand(commands.listProjectLocations(captured)),
    project: (snapshot) => snapshot.project_locations,
  });
}

/**
 * Enables or disables one project at one location. Each pair has its own
 * mutation, so its progress and error never show on another. It stays pending
 * until the list has been read again.
 */
export function useSetProjectLocation(
  connectionId: string,
  projectId: string,
  locationId: string
) {
  return useMutation(
    {
      mutationFn: async (enabled: boolean) => {
        const result = await unwrapCommand(
          commands.setProjectLocation(
            connectionId,
            projectId,
            locationId,
            enabled
          )
        );
        assertCurrentDaemonSnapshot(connectionId, result.connection_id);
      },
      onSettled: () =>
        queryClient.invalidateQueries({
          queryKey: queryKeys.daemons.projectLocations(connectionId),
        }),
    },
    queryClient
  );
}
