import { useQuery } from "@tanstack/react-query";
import { useCallback } from "react";
import { commands, type Daemon, type TaskRun } from "../bindings";
import { queryClient, queryKeys, unwrapCommand } from "../query";

/** Where a run executes, named after the daemon that owns it. */
export interface RunLocation {
  id: string;
  label: string;
}

export function runLocation(
  run: Pick<TaskRun, "actual_location_id" | "actual_daemon_id">,
  daemons: readonly Pick<Daemon, "id" | "display_name">[]
): RunLocation | null {
  // Daemons enrolled before locations existed identify their own location.
  const id = run.actual_location_id ?? run.actual_daemon_id;
  if (!id) return null;

  const owner = daemons.find((daemon) => daemon.id === run.actual_daemon_id);
  return { id, label: owner?.display_name ?? `Location ${id.slice(0, 8)}` };
}

export function uniqueLocations(
  locations: readonly (RunLocation | null)[]
): RunLocation[] {
  const byId = new Map<string, RunLocation>();
  for (const location of locations)
    if (location && !byId.has(location.id)) byId.set(location.id, location);
  return [...byId.values()];
}

/** The locations to choose from; those sharing a label also show their ID. */
export function locationChoices(locations: readonly RunLocation[]): RunLocation[] {
  const unique = uniqueLocations(locations);
  const shared = (label: string) =>
    unique.filter((location) => location.label === label).length > 1;

  return unique
    .map(({ id, label }) => ({
      id,
      label: shared(label) ? `${label} (${id.slice(0, 8)})` : label,
    }))
    .sort((a, b) => a.label.localeCompare(b.label));
}

const NO_DAEMONS: Daemon[] = [];

/** Names run owners from the account's fleet; no local checkout is involved. */
export function useRunLocations(connectionId: string | null) {
  const { data: daemons = NO_DAEMONS } = useQuery(
    {
      queryKey: queryKeys.daemons.fleet(connectionId ?? queryKeys.daemons.unresolved),
      enabled: connectionId !== null,
      queryFn: async () => {
        const captured = connectionId ?? queryKeys.daemons.unresolved;
        const fleet = await unwrapCommand(commands.listDaemonFleet(captured));
        if (fleet.connection_id !== captured) throw new Error("The Sacrum connection changed.");
        return fleet.daemons;
      },
    },
    queryClient
  );

  return useCallback((run: TaskRun) => runLocation(run, daemons), [daemons]);
}
