import type {
  Obstacle,
  PlacementChange,
  PlacementOutcome,
  RequestedPlacement,
  TaskPlacement,
} from "../../bindings";

const NO_LONGER_ENROLLED = "a location that is no longer enrolled";

export function explainObstacle(obstacle: Obstacle): string {
  switch (obstacle.kind) {
    case "offline":
      return "offline";
    case "project_disabled":
      return "project not enabled there";
    case "checkout_not_ready":
      return "no usable checkout reported";
    case "draining":
      return "takes no new work";
    case "missing_capability":
      return `does not have ${obstacle.requirement}`;
    case "degraded":
      return "something it offers is not working";
  }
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

export interface Eligibility {
  state: "locked" | "eligible" | "blocked";
  text: string;
}

export function eligibilityOf(placement: TaskPlacement): Eligibility {
  if (placement.has_active_run) {
    return { state: "locked", text: "Running, so its location cannot change" };
  }

  const considered = placement.candidates.filter((candidate) => candidate.considered);
  const eligible = considered.filter((candidate) => candidate.obstacles.length === 0);
  if (eligible.length > 0) {
    return { state: "eligible", text: `Can start at ${eligible.map(({ name }) => name).join(", ")}` };
  }
  if (considered.length === 0) {
    return { state: "blocked", text: "Cannot start: no enrolled location is allowed" };
  }

  // Where the project is not enabled is only worth naming when that is all there is.
  const enabled = considered.filter(({ obstacles }) => !obstacles.some(({ kind }) => kind === "project_disabled"));
  const closest = enabled.length > 0 ? enabled : considered;
  const reasons = closest.map(({ name, obstacles }) => `${name} (${obstacles.map(explainObstacle).join(", ")})`);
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
