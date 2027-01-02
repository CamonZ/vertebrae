import type { AdmissionCategory, BlockingTask, StartBlocker, TaskPlacement } from "../../bindings";
import { blockerOf, locationName, requestedLabel } from "./placement";

/** Whether the run waits until someone changes something. */
export const needsOperator = ({ automatic_retry, category }: StartBlocker): boolean =>
  !automatic_retry || category === "internal";

export const blockingTaskName = ({ id, key }: BlockingTask): string => key ?? id.slice(0, 8);

function conflictReason(placement: TaskPlacement, { code, expected }: StartBlocker): string {
  if (!expected) return `Its location cannot be used (${code.replace(/_/g, " ")})`;

  const start = locationName(expected);
  const { requested, resolved } = placement;
  if (resolved && resolved.daemon_id !== expected.daemon_id) {
    return `Workspace at ${locationName(resolved)}, but its run has to start at ${start}`;
  }
  if (requested.kind === "pinned" && requested.location_id !== expected.location_id) {
    return `Only allowed at ${requestedLabel(placement)}, but its run has to start at ${start}`;
  }
  return `Cannot use ${start} (${code.replace(/_/g, " ")})`;
}

/** Why the run cannot start, in one line. */
export function waitReason(placement: TaskPlacement, blocker: StartBlocker): string {
  switch (blocker.category) {
    case "dependency":
      return blocker.tasks.length > 0
        ? `Waits for ${blocker.tasks.map(blockingTaskName).join(", ")}`
        : "Waits for other tasks";
    case "owner_conflict":
      return conflictReason(placement, blocker);
    case "missing_evidence":
      return "No location has shown that it meets what the task needs";
    case "health":
      return "No suitable location is connected and working";
    case "capacity":
      return "The suitable locations have no room left";
    case "internal":
      return "Sacrum failed to start it";
    case "unrecognized":
      return `Sacrum cannot start it (${blocker.code.replace(/_/g, " ")})`;
  }
}

type WaitGroup = "conflict" | "dependency" | "location" | "other";

const GROUPS: Readonly<Record<AdmissionCategory, WaitGroup>> = {
  owner_conflict: "conflict",
  dependency: "dependency",
  missing_evidence: "location",
  health: "location",
  capacity: "location",
  internal: "other",
  unrecognized: "other",
};

/** One and many, in the order they are told. */
const GROUP_TEXTS: Readonly<Record<WaitGroup, readonly [string, string]>> = {
  conflict: ["has a location conflict", "have location conflicts"],
  other: ["was refused by Sacrum", "were refused by Sacrum"],
  location: ["waits for a location", "wait for a location"],
  dependency: ["waits for other tasks", "wait for other tasks"],
};

/** How many children cannot start, by what they wait for. Empty when none does. */
export function summarizeWaits(placements: readonly TaskPlacement[]): string {
  const groups = placements.flatMap((placement) => {
    const blocker = blockerOf(placement);
    return blocker ? [GROUPS[blocker.category]] : [];
  });
  const parts = (Object.keys(GROUP_TEXTS) as WaitGroup[]).flatMap((group) => {
    const count = groups.filter((each) => each === group).length;
    return count > 0 ? [`${String(count)} ${GROUP_TEXTS[group][count === 1 ? 0 : 1]}`] : [];
  });
  return parts.length > 1 ? `${String(groups.length)} cannot start yet: ${parts.join(", ")}` : parts.join("");
}
