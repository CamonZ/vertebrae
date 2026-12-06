import { partialMatchKey } from "@tanstack/react-query";
import { taskListOptions } from "../query/taskListOptions";
import { useEffect, useMemo, useState } from "react";
import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import type { Task, TaskRun, TaskRunHistoryTask } from "../bindings";
import {
  queryClient,
  queryKeys,
  taskRunHistoryQueryOptions,
  type TaskRunHistoryData,
} from "../query";
import {
  historyRunMatchesQuery,
  isCompletedRun,
} from "../query/taskRunHistoryQueries";
import { useSelectedProjectScope } from "../stores/projectSelection";
import { normalizeLocalChatSessionQuery } from "../utils/localChatSessionGroups";
import { isActiveRunStatus } from "../utils/runState";
import type { LocalChatRunRow } from "../utils/localChatSessionGroups";
import { sacrumConnectionQuery } from "./useSacrumConnection";
import { useTasks } from "./useTasks";

export { isCompletedRun };

/** Typing settles before a search reaches the server. */
export const HISTORY_SEARCH_DEBOUNCE_MS = 200;

export function runActivityAt(run: TaskRun): string {
  return (
    run.updated_at ??
    run.ended_at ??
    run.started_at ??
    run.inserted_at ??
    new Date(0).toISOString()
  );
}

/** Search matches the task title, or a task/run id (full or prefix). */
export function runMatchesQuery(
  run: Pick<TaskRun, "id" | "task_id">,
  task: Pick<Task, "title"> | undefined,
  query: string
): boolean {
  return historyRunMatchesQuery(run, task, query);
}

interface UseHistoryRunsOptions {
  enabled: boolean;
  backgroundProjectId?: string | null;
  showCompleted: boolean;
  searchQuery: string;
}

export interface HistoryRuns {
  rows: LocalChatRunRow[];
  isLoading: boolean;
  isFetching: boolean;
  isError: boolean;
  retry: () => void;
  /** Matching runs hidden by the completed filter. */
  hiddenCompletedCount: number;
  /** Current-project task metadata for grouping run tasks. */
  tasksById: ReadonlyMap<string, Task>;
  /** More history exists beyond the loaded pages. */
  hasMore: boolean;
  loadingMore: boolean;
  loadMore: () => void;
}

function useDebouncedValue<T>(value: T, delayMs: number): T {
  const [debounced, setDebounced] = useState(value);
  useEffect(() => {
    if (Object.is(value, debounced)) return;
    const timer = setTimeout(() => setDebounced(value), delayMs);
    return () => clearTimeout(timer);
  }, [value, debounced, delayMs]);
  return debounced;
}

/** Page task fields as a Task, for groups whose task the list lacks. */
function taskFromHistory(task: TaskRunHistoryTask): Task {
  return {
    id: task.id,
    title: task.title,
    level: task.level,
    parent_id: task.parent_id,
    workflow_id: task.workflow_id,
    workflow_name: task.workflow_name,
    completed_at: task.completed_at,
    description: null,
    priority: null,
    current_step_id: null,
    step_name: null,
    step_type: null,
    worktree: null,
    rejection_reason: null,
    created_at: null,
    updated_at: null,
    started_at: null,
  };
}

/**
 * Run rows for the chat history panel, from one project-scoped, paginated
 * history query: the initial load is one request whatever the project's task
 * count. Pages are cached per project and filter, so collapsing and expanding
 * chat reuses them; realtime TaskRun events keep them current. The live task
 * list refreshes labels and completion between history fetches.
 */
