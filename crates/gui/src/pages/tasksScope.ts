import type { Task, TaskRun } from "../bindings";
import { isActiveRunStatus, isRunningRunStatus, isTaskDone } from "../utils/runState";

export type TaskScope = "all" | "active" | "waiting" | "blocked" | "recent" | "queued" | "done";
export type TaskScopeCounts = Record<Exclude<TaskScope, "all">, number>;
export interface TaskListCounts {
  scopes: TaskScopeCounts;
  running: number;
}
export interface TaskScopeChipDefinition {
  key: Exclude<TaskScope, "all" | "recent">;
  label: string;
}

export const TASK_SCOPE_CHIPS: readonly TaskScopeChipDefinition[] = [
  { key: "active", label: "Active" },
  { key: "waiting", label: "Waiting" },
  { key: "blocked", label: "Blocked" },
  { key: "queued", label: "Queued" },
  { key: "done", label: "Done" },
];

const DAY_MS = 24 * 60 * 60 * 1000;
const SCOPE_MATCHERS: Record<TaskScope, (task: Task, run: TaskRun | undefined) => boolean> = {
  all: () => true,
  active: (_task, run) => isActiveRunStatus(run?.status ?? null),
  waiting: (_task, run) => run?.status === "waiting",
  queued: (_task, run) => run?.status === "queued",
  blocked: (task) => task.run_controls?.disabled_reason_code === "blocked",
  done: (task, run) => isTaskDone(task, run),
  recent: (task) => {
    const updated = task.updated_at ? new Date(task.updated_at).getTime() : NaN;
    return Number.isFinite(updated) && Date.now() - updated <= DAY_MS;
  },
};

export function matchesScope(task: Task, scope: TaskScope, activeRuns: ReadonlyMap<string, TaskRun>): boolean {
  return SCOPE_MATCHERS[scope](task, activeRuns.get(task.id));
}

function addAncestors(task: Task, byId: ReadonlyMap<string, Task>, include: Set<string>): void {
  let parent = task.parent_id ? byId.get(task.parent_id) : undefined;
  while (parent && !include.has(parent.id)) {
    include.add(parent.id);
    parent = parent.parent_id ? byId.get(parent.parent_id) : undefined;
  }
}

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
    if (matchesScope(task, scope, activeRuns) && (!recentOnly || matchesScope(task, "recent", activeRuns))) {
      include.add(task.id);
      addAncestors(task, byId, include);
    }
  }
  return tasks.filter((task) => include.has(task.id));
}

export function deriveTaskListCounts(tasks: readonly Task[], activeRuns: ReadonlyMap<string, TaskRun>): TaskListCounts {
  const scopes: TaskScopeCounts = { active: 0, waiting: 0, blocked: 0, recent: 0, queued: 0, done: 0 };
  let running = 0;
  for (const task of tasks) {
    if (matchesScope(task, "recent", activeRuns)) scopes.recent += 1;
    for (const { key } of TASK_SCOPE_CHIPS) {
      if (matchesScope(task, key, activeRuns)) scopes[key] += 1;
    }
    if (isRunningRunStatus(activeRuns.get(task.id)?.status)) running += 1;
  }
  return { scopes, running };
}
