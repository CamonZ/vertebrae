import { useMutation } from "@tanstack/react-query";
import {
  commands,
  type PlacementChange,
  type PlacementResult,
  type TaskPlacement,
} from "../bindings";
import { assertCurrentDaemonSnapshot } from "../daemons/errors";
import {
  useDaemonQuery,
  type DaemonReadResult,
} from "../daemons/useDaemonQuery";
import { queryClient, queryKeys, unwrapCommand } from "../query";

/** Sacrum does not announce when a location comes online or reports. */
const REFRESH_MS = 15_000;

export function useTaskPlacements(
  taskIds: readonly string[]
): DaemonReadResult<TaskPlacement[]> {
  return useDaemonQuery({
    queryKey: (connectionId) => [
      ...queryKeys.daemons.taskPlacements(connectionId),
      ...taskIds,
    ],
    enabled: taskIds.length > 0,
    keepPrevious: true,
    refetchInterval: (errorKind) =>
      errorKind === "locations_unsupported" ? false : REFRESH_MS,
    invoke: (captured) =>
      unwrapCommand(commands.listTaskPlacements(captured, [...taskIds])),
    project: (snapshot) => snapshot.placements,
  });
}

/** Reads the shown placements of this task again, on any connection. */
export function refreshPlacementsOf(taskId: string) {
  void queryClient.invalidateQueries({
    predicate: ({ queryKey }) => {
      const [root, , section, kind, ...taskIds] = queryKey;
      return (
        root === "sacrum" &&
        section === "daemons" &&
        kind === "taskPlacements" &&
        taskIds.includes(taskId)
      );
    },
  });
}

interface BulkChange {
  taskIds: string[];
  change: PlacementChange;
}

/**
 * Applies one change to several tasks. It succeeds with one result per task,
 * and stays pending until the placements have been read again.
 */
export function usePlaceTasks(connectionId: string) {
  return useMutation(
    {
      mutationFn: async ({
        taskIds,
        change,
      }: BulkChange): Promise<PlacementResult[]> => {
        const answer = await unwrapCommand(
          commands.placeTasks(connectionId, taskIds, change)
        );
        assertCurrentDaemonSnapshot(connectionId, answer.connection_id);
        return answer.results;
      },
      onSettled: () =>
        queryClient.invalidateQueries({
          queryKey: queryKeys.daemons.taskPlacements(connectionId),
        }),
    },
    queryClient
  );
}