export function useHistoryRuns({
  enabled,
  backgroundProjectId,
  showCompleted,
  searchQuery,
}: UseHistoryRunsOptions): HistoryRuns {
  const selected = useSelectedProjectScope();
  const selectedTasks = useTasks(undefined, {
    enabled: enabled && !backgroundProjectId,
  });
  const { data: account } = useQuery(
    { ...sacrumConnectionQuery, enabled: !!backgroundProjectId && !selected },
    queryClient
  );
  const identity = selected?.connection_id ?? account;
  const generation = useMemo(
    () =>
      backgroundProjectId
        ? identity
          ? { connection_id: identity, project_id: backgroundProjectId }
          : null
        : selected,
    [backgroundProjectId, identity, selected]
  );
  const background = useQuery(
    { ...taskListOptions(generation), enabled: !!backgroundProjectId && !!generation },
    queryClient
  );
  const tasks = backgroundProjectId ? background.data : selectedTasks.tasks;
  const search = useDebouncedValue(
    normalizeLocalChatSessionQuery(searchQuery),
    HISTORY_SEARCH_DEBOUNCE_MS
  );

  const {
    data,
    hasNextPage,
    isFetchingNextPage,
    fetchNextPage,
    isLoading,
    isFetching,
    isError,
    refetch,
  } = useInfiniteQuery(
    {
      ...taskRunHistoryQueryOptions(generation, showCompleted, search),
      enabled: enabled && !!generation,
      // Keep the previous filter's rows while the next one loads, within one
      // project only.
      placeholderData: (
        previous: TaskRunHistoryData | undefined,
        previousQuery
      ) =>
        previousQuery && partialMatchKey(previousQuery.queryKey, queryKeys.project(generation))
          ? previous
          : undefined,
    },
    queryClient
  );

  const liveTasksById = useMemo(
    () => new Map(tasks?.map((task) => [task.id, task])),
    [tasks]
  );

  const pages = enabled ? data?.pages : undefined;

  return useMemo(() => {
    const rows: LocalChatRunRow[] = [];
    const tasksById = new Map(liveTasksById);
    const runsById = new Map<string, { run: TaskRun; task: Task }>();
    const hiddenCompletedCount = pages?.[0]?.hidden_completed_count ?? 0;

    const remember = (run: TaskRun, task: Task) => {
      const previous = runsById.get(run.id);
      // Overlapping pages and the task-list projection may know the same run.
      // A stale active projection must never resurrect a newer terminal run.
      if (
        previous &&
        Date.parse(runActivityAt(previous.run)) >=
          Date.parse(runActivityAt(run))
      )
        return;
      runsById.set(run.id, { run, task });
    };

    for (const page of pages ?? []) {
      for (const { task_run: run, task: pageTask } of page.entries) {
        const live = liveTasksById.get(pageTask.id);
        if (!tasksById.has(pageTask.id))
          tasksById.set(pageTask.id, taskFromHistory(pageTask));
        remember(run, live ?? taskFromHistory(pageTask));
      }
    }

    // History is paginated by last update, so even the latest active run of
    // an open entity can be outside its loaded pages. The existing task-list
    // projection supplies those runs without per-task requests or pretending
    // that its active-only snapshots represent complete run history.
    if (enabled)
      for (const task of liveTasksById.values()) {
        const active = task.run_controls?.active_run;
        if (active && isActiveRunStatus(active.status)) remember(active, task);
      }

    for (const { run, task } of runsById.values()) {
      if (task.archived) continue;
      // The live task wins: completion and titles change between fetches.
      if (!runMatchesQuery(run, task, searchQuery)) continue;
      const completed = !!task.completed_at || isCompletedRun(run);
      if (completed && !showCompleted) continue;

      rows.push({
        scope: generation,
        id: run.id,
        taskId: task.id,
        run,
        label: task.workflow_name ? `${task.workflow_name} run` : "Run",
        updatedAt: runActivityAt(run),
        completed,
      });
    }

    return {
      rows,
      isLoading: enabled && isLoading,
      isFetching: enabled && isFetching,
      isError: enabled && isError,
      retry: () => {
        if (enabled && !isFetching) void refetch();
      },
      hiddenCompletedCount,
      tasksById,
      hasMore: enabled && hasNextPage,
      loadingMore: isFetchingNextPage,
      loadMore: () => {
        if (hasNextPage && !isFetchingNextPage) void fetchNextPage();
      },
    };
  }, [
    generation,
    enabled,
    fetchNextPage,
    hasNextPage,
    isFetchingNextPage,
    isLoading,
    isFetching,
    isError,
    refetch,
    liveTasksById,
    pages,
    searchQuery,
    showCompleted,
  ]);
}
