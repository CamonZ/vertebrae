import type { Task, TaskRun } from "../bindings";
import {
  isActiveRunStatus,
  isRunningRunStatus,
  isTaskDone,
} from "../utils/runState";

/** Tasks-page list scope. "recent" is not a status chip: it is the "Updated in
 * last 24h" toggle in the View menu and combines with any status. */
export type TaskScope =
  | "all"
  | "active"
  | "waiting"
  | "blocked"
  | "recent"
  | "queued"
  | "done";

export type TaskScopeCounts = Record<Exclude<TaskScope, "all">, number>;

/** Scope tallies plus the "N running" header readout. `running` counts
 * only executing runs, so it never exceeds `scopes.active`. */
export interface TaskListCounts {
  scopes: TaskScopeCounts;
  running: number;
}

export interface TaskScopeChipDefinition {
  key: Exclude<TaskScope, "all" | "recent">;
  label: string;
}

/** Status filter: one choice, "All" by default. */
export const TASK_SCOPE_CHIPS: readonly TaskScopeChipDefinition[] = [
  { key: "active", label: "Active" },
  { key: "waiting", label: "Waiting" },
  { key: "blocked", label: "Blocked" },
  { key: "queued", label: "Queued" },
  { key: "done", label: "Done" },
];

export function matchesScope(
  task: Task,
  scope: TaskScope,
  activeRuns: ReadonlyMap<string, TaskRun>
): boolean {
  const status = activeRuns.get(task.id)?.status ?? null;

  switch (scope) {
    case "active":
      return isActiveRunStatus(status);
    case "waiting":
      return status === "waiting";
    case "blocked":
      return task.run_controls?.disabled_reason_code === "blocked";
    case "recent": {
      const updated = task.updated_at
        ? new Date(task.updated_at).getTime()
        : NaN;
      if (!Number.isFinite(updated)) return false;
      return Date.now() - updated <= 24 * 60 * 60 * 1000;
    }
    case "queued":
      return status === "queued";
    case "done":
      return isTaskDone(task, activeRuns.get(task.id));
    case "all":
      return true;
  }
}

/** Tasks matching the scope (and the recent toggle), plus every ancestor of a
 * match so the tree keeps its context. Input order is preserved. */
export function deriveScopedTasks(
  tasks: Task[],
  scope: TaskScope,
  activeRuns: ReadonlyMap<string, TaskRun>,
  recentOnly = false
): Task[] {
  if (scope === "all" && !recentOnly) return tasks;

  const byId = new Map(tasks.map((task) => [task.id, task]));
  const include = new Set<string>();

  for (const task of tasks) {
    if (scope !== "all" && !matchesScope(task, scope, activeRuns)) continue;
    if (recentOnly && !matchesScope(task, "recent", activeRuns)) continue;
    include.add(task.id);

    // `include` stays ancestor-closed, so an included parent already has its
    // ancestors. Stopping there also ends the walk if parent links form a loop.
    let parent = task.parent_id ? byId.get(task.parent_id) : undefined;
    while (parent && !include.has(parent.id)) {
      include.add(parent.id);
      parent = parent.parent_id ? byId.get(parent.parent_id) : undefined;
    }
  }

  return tasks.filter((task) => include.has(task.id));
}

export function deriveTaskListCounts(
  tasks: readonly Task[],
  activeRuns: ReadonlyMap<string, TaskRun>
): TaskListCounts {
  const counts: TaskListCounts = {
    scopes: { active: 0, waiting: 0, blocked: 0, recent: 0, queued: 0, done: 0 },
    running: 0,
  };

  for (const task of tasks) {
    if (matchesScope(task, "recent", activeRuns)) counts.scopes.recent += 1;
    for (const { key } of TASK_SCOPE_CHIPS) {
      if (matchesScope(task, key, activeRuns)) counts.scopes[key] += 1;
    }
    if (isRunningRunStatus(activeRuns.get(task.id)?.status)) counts.running += 1;
  }

  return counts;
}
