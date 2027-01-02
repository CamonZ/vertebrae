import type {
  AdmissionCategory,
  BlockingStep,
  LocationCandidate,
  Obstacle,
  PlacementChange,
  PlacementOutcome,
  RequestedPlacement,
  ResolvedPlacement,
  StartBlocker,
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
  inputs_unavailable: "cannot read what a dependency produced",
} as const;

function explainProblem({ provider, harness, model, operation, problem }: BlockingStep): string {
  const combination = [provider, harness].filter(Boolean).join(" through ");
  switch (problem) {
    case "missing":
      return `${combination} is not set up there`;
    case "unavailable":
      return `${combination} is not installed, configured or signed in there`;
    case "unknown":
      return `${combination} has not confirmed there that it is signed in`;
    case "stale":
      return `${combination} was last reported too long ago`;
    case "operation_unsupported":
      return `${combination} does not run ${operation.replace(/_/g, " ")} steps`;
    case "model_unsupported":
      return `${combination} does not offer the model ${model ?? ""}`.trimEnd();
    case "unrecognized":
      return `${combination} cannot be used there`;
  }
}

/** Steps that fail for the same reason are named together. */
function explainSteps(steps: readonly BlockingStep[]): string {
  if (steps.length === 0) return "it cannot launch some steps of the workflow";

  const namesByProblem = new Map<string, Set<string>>();
  for (const step of steps) {
    const problem = explainProblem(step);
    const names = namesByProblem.get(problem) ?? new Set();
    names.add([step.workflow_name, step.step_name].filter(Boolean).join(" › "));
    namesByProblem.set(problem, names);
  }

  return [...namesByProblem]
    .map(([problem, names]) => `${[...names].join(", ")}: ${problem}`)
    .join("; ");
}

export function explainObstacle(obstacle: Obstacle): string {
  if ("requirement" in obstacle) return `does not have ${obstacle.requirement}`;
  if ("steps" in obstacle) return explainSteps(obstacle.steps);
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

export const locationName = ({ name }: ResolvedPlacement): string => name ?? NO_LONGER_ENROLLED;

/** Null until a run has assigned the task to a location. */
export function resolvedLabel({ resolved }: TaskPlacement): string | null {
  return resolved && locationName(resolved);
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

export const blockerOf = ({ active_run }: TaskPlacement): StartBlocker | null =>
  active_run?.wait.kind === "blocked" ? active_run.wait.blocker : null;

const LOCATION_CATEGORIES: ReadonlySet<AdmissionCategory> = new Set<AdmissionCategory>([
  "missing_evidence",
  "health",
  "capacity",
]);

/** Whether what the locations last reported may say more about the wait. */
export function waitsForLocation(placement: TaskPlacement): boolean {
  const blocker = blockerOf(placement);
  return blocker ? LOCATION_CATEGORIES.has(blocker.category) : placement.active_run?.wait.kind === "unexplained";
}

const DEPENDS_ON_REPORTS: ReadonlySet<Obstacle["kind"]> = new Set<Obstacle["kind"]>([
  "offline",
  "saturated",
  "resources_unknown",
  "insufficient_resources",
]);

/** How old the reports are that keep a task from starting; empty when none does. */
export function reportAges(placement: TaskPlacement, now: Date): string {
  const waits = eligibilityOf(placement).state === "blocked" || waitsForLocation(placement);
  if (!waits || !locationObstacles(placement)) return "";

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

/** Why no location can take the task; empty while one can. */
export function locationObstacles(placement: TaskPlacement): string {
  const considered = consideredBy(placement);
  if (considered.length === 0) return "Cannot start: no enrolled location is allowed";
  if (considered.some(({ obstacles }) => obstacles.length === 0)) return "";

  const reasons = closestTo(considered).map(({ name, obstacles }) => `${name} (${obstacles.map(explainObstacle).join(", ")})`);
  return `Cannot start at ${reasons.join(" or ")}`;
}

export function eligibilityOf(placement: TaskPlacement): Eligibility {
  if (placement.has_active_run) {
    const waits = placement.active_run && placement.active_run.wait.kind !== "none";
    return {
      state: "locked",
      text: waits
        ? "Waiting to start, so its location cannot change until its run is stopped"
        : "Running, so its location cannot change",
    };
  }

  const obstacles = locationObstacles(placement);
  if (obstacles) return { state: "blocked", text: obstacles };

  const eligible = consideredBy(placement).filter((candidate) => candidate.obstacles.length === 0);
  return { state: "eligible", text: `Can start at ${eligible.map(({ name }) => name).join(", ")}` };
}

/**
 * Why a run that is waiting for a location, or its next step, cannot start.
 * Empty while a location can launch what is left of the workflow.
 */
export function launchBlockers(placement: TaskPlacement): string {
  if (!placement.has_active_run) return "";

  const considered = consideredBy(placement);
  if (considered.some(({ obstacles }) => obstacles.length === 0)) return "";

  const reasons = considered.flatMap(({ name, obstacles }) =>
    obstacles.filter(({ kind }) => kind === "cannot_launch").map((obstacle) => `${name} (${explainObstacle(obstacle)})`)
  );
  return reasons.length > 0 ? `Cannot continue at ${reasons.join(" or ")}` : "";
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
