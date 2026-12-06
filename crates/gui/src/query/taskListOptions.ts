import { queryKeys } from "./queryKeys";
import { hydrateActiveTaskRunsFromTasks } from "./taskRunQueries";
import { shareTaskList } from "./taskListSharing";
import { queryOptions } from "@tanstack/react-query";
import {
  commands,
  type ProjectScope,
  type Task,
  type TaskChangedEvent,
  type TaskFilterOptions,
} from "../bindings";
import { queryClient } from "./queryClient";
import { unwrapCommand } from "./commandResult";
import { cachedTaskLocation, reconcileTaskList } from "./serverCache";
import { mergeLatestTask, taskMatchesFilter } from "../utils/taskMerge";

// Keep live changes only for the lifetime of a read that could miss them.
const reads = new Map<string, Set<TaskChangedEvent[]>>();

async function readProjectTasks(
  scope: ProjectScope | null,
  filter: TaskFilterOptions | null,
  signal: AbortSignal
) {
  const key = JSON.stringify(queryKeys.project(scope));
  const pending = reads.get(key) ?? new Set<TaskChangedEvent[]>();
  const changes: TaskChangedEvent[] = [];
  pending.add(changes);
  reads.set(key, pending);
  try {
    const tasks = await unwrapCommand(commands.listTasks(filter, scope));
    signal.throwIfAborted();
    return changes.reduce((rows, change) => {
      if (change.change_type === "Deleted")
        return rows.filter((task) => task.id !== change.task_id);
      const projection =
        change.task ??
        (change.archived != null
          ? rows.find((task) => task.id === change.task_id)
          : undefined);
      if (!projection) return rows;
      const task =
        change.archived == null
          ? projection
          : { ...projection, archived: change.archived };
      return reconcileTaskList(rows, task, filter, scope, mergeLatestTask);
    }, tasks);
  } finally {
    pending.delete(changes);
    if (!pending.size) reads.delete(key);
  }
}

export function recordTaskChangeDuringRead(event: TaskChangedEvent) {
  for (const changes of reads.get(
    JSON.stringify(queryKeys.project(event.scope))
  ) ?? [])
    changes.push(event);
}

function cachedListRows(
  scope: ProjectScope | null,
  key: ReturnType<typeof queryKeys.tasks.list>
) {
  const list = queryClient.getQueryData<Task[]>(key) ?? [];
  const byId = new Map(list.map((task) => [task.id, task]));
  const listed = new Set(byId.keys());
  for (const [, task] of queryClient.getQueriesData<Task>({
    queryKey: queryKeys.tasks.details(scope),
  })) {
    if (task && !byId.has(task.id)) byId.set(task.id, task);
  }
  return { byId, listed };
}

export function taskListOptions(
  scope: ProjectScope | null,
  filter: TaskFilterOptions | null = null
) {
  const queryKey = queryKeys.tasks.list(scope, filter);
  return queryOptions({
    queryKey,
    structuralSharing: shareTaskList,
    queryFn: async ({ signal }) => {
      const before = cachedListRows(scope, queryKey);
      const tasks = await readProjectTasks(scope, filter, signal);
      signal.throwIfAborted();

      const after = cachedListRows(scope, queryKey);
      const reconciledTasks = tasks.map((task) => {
        const current = after.byId.get(task.id);
        return current && current !== before.byId.get(task.id)
          ? mergeLatestTask(task, current)
          : task;
      });
      // Append local inserts that raced the fetch, including a newly cached
      // detail when it matches this list's filter.
      const fetchedIds = new Set(tasks.map((task) => task.id));
      for (const [id, task] of after.byId) {
        if (fetchedIds.has(id) || before.listed.has(id)) continue;
        if (
          after.listed.has(id) ||
          (!before.byId.has(id) &&
            taskMatchesFilter(task, filter, cachedTaskLocation(task, scope)))
        ) {
          reconciledTasks.push(task);
        }
      }
      hydrateActiveTaskRunsFromTasks(reconciledTasks, scope);
      return reconciledTasks;
    },
  });
}
