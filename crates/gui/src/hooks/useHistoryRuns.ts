import { partialMatchKey, useInfiniteQuery } from "@tanstack/react-query";
import { useEffect, useMemo, useState } from "react";
import type { ProjectScope, Task, TaskRun, TaskRunHistoryTask } from "../bindings";
import { queryClient, queryKeys, taskRunHistoryQueryOptions, type TaskRunHistoryData } from "../query";
import { historyRunMatchesQuery, isCompletedRun, withKnownOwner } from "../query/taskRunHistoryQueries";
import { projectTargetForScope, SELECTED_PROJECT_TARGET } from "../query/projectTarget";
import { useSelectedProjectScope } from "../stores/projectSelection";
import { normalizeLocalChatSessionQuery, type LocalChatRunRow } from "../utils/localChatSessionGroups";
import { isActiveRunStatus } from "../utils/runState";
import { useTasks } from "./useTasks";

export { isCompletedRun };
export const HISTORY_SEARCH_DEBOUNCE_MS = 200;

export function runActivityAt(run: TaskRun): string {
  return run.updated_at ?? run.ended_at ?? run.started_at ?? run.inserted_at ?? new Date(0).toISOString();
}

export function runMatchesQuery(run: Pick<TaskRun, "id" | "task_id">, task: Pick<Task, "title"> | undefined, query: string): boolean {
  return historyRunMatchesQuery(run, task, query);
}

export interface HistoryRuns {
  rows: LocalChatRunRow[];
  isLoading: boolean;
  isFetching: boolean;
  isError: boolean;
  retry: () => void;
  hiddenCompletedCount: number;
  tasksById: ReadonlyMap<string, Task>;
  hasMore: boolean;
  loadingMore: boolean;
  loadMore: () => void;
}

function useDebouncedValue<T>(value: T, delayMs: number): T {
  const [debounced, setDebounced] = useState(value);
  useEffect(() => {
    if (Object.is(value, debounced)) return;
    const timer = setTimeout(() => { setDebounced(value); }, delayMs);
    return () => { clearTimeout(timer); };
  }, [value, debounced, delayMs]);
  return debounced;
}

function taskFromHistory(task: TaskRunHistoryTask): Task {
  return {
    id: task.id, title: task.title, level: task.level, parent_id: task.parent_id,
    workflow_id: task.workflow_id, workflow_name: task.workflow_name, completed_at: task.completed_at,
    description: null, priority: null, current_step_id: null, step_name: null, step_type: null,
    worktree: null, rejection_reason: null, created_at: null, updated_at: null, started_at: null,
  };
}

function rememberRun(runsById: Map<string, { run: TaskRun; task: Task }>, run: TaskRun, task: Task) {
  const prev = runsById.get(run.id);
  if (!prev) {
    runsById.set(run.id, { run, task });
    return;
  }

  const isNewer = Date.parse(runActivityAt(prev.run)) < Date.parse(runActivityAt(run));
  runsById.set(
    run.id,
    isNewer
      ? { run: withKnownOwner(run, prev.run), task }
      : { run: withKnownOwner(prev.run, run), task: prev.task }
  );
}

function addActiveTaskRuns(runsById: Map<string, { run: TaskRun; task: Task }>, liveTasksById: Map<string, Task>) {
  for (const task of liveTasksById.values()) {
    const active = task.run_controls?.active_run;
    if (active && isActiveRunStatus(active.status)) rememberRun(runsById, active, task);
  }
}

function collectHistoryRuns(
  pages: TaskRunHistoryData["pages"] | undefined,
  liveTasksById: Map<string, Task>,
  enabled: boolean
) {
  const tasksById = new Map(liveTasksById);
  const runsById = new Map<string, { run: TaskRun; task: Task }>();
  for (const page of pages ?? []) {
    for (const { task_run: run, task: pageTask } of page.entries) {
      if (!tasksById.has(pageTask.id)) tasksById.set(pageTask.id, taskFromHistory(pageTask));
      rememberRun(runsById, run, liveTasksById.get(pageTask.id) ?? taskFromHistory(pageTask));
    }
  }
  if (enabled) addActiveTaskRuns(runsById, liveTasksById);
  return { tasksById, runsById };
}

function filterHistoryRows(
  runsById: Map<string, { run: TaskRun; task: Task }>,
  searchQuery: string,
  showCompleted: boolean,
  generation: ProjectScope | null
): LocalChatRunRow[] {
  const rows: LocalChatRunRow[] = [];
  for (const { run, task } of runsById.values()) {
    if (task.archived || !runMatchesQuery(run, task, searchQuery)) continue;
    const completed = !!task.completed_at || isCompletedRun(run);
    if (completed && !showCompleted) continue;
    rows.push({
      scope: generation, id: run.id, taskId: task.id, run,
      label: task.workflow_name ? `${task.workflow_name} run` : "Run",
      updatedAt: runActivityAt(run), completed,
    });
  }
  return rows;
}

export function useHistoryRuns({
  enabled, showCompleted, searchQuery, scope,
}: { enabled: boolean; showCompleted: boolean; searchQuery: string; scope?: ProjectScope | null | undefined }): HistoryRuns {
  const selectedScope = useSelectedProjectScope();
  const generation = scope ?? selectedScope;
  const target = scope ? projectTargetForScope(scope) : SELECTED_PROJECT_TARGET;
  const { tasks } = useTasks(undefined, { enabled, target });
  const search = useDebouncedValue(normalizeLocalChatSessionQuery(searchQuery), HISTORY_SEARCH_DEBOUNCE_MS);
  const { data, hasNextPage, isFetchingNextPage, fetchNextPage, isLoading, isFetching, isError, refetch } = useInfiniteQuery(
    {
      ...taskRunHistoryQueryOptions(generation, showCompleted, search),
      enabled: enabled && !!generation,
      placeholderData: (previous: TaskRunHistoryData | undefined, previousQuery) =>
        previousQuery && partialMatchKey(previousQuery.queryKey, queryKeys.project(generation)) ? previous : undefined,
    },
    queryClient
  );

  const liveTasksById = useMemo(() => new Map(tasks.map((task) => [task.id, task])), [tasks]);
  const pages = enabled ? data?.pages : undefined;

  return useMemo(() => {
    const { tasksById, runsById } = collectHistoryRuns(pages, liveTasksById, enabled);
    return {
      rows: filterHistoryRows(runsById, searchQuery, showCompleted, generation),
      isLoading: enabled && isLoading,
      isFetching: enabled && isFetching,
      isError: enabled && isError,
      retry: () => { if (enabled && !isFetching) void refetch(); },
      hiddenCompletedCount: pages?.[0]?.hidden_completed_count ?? 0,
      tasksById,
      hasMore: enabled && hasNextPage,
      loadingMore: isFetchingNextPage,
      loadMore: () => { if (hasNextPage && !isFetchingNextPage) void fetchNextPage(); },
    };
  }, [generation, enabled, fetchNextPage, hasNextPage, isFetchingNextPage, isLoading, isFetching, isError, refetch, liveTasksById, pages, searchQuery, showCompleted]);
}
