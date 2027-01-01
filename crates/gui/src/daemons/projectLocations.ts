import type {
  Availability,
  Daemon,
  DaemonErrorKind,
  EnrolledLocation,
  ProjectLocations,
  ReportedRevision,
} from "../bindings";
import type { BadgeIntent } from "../components/atoms/Badge";
import { daemonActionErrorMessage, isAmbiguousDaemonError } from "./errors";

export interface ProjectHere {
  id: string;
  name: string;
  /** Null when the project is not enabled at this location. */
  state: Availability | null;
  /** The commit this location reported last, if any. */
  reported: ReportedRevision | null;
  /** Names of the other locations where the project is enabled. */
  elsewhere: string[];
}

interface AvailabilityView {
  label: string;
  intent: BadgeIntent;
  /** What the state means for the user; none when nothing is left to do. */
  explanation: string | null;
}

export const AVAILABILITY: Record<Availability, AvailabilityView> = {
  requested: {
    label: "Requested",
    intent: "neutral",
    explanation: "Waiting for this location to come online.",
  },
  provisioning: {
    label: "Provisioning",
    intent: "info",
    explanation: "Waiting for this location to check its files.",
  },
  ready: { label: "Ready", intent: "success", explanation: null },
  offline: {
    label: "Offline",
    intent: "warning",
    explanation: "Set up, but this location is not connected.",
  },
  failed: {
    label: "Failed",
    intent: "error",
    explanation: "No usable checkout. Run vtb init in one on that machine.",
  },
};

export function locationOfDaemon(
  known: ProjectLocations,
  daemonId: Daemon["id"]
): EnrolledLocation | null {
  return (
    known.locations.find((location) => location.daemon_id === daemonId) ?? null
  );
}

/** Every project, by name, as seen from one location. */
export function projectsAt(
  known: ProjectLocations,
  locationId: EnrolledLocation["id"]
): ProjectHere[] {
  const names = new Map(
    known.locations.map((location) => [location.id, location.name])
  );

  return known.projects
    .map((project) => {
      const here = project.locations.find(
        (entry) => entry.location_id === locationId
      );
      return {
        id: project.id,
        name: project.name,
        state: here?.state ?? null,
        reported: here?.reported ?? null,
        elsewhere: project.locations
          .filter((entry) => entry.location_id !== locationId)
          .map((entry) => names.get(entry.location_id) ?? entry.location_id),
      };
    })
    .sort((a, b) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id));
}

/** For example "2/3 ready"; null when no project is enabled there. */
export function formatProjectReadiness(
  known: ProjectLocations,
  daemonId: Daemon["id"]
): string | null {
  const location = locationOfDaemon(known, daemonId);
  if (!location) return null;

  const states = projectsAt(known, location.id).flatMap(
    ({ state }) => state ?? []
  );
  if (states.length === 0) return null;

  const ready = states.filter((state) => state === "ready").length;
  return `${String(ready)}/${String(states.length)} ready`;
}

export function projectLocationErrorMessage(
  kind: DaemonErrorKind | null,
  message: string
): string {
  if (isAmbiguousDaemonError(kind)) {
    return "Sacrum did not confirm this change. Check the switch and try again.";
  }
  return `Not changed. ${daemonActionErrorMessage(kind, message)}`;
}
