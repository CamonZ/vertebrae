import type {
  LocationCandidate,
  Obstacle,
  PlacementChange,
  PlacementOutcome,
  RequestedPlacement,
  TaskPlacement,
} from "../../bindings";
import { formatAgo } from "../../utils/formatRelative";

const NO_LONGER_ENROLLED = "a location that is no longer enrolled";

const RESOURCE_NAMES: Record<string, string> = {
  cpu_cores: "CPU cores",
  memory_mib: "memory",
  disk_mib: "disk space",
};

export const resourceNames = (resources: readonly string[]) =>
  resources.map((name) => RESOURCE_NAMES[name] ?? name.replace(/^accelerator:/, "")).join(" and ");

const PLAIN_OBSTACLES = {
  offline: "offline",
  project_disabled: "you blocked the project there",
  project_undecided: "you have not allowed the project there",
  checkout_missing: "no checkout found there, and Vertebrae does not clone one",
  checkout_not_ready: "no usable checkout reported",
  draining: "takes no new work",
  degraded: "something it offers is not working",
  saturated: "all its slots are taken",
} as const;

export function explainObstacle(obstacle: Obstacle): string {
  if ("requirement" in obstacle) return `does not have ${obstacle.requirement}`;
  if ("unmet" in obstacle) return `does not meet ${obstacle.unmet.join(", ")}`;
  if ("reason" in obstacle) return obstacle.reason.replace(/_/g, " ");
  if (obstacle.kind === "resources_unknown") {
    return `has not reported its free ${resourceNames(obstacle.resources)} lately`;
  }
  if (obstacle.kind === "insufficient_resources") {
    return `not enough free ${resourceNames(obstacle.resources)}`;
  }
  return PLAIN_OBSTACLES[obstacle.kind];
}

export function explainOutcome(outcome: PlacementOutcome): string {
  switch (outcome.kind) {
    case "saved":
      return "Saved";
    case "not_sent":
      return "Not saved. Sacrum could not be reached.";
    case "unconfirmed":
      return "Sacrum did not confirm this change. Check the values before trying again.";
    case "refused":
      switch (outcome.reason.kind) {
        case "active_run":
          return "Not saved. The task is running.";
        case "workspace_elsewhere":
          return "Not saved. It is assigned to another location; leave its worktree behind to move it.";
        case "location_unavailable":
          return "Not saved. The location is no longer enrolled.";
        case "other":
          return `Not saved. ${outcome.reason.message}`;
      }
  }
}

export function requestedLabel({ requested, candidates }: TaskPlacement): string {
  if (requested.kind === "automatic") return "Automatic";

  const pin = candidates.find((candidate) => candidate.location_id === requested.location_id);
  return pin?.name ?? NO_LONGER_ENROLLED;
}

/** Null until a run has assigned the task to a location. */
export function resolvedLabel({ resolved }: TaskPlacement): string | null {
  return resolved && (resolved.name ?? NO_LONGER_ENROLLED);
}

export const resolvedLocationId = ({ resolved }: TaskPlacement) => resolved?.location_id;

const consideredBy = ({ candidates }: TaskPlacement) => candidates.filter(({ considered }) => considered);

/** Where the project has no business is only worth naming when that is all there is. */
function closestTo(considered: LocationCandidate[]): LocationCandidate[] {
  const hosting = considered.filter(
    ({ obstacles }) => !obstacles.some(({ kind }) => kind === "project_disabled" || kind === "checkout_missing")
  );
  return hosting.length > 0 ? hosting : considered;
}

const DEPENDS_ON_REPORTS: ReadonlySet<Obstacle["kind"]> = new Set<Obstacle["kind"]>([
  "offline",
  "saturated",
  "resources_unknown",
  "insufficient_resources",
]);

