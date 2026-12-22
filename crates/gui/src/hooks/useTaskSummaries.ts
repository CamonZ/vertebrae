import { useQueries, useQuery } from "@tanstack/react-query";
import { useMemo } from "react";
import type { ProjectScope, Task } from "../bindings";
import { SELECTED_PROJECT_TARGET, useProjectQueryTarget, type ProjectTarget } from "../query/projectTarget";
import { summarizeTask, type TaskSummary } from "../utils/taskSummary";
import { resolveTaskLocation, type TaskLocation } from "../utils/taskLocation";
import { useLatestTaskRuns } from "./useLatestTaskRuns";
import { useMinuteClock } from "./useMinuteClock";
import { useTaskChats } from "./useTaskChats";
import { stepQueryOptions, workflowsQueryOptions } from "./useTaskLocation";
import { useTasks } from "./useTasks";

export interface TaskSummaries {
  tasks: ReadonlyMap<string, Task>;
  summaries: ReadonlyMap<string, TaskSummary>;
  now: number;
  isLoading: boolean;
  error: string | null;
  runsUnavailable: boolean;
  retry: () => void;
}

function useLocate(scope: ProjectScope | null, enabled: boolean, tasks: readonly Task[]): (task: Task) => TaskLocation {
  const stepIds = useMemo(() => [...new Set(tasks.flatMap((task) => task.current_step_id ?? []))].sort(), [tasks]);
  const steps = useQueries({
    queries: stepIds.map((stepId) => ({ ...stepQueryOptions(scope, stepId), enabled })),
    combine: (results) => results.flatMap(({ data }) => data ?? []),
  });
  const { data: workflows } = useQuery({ ...workflowsQueryOptions(scope), enabled });

  return useMemo(() => {
    const stepsById = new Map(steps.map((step) => [step.id, step]));
    const workflowsById = new Map((workflows ?? []).map((workflow) => [workflow.id, workflow]));

    return (task) => {
      const step = stepsById.get(task.current_step_id ?? "");
      return resolveTaskLocation(task, step, workflowsById.get(task.workflow_id ?? step?.workflow_id ?? ""));
    };
  }, [steps, workflows]);
}

function childrenByParent(tasks: readonly Task[]): ReadonlyMap<string, Task[]> {
  const children = new Map<string, Task[]>();

  for (const task of tasks) {
    if (!task.parent_id) continue;
    const siblings = children.get(task.parent_id);
    if (siblings) siblings.push(task);
    else children.set(task.parent_id, [task]);
  }

  return children;
}

export function useTaskSummaries(target: ProjectTarget = SELECTED_PROJECT_TARGET): TaskSummaries {
  const { scope, canQuery } = useProjectQueryTarget(target);
  const { tasks, isLoading, error, refetch } = useTasks(undefined, { target });

  const locate = useLocate(scope, canQuery, tasks);
  const latest = useLatestTaskRuns(scope, canQuery, tasks);
  const chats = useTaskChats();
  const now = useMinuteClock();

  const tasksById = useMemo(() => new Map(tasks.map((task) => [task.id, task])), [tasks]);
  const { runs, executions } = latest;

  const summaries = useMemo(() => {
    const children = childrenByParent(tasks);

    return new Map(
      tasks.map((task) => {
        const run = runs.get(task.id) ?? null;
        const summary = summarizeTask({
          task,
          run,
          location: locate(task),
          execution: executions.get(run?.latest_step_execution_id ?? "") ?? null,
          chats: chats[task.id] ?? [],
          children: children.get(task.id) ?? [],
        });
        return [task.id, summary] as const;
      })
    );
  }, [tasks, runs, executions, locate, chats]);

  return {
    tasks: tasksById,
    summaries,
    now,
    isLoading: isLoading || latest.isLoading,
    error,
    runsUnavailable: latest.isError,
    retry: () => {
      if (error) refetch();
      latest.retry();
    },
  };
}
