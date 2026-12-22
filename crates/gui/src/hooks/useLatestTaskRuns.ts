import { useInfiniteQuery, useQueries } from "@tanstack/react-query";
import { useEffect, useMemo } from "react";
import type { ProjectScope, StepExecution, Task, TaskRun } from "../bindings";
import { openTaskRunHistoryQueryOptions, queryClient, stepExecutionQueryOptions, taskRunsQueryOptions } from "../query";
import { activeRunsFromTasks, sortRunsNewestFirst } from "./useTaskRuns";

interface RunHistoryStatus {
  isLoading: boolean;
  isError: boolean;
  retry: () => void;
}

export interface LatestTaskRuns extends RunHistoryStatus {
  runs: ReadonlyMap<string, TaskRun>;
  executions: ReadonlyMap<string, StepExecution>;
}

function useOpenTaskHistory(scope: ProjectScope | null, enabled: boolean) {
  const history = useInfiniteQuery({ ...openTaskRunHistoryQueryOptions(scope), enabled }, queryClient);
  const { hasNextPage, isFetching, isError, fetchNextPage } = history;

  useEffect(() => {
    if (enabled && hasNextPage && !isFetching && !isError) void fetchNextPage();
  }, [enabled, hasNextPage, isFetching, isError, fetchNextPage]);

  return history;
}

function useNewestRuns(scope: ProjectScope | null, taskIds: readonly string[]) {
  return useQueries(
    {
      queries: taskIds.map((taskId) => taskRunsQueryOptions(scope, taskId)),
      combine: (results) => ({
        runs: results.map(({ data }) => sortRunsNewestFirst(data ?? []).at(0) ?? null),
        isLoading: results.some(({ isLoading }) => isLoading),
        failedTaskIds: taskIds.filter((_, index) => results[index]?.isError),
      }),
    },
    queryClient
  );
}

function useLatestExecutions(scope: ProjectScope | null, runs: ReadonlyMap<string, TaskRun>) {
  const executionIds = [...runs.values()]
    .filter((run) => run.status === "waiting" || run.status === "failed")
    .flatMap((run) => run.latest_step_execution_id ?? []);

  return useQueries(
    {
      queries: executionIds.map((id) => stepExecutionQueryOptions(scope, id)),
      combine: (results) => ({
        executions: results.flatMap(({ data }) => data ?? []),
        isLoading: results.some(({ isLoading }) => isLoading),
      }),
    },
    queryClient
  );
}

export function useLatestTaskRuns(scope: ProjectScope | null, enabled: boolean, tasks: readonly Task[]): LatestTaskRuns {
  const history = useOpenTaskHistory(scope, enabled);
  const activeRuns = useMemo(() => activeRunsFromTasks(tasks), [tasks]);

  const failedTaskIds = useMemo(() => {
    const open = new Set(tasks.filter((task) => !task.completed_at && !activeRuns.has(task.id)).map((task) => task.id));
    const failed = (history.data?.pages ?? [])
      .flatMap((page) => page.entries)
      .filter((entry) => entry.task_run.status === "failed" && open.has(entry.task.id));

    return [...new Set(failed.map((entry) => entry.task.id))].sort();
  }, [tasks, activeRuns, history.data]);

  const newest = useNewestRuns(scope, failedTaskIds);
  const runs = useMemo(() => {
    const failedRuns = newest.runs.filter((run) => run?.status === "failed");
    return new Map([...activeRuns, ...failedRuns.flatMap((run) => (run ? [[run.task_id, run] as const] : []))]);
  }, [activeRuns, newest.runs]);

  const latest = useLatestExecutions(scope, runs);
  const executions = useMemo(
    () => new Map(latest.executions.flatMap((execution) => (execution.id ? [[execution.id, execution] as const] : []))),
    [latest.executions]
  );

  return {
    runs,
    executions,
    isLoading: enabled && (history.isLoading || history.hasNextPage || newest.isLoading || latest.isLoading) && !history.isError,
    isError: enabled && (history.isError || newest.failedTaskIds.length > 0),
    retry: () => {
      if (history.isError) void history.refetch();
      for (const taskId of newest.failedTaskIds) void queryClient.refetchQueries(taskRunsQueryOptions(scope, taskId));
    },
  };
}