/** How old the reports are that keep a task from starting; empty when none does. */
export function reportAges(placement: TaskPlacement, now: Date): string {
  if (eligibilityOf(placement).state !== "blocked") return "";

  return closestTo(consideredBy(placement))
    .filter(({ obstacles }) => obstacles.some(({ kind }) => DEPENDS_ON_REPORTS.has(kind)))
    .map(({ name, last_reported_at }) =>
      last_reported_at ? `${name} last reported ${formatAgo(last_reported_at, now)}.` : `${name} has never reported.`
    )
    .join(" ");
}

export interface Eligibility {
  state: "locked" | "eligible" | "blocked";
  text: string;
}

export function eligibilityOf(placement: TaskPlacement): Eligibility {
  if (placement.has_active_run) {
    return { state: "locked", text: "Running, so its location cannot change" };
  }

  const considered = consideredBy(placement);
  const eligible = considered.filter((candidate) => candidate.obstacles.length === 0);
  if (eligible.length > 0) {
    return { state: "eligible", text: `Can start at ${eligible.map(({ name }) => name).join(", ")}` };
  }
  if (considered.length === 0) {
    return { state: "blocked", text: "Cannot start: no enrolled location is allowed" };
  }

  const reasons = closestTo(considered).map(({ name, obstacles }) => `${name} (${obstacles.map(explainObstacle).join(", ")})`);
  return { state: "blocked", text: `Cannot start at ${reasons.join(" or ")}` };
}

export function parseRequirements(input: string): string[] {
  const requirements = input.split(",").map((each) => each.trim().toLowerCase()).filter(Boolean);
  return [...new Set(requirements)];
}

/** Null when the tasks do not all have the same requirements. */
export function sharedRequirements(placements: readonly TaskPlacement[]): string | null {
  const distinct = new Set(placements.map(({ requirements }) => [...requirements].sort().join(", ")));
  if (distinct.size > 1) return null;
  return [...distinct][0] ?? "";
}

/** A null field leaves every task as it is. */
export interface PlacementDraft {
  requested: RequestedPlacement | null;
  requirements: string | null;
  leaveWorktrees: boolean;
}

export const NO_CHANGES: PlacementDraft = {
  requested: null,
  requirements: null,
  leaveWorktrees: false,
};

/** The tasks that stay where they are unless their worktree is left behind. */
export function heldByWorktree(
  placements: readonly TaskPlacement[],
  requested: RequestedPlacement | null
): TaskPlacement[] {
  if (!requested) return [];

  return placements.filter((placement) => {
    const { resolved, worktree_path } = placement;
    if (!resolved && !worktree_path) return false;
    if (requested.kind === "automatic") return true;
    if (resolved) return resolved.location_id !== requested.location_id;

    const alreadyPinnedThere =
      placement.requested.kind === "pinned" && placement.requested.location_id === requested.location_id;
    return !alreadyPinnedThere;
  });
}

/** Null when there is nothing to save. */
export function changeFrom(
  draft: PlacementDraft,
  placements: readonly TaskPlacement[]
): PlacementChange | null {
  const requirements = draft.requirements === null ? null : parseRequirements(draft.requirements);
  if (placements.length === 0 || (!draft.requested && !requirements)) return null;

  return {
    requested: draft.requested,
    requirements,
    release_workspace: draft.leaveWorktrees && heldByWorktree(placements, draft.requested).length > 0,
  };
}

/**
 * What keeps the tasks from starting at a location they are about to be pinned
 * to, as far as known before saving. New requirements are only checked after.
 */
export function obstaclesAt(
  locationId: string,
  placements: readonly TaskPlacement[],
  draft: PlacementDraft
): string[] {
  const kept = draft.requirements === null ? null : parseRequirements(draft.requirements);
  const stillApplies = (obstacle: Obstacle) =>
    obstacle.kind !== "missing_capability" ||
    kept === null ||
    obstacle.requirement.startsWith("provider:") ||
    kept.includes(obstacle.requirement);

  const obstacles = placements.flatMap(
    ({ candidates }) => candidates.find((each) => each.location_id === locationId)?.obstacles ?? []
  );
  return [...new Set(obstacles.filter(stillApplies).map(explainObstacle))];
}
