import { markListChanged } from "./listSnapshot";
import type { ProjectScope } from "../bindings";
import type {
  Section,
  Step,
  StepExecution,
  StepTransitionChangedEvent,
  Task,
  Artifact,
  TaskFilterOptions,
  TaskRun,
  TaskRunTrace,
  TaskRunControls,
  Workflow,
  WorkflowTransitionDetails,
  WorkflowWithTasks,
  Daemon,
  DaemonMetrics,
} from "../bindings";
import {
  mergeTask,
  taskMatchesFilter,
  taskRunControlsEqual,
} from "../utils/taskMerge";
import { resolveTaskLocation } from "../utils/taskLocation";
import {
  belongsToCurrentConnection,
  getSelectedProjectScope,
} from "../stores/projectSelection";
import { queryClient } from "./queryClient";
import { queryKeys } from "./queryKeys";
import { reloadRunTrees } from "./runHistoryQueries";
import { removeTaskFromHistoryCache } from "./taskRunHistoryQueries";

type TaskListKey = ReturnType<typeof queryKeys.tasks.list>;
type WorkflowDetailKey = ReturnType<typeof queryKeys.workflows.detail>;
const TASK_LIST_KEY_LENGTH = queryKeys.tasks.list(null, null).length;

interface UpsertStepExecutionOptions {
  taskId?: string | null;
  taskRunId?: string | null;
  scope?: ProjectScope | null;
}

function taskListFilterFromKey(
  key: readonly unknown[]
): TaskFilterOptions | null {
  if (key.length !== TASK_LIST_KEY_LENGTH || key.at(-2) !== "list") {
    throw new Error(`Unexpected task list query key: ${JSON.stringify(key)}`);
  }
  return (key as TaskListKey)[5] ?? null;
}

export function reconcileTaskList(
  current: Task[],
  task: Task,
  filter: TaskFilterOptions | null,
  scope: ProjectScope | null,
  merge = mergeTask
): Task[] {
  const index = current.findIndex((item) => item.id === task.id);
  const mergedTask = index >= 0 ? merge(current[index], task) : task;

  const location = cachedTaskLocation(mergedTask, scope);

  if (!taskMatchesFilter(mergedTask, filter, location)) {
    return index === -1
      ? current
      : current.filter((item) => item.id !== task.id);
  }

  if (index === -1) return [...current, mergedTask];

  const next = current.slice();
  next[index] = mergedTask;
  return next;
}

export function cachedTaskLocation(task: Task, scope: ProjectScope | null) {
  const step = task.current_step_id
    ? queryClient.getQueryData<Step>(
        queryKeys.steps.byId(scope, task.current_step_id)
      )
    : undefined;
  const workflowId = task.workflow_id ?? step?.workflow_id;
  const workflow = workflowId
    ? queryClient
        .getQueryData<Workflow[]>(queryKeys.workflows.list(scope))
        ?.find((candidate) => candidate.id === workflowId)
    : undefined;

  return resolveTaskLocation(task, step, workflow);
}

function isRetiredFromReadyFeed(task: Task): boolean {
  return task.archived === true || Boolean(task.completed_at);
}

function shouldAppendToReadyFeed(task: Task): boolean {
  return !isRetiredFromReadyFeed(task) && task.run_controls?.runnable === true;
}

function upsertReadyTask(task: Task, scope: ProjectScope | null): void {
  queryClient.setQueryData<Task[] | undefined>(
    queryKeys.tasks.ready(scope),
    (tasks) => {
      if (!tasks) return tasks;
      const index = tasks.findIndex((item) => item.id === task.id);
      if (index === -1) {
        return shouldAppendToReadyFeed(task) ? [...tasks, task] : tasks;
      }
      const mergedTask = mergeTask(tasks[index], task);
      if (isRetiredFromReadyFeed(mergedTask)) {
        return tasks.filter((item) => item.id !== task.id);
      }
      const next = tasks.slice();
      next[index] = mergedTask;
      return next;
    }
  );
}

function mapReadyTasks(
  scope: ProjectScope | null,
  mapTask: (task: Task) => Task
): void {
  queryClient.setQueryData<Task[] | undefined>(
    queryKeys.tasks.ready(scope),
    (tasks) => tasks?.map(mapTask)
  );
}

function queryEntryExists(queryKey: readonly unknown[]): boolean {
  return Boolean(queryClient.getQueryCache().find({ queryKey, exact: true }));
}

function setExistingQueryData<T>(
  queryKey: readonly unknown[],
  updater: (value: T | undefined) => T | undefined
): void {
  if (!queryEntryExists(queryKey)) return;
  queryClient.setQueryData<T | undefined>(queryKey, updater);
}

export function upsertArtifactInQueryCache(
  artifact: Artifact,
  taskId: string | null,
  scope = getSelectedProjectScope()
) {
  if (!belongsToCurrentConnection(scope)) return;
  const key = taskId
    ? queryKeys.artifacts.task(scope, taskId)
    : queryKeys.artifacts.project(scope);
  setExistingQueryData<Artifact[]>(key, (items) => {
    const current = items ?? [];
    const index = current.findIndex((item) => item.id === artifact.id);
    if (index < 0) return [...current, artifact];
    const next = current.slice();
    next[index] = artifact;
    return next;
  });
}

export function removeArtifactFromQueryCache(
  artifactId: string,
  taskId: string | null,
  scope = getSelectedProjectScope()
) {
  if (!belongsToCurrentConnection(scope)) return;
  if (taskId) {
    setExistingQueryData<Artifact[]>(
      queryKeys.artifacts.task(scope, taskId),
      (items) => items?.filter((item) => item.id !== artifactId)
    );
    return;
  }
  for (const key of [
    queryKeys.artifacts.project(scope),
    queryKeys.artifacts.presentations(scope),
    ...queryClient
      .getQueriesData<
        Artifact[]
      >({ queryKey: queryKeys.artifacts.tasks(scope) })
      .map(([key]) => key),
  ]) {
    setExistingQueryData<Artifact[]>(key, (items) =>
      items?.filter((item) => item.id !== artifactId)
    );
  }
}

/** Refresh the affected attachment projections after artifact or link changes. */
export function invalidateArtifactQuery(
  artifactId: string,
  taskId: string | null,
  scope: ProjectScope | null
) {
  const keys = queryKeys.artifacts;
  const key = taskId ? keys.task(scope, taskId) : keys.project(scope);
  void queryClient.invalidateQueries({ queryKey: key, exact: true });

  if (taskId) return;
  // A file update can affect every cached attachment of that file.
  for (const [taskKey, artifacts] of queryClient.getQueriesData<Artifact[]>({
    queryKey: keys.tasks(scope),
  })) {
    if (artifacts?.some((artifact) => artifact.id === artifactId)) {
      void queryClient.invalidateQueries({ queryKey: taskKey, exact: true });
    }
  }
}

export type DaemonInvalidationScope =
  | "fleet"
  | "daemon"
  | "daemonEnrollment"
  | "all";

export function invalidateDaemonQueries(
  connectionId: string,
  scope: DaemonInvalidationScope = "all",
  daemonId?: string
) {
  const scopesFor: readonly (readonly unknown[])[] = (() => {
    switch (scope) {
      case "fleet":
        return [queryKeys.daemons.fleet(connectionId)];
      case "daemon":
        return daemonId
          ? [
              queryKeys.daemons.fleet(connectionId),
              queryKeys.daemons.detail(connectionId, daemonId),
            ]
          : [queryKeys.daemons.fleet(connectionId)];
      case "daemonEnrollment":
        return daemonId
          ? [
              queryKeys.daemons.fleet(connectionId),
              queryKeys.daemons.detail(connectionId, daemonId),
              queryKeys.daemons.enrollment(connectionId, daemonId),
            ]
          : [queryKeys.daemons.fleet(connectionId)];
      case "all":
        return [queryKeys.daemons.all(connectionId)];
    }
  })();
  for (const queryKey of scopesFor) {
    void queryClient.invalidateQueries({ queryKey });
  }
}

/** Reconcile a server-confirmed daemon mutation without making it optimistic. */
export function upsertDaemonInQueryCache(
  connectionId: string,
  daemon: Daemon
): void {
  queryClient.setQueryData<Daemon[] | undefined>(
    queryKeys.daemons.fleet(connectionId),
    (current) => {
      if (!current) return current;
      const index = current.findIndex(
        (candidate) => candidate.id === daemon.id
      );
      if (index === -1) return [...current, daemon];
      const next = current.slice();
      next[index] = daemon;
      return next;
    }
  );
  queryClient.setQueryData<Daemon | null | undefined>(
    queryKeys.daemons.detail(connectionId, daemon.id),
    (current) => (current === undefined ? current : daemon)
  );
}

/** Reconcile a server-confirmed daemon mutation without making it optimistic. */
export function updateDaemonInQueryCache(
  connectionId: string,
  daemon: Daemon
): void {
  upsertDaemonInQueryCache(connectionId, daemon);
}

export function mergeDaemonMetricsInQueryCache(
  connectionId: string,
  daemonId: string,
  metrics: DaemonMetrics
): void {
  setExistingQueryData<Daemon[]>(
    queryKeys.daemons.fleet(connectionId),
    (current) => {
      if (!current) return current;
      const index = current.findIndex((daemon) => daemon.id === daemonId);
      if (index === -1) return current;
      const next = current.slice();
      next[index] = { ...next[index], ...metrics };
      return next;
    }
  );
  setExistingQueryData<Daemon | null>(
    queryKeys.daemons.detail(connectionId, daemonId),
    (current) => (current ? { ...current, ...metrics } : current)
  );
}

/** Remove a daemon only after the server has confirmed terminal unregister. */
export function removeDaemonFromQueryCache(
  connectionId: string,
  daemonId: string
): void {
  queryClient.setQueryData<Daemon[] | undefined>(
    queryKeys.daemons.fleet(connectionId),
    (current) => current?.filter((daemon) => daemon.id !== daemonId)
  );
  queryClient.removeQueries({
    queryKey: queryKeys.daemons.detail(connectionId, daemonId),
    exact: true,
  });
}

export function upsertStepExecutionInList(
  executions: readonly StepExecution[],
  execution: StepExecution
): StepExecution[] {
  const executionId = execution.id;
  if (!executionId) return [...executions, execution];

  const index = executions.findIndex((item) => item.id === executionId);
  if (index === -1) return [...executions, execution];

  const next = executions.slice();
  next[index] = execution;
  return next;
}

export function mergeFetchedStepExecutions(
  fetchedExecutions: readonly StepExecution[],
  currentExecutions: readonly StepExecution[] | undefined,
  executionsAtFetchStart: readonly StepExecution[] | undefined
): StepExecution[] {
  const currentById = new Map(
    (currentExecutions ?? [])
      .filter((execution) => execution.id)
      .map((execution) => [execution.id!, execution])
  );
  const atFetchStartById = new Map(
    (executionsAtFetchStart ?? [])
      .filter((execution) => execution.id)
      .map((execution) => [execution.id!, execution])
  );
  const fetchedIds = new Set<string>();

  const merged = fetchedExecutions.map((execution) => {
    if (!execution.id) return execution;
    fetchedIds.add(execution.id);
    const current = currentById.get(execution.id);
    const atFetchStart = atFetchStartById.get(execution.id);
    return current && current !== atFetchStart ? current : execution;
  });

  for (const execution of currentExecutions ?? []) {
    if (!execution.id) continue;
    if (fetchedIds.has(execution.id)) continue;
    if (execution === atFetchStartById.get(execution.id)) continue;
    merged.push(execution);
  }

  return merged;
}

/**
 * Merge a TaskRun fetch without allowing a websocket update received during
 * that fetch to be replaced by its older response.
 */
export function mergeFetchedTaskRuns(
  fetchedRuns: readonly TaskRun[],
  currentRuns: readonly TaskRun[] | undefined,
  runsAtFetchStart: readonly TaskRun[] | undefined
): TaskRun[] {
  const currentById = new Map((currentRuns ?? []).map((run) => [run.id, run]));
  const atFetchStartById = new Map(
    (runsAtFetchStart ?? []).map((run) => [run.id, run])
  );
  const fetchedIds = new Set<string>();

  const merged = fetchedRuns.map((run) => {
    fetchedIds.add(run.id);
    const current = currentById.get(run.id);
    return current && current !== atFetchStartById.get(run.id) ? current : run;
  });

  for (const run of currentRuns ?? []) {
    if (!fetchedIds.has(run.id) && run !== atFetchStartById.get(run.id)) {
      merged.push(run);
    }
  }
  return merged;
}

export function upsertTaskRunInQueryCache(
  taskRun: TaskRun,
  scope = getSelectedProjectScope()
) {
  if (!belongsToCurrentConnection(scope)) return;
  const key = queryKeys.taskRuns.byTask(scope, taskRun.task_id);
  queryClient.setQueryData<TaskRun[]>(key, (runs = []) => {
    const index = runs.findIndex((run) => run.id === taskRun.id);
    if (index === -1) return [...runs, taskRun];
    const next = runs.slice();
    next[index] = taskRun;
    return next;
  });
}

export function removeTaskRunsFromQueryCache(
  taskId: string,
  scope = getSelectedProjectScope()
) {
  if (!belongsToCurrentConnection(scope)) return;
  queryClient.removeQueries({
    queryKey: queryKeys.taskRuns.byTask(scope, taskId),
  });
}

export function mergeFetchedTaskRunTrace(
  fetchedTrace: TaskRunTrace,
  currentTrace: TaskRunTrace | undefined,
  traceAtFetchStart: TaskRunTrace | undefined
): TaskRunTrace {
  return {
    ...fetchedTrace,
    step_executions: mergeFetchedStepExecutions(
      fetchedTrace.step_executions ?? [],
      currentTrace?.step_executions,
      traceAtFetchStart?.step_executions
    ),
  };
}

export function upsertStepExecutionInQueryCache(
  execution: StepExecution,
  options: UpsertStepExecutionOptions = {}
) {
  const scope = options.scope ?? getSelectedProjectScope();
  const taskId = options.taskId ?? execution.task_id;
  const taskRunId = options.taskRunId ?? execution.task_run_id ?? null;

  if (execution.id) {
    setExistingQueryData<StepExecution | null>(
      queryKeys.executions.byId(scope, execution.id),
      () => execution
    );
  }

  if (taskId) {
    setExistingQueryData<StepExecution[]>(
      queryKeys.executions.byTask(scope, taskId),
      (executions) => upsertStepExecutionInList(executions ?? [], execution)
    );
  }

  if (taskRunId) {
    setExistingQueryData<TaskRunTrace>(
      queryKeys.executions.byRun(scope, taskRunId),
      (trace) => ({
        root_task_run_id: trace?.root_task_run_id ?? taskRunId,
        task_runs: trace?.task_runs ?? [],
        step_executions: upsertStepExecutionInList(
          trace?.step_executions ?? [],
          execution
        ),
        session_logs: [],
      })
    );
  }
}

export function invalidateSubtreeExecutionSummaries(
  scope = getSelectedProjectScope()
) {
  if (!belongsToCurrentConnection(scope)) return;

  void queryClient.invalidateQueries({
    queryKey: queryKeys.executions.subtreeSummaries(scope),
  });
}

export function upsertTaskInQueryCache(
  task: Task,
  scope = getSelectedProjectScope(),
  merge = mergeTask
) {
  if (!belongsToCurrentConnection(scope)) return;
  queryClient.setQueryData<Task | undefined>(
    queryKeys.tasks.detail(scope, task.id),
    (existing) => (existing ? merge(existing, task) : task)
  );
  upsertReadyTask(task, scope);

  const lists = queryClient.getQueriesData<Task[]>({
    queryKey: queryKeys.tasks.lists(scope),
  });
  for (const [key, currentTasks] of lists) {
    if (!currentTasks) continue;
    const next = reconcileTaskList(
      currentTasks,
      task,
      taskListFilterFromKey(key),
      scope,
      merge
    );
    if (next !== currentTasks) queryClient.setQueryData(key, next);
  }
}

/** Update only persisted task location IDs after a movement event. */
export function updateTaskLocationInQueryCache(
  taskId: string,
  currentStepId: string | null,
  workflowId: string | null | undefined,
  scope = getSelectedProjectScope()
) {
  if (!belongsToCurrentConnection(scope)) return;
  const update = (task: Task): Task => ({
    ...task,
    current_step_id: currentStepId,
    ...(workflowId !== undefined ? { workflow_id: workflowId } : {}),
  });

  queryClient.setQueryData<Task | undefined>(
    queryKeys.tasks.detail(scope, taskId),
    (task) => (task ? update(task) : task)
  );
  for (const [key] of queryClient.getQueriesData<Task[]>({
    queryKey: queryKeys.tasks.lists(scope),
  })) {
    const filter = taskListFilterFromKey(key);
    queryClient.setQueryData<Task[] | undefined>(key, (tasks) => {
      if (!tasks) return tasks;
      const existing = tasks.find((task) => task.id === taskId);
      return existing
        ? reconcileTaskList(tasks, update(existing), filter, scope)
        : tasks;
    });
  }
  queryClient.setQueryData<Task[] | undefined>(
    queryKeys.tasks.ready(scope),
    (tasks) => tasks?.map((task) => (task.id === taskId ? update(task) : task))
  );
}

export function removeTaskFromQueryCache(
  taskId: string,
  scope = getSelectedProjectScope()
) {
  if (!belongsToCurrentConnection(scope)) return;
  queryClient.removeQueries({
    queryKey: queryKeys.tasks.detail(scope, taskId),
  });

  const lists = queryClient.getQueriesData<Task[]>({
    queryKey: queryKeys.tasks.lists(scope),
  });
  for (const [key] of lists) {
    queryClient.setQueryData<Task[] | undefined>(key, (currentTasks) =>
      currentTasks?.filter((task) => task.id !== taskId)
    );
  }

  queryClient.setQueryData<Task[] | undefined>(
    queryKeys.tasks.ready(scope),
    (tasks) => tasks?.filter((task) => task.id !== taskId)
  );

  removeTaskFromHistoryCache(taskId, scope);
  reloadRunTrees(scope);
}

export function replaceTaskRunControlsInQueryCache(
  taskId: string,
  runControls: TaskRunControls | null,
  scope = getSelectedProjectScope(),
  endedRunId?: string
) {
  if (!belongsToCurrentConnection(scope)) return;
  const replaceControls = (task: Task): Task => {
    if (endedRunId && task.run_controls?.active_run?.id !== endedRunId) {
      return task;
    }
    return taskRunControlsEqual(task.run_controls, runControls)
      ? task
      : { ...task, run_controls: runControls };
  };

  queryClient.setQueryData<Task | undefined>(
    queryKeys.tasks.detail(scope, taskId),
    (task) => (task ? replaceControls(task) : task)
  );

  const lists = queryClient.getQueriesData<Task[]>({
    queryKey: queryKeys.tasks.lists(scope),
  });
  for (const [key] of lists) {
    queryClient.setQueryData<Task[] | undefined>(key, (currentTasks) =>
      currentTasks?.map((task) =>
        task.id === taskId ? replaceControls(task) : task
      )
    );
  }

  mapReadyTasks(scope, (task) =>
    task.id === taskId ? replaceControls(task) : task
  );
}

export function hasTaskInQueryCache(
  taskId: string,
  scope = getSelectedProjectScope()
) {
  if (queryClient.getQueryData(queryKeys.tasks.detail(scope, taskId))) {
    return true;
  }

  const lists = queryClient.getQueriesData<Task[]>({
    queryKey: queryKeys.tasks.lists(scope),
  });

  if (
    lists.some(([, tasks]) => (tasks ?? []).some((task) => task.id === taskId))
  ) {
    return true;
  }

  const readyTasks = queryClient.getQueryData<Task[]>(
    queryKeys.tasks.ready(scope)
  );

  return (readyTasks ?? []).some((task) => task.id === taskId);
}

function cachedTaskRows(taskId: string, scope: ProjectScope | null): Task[] {
  const detail = queryClient.getQueryData<Task>(
    queryKeys.tasks.detail(scope, taskId)
  );
  const lists = [
    ...queryClient
      .getQueriesData<Task[]>({ queryKey: queryKeys.tasks.lists(scope) })
      .map(([, tasks]) => tasks),
    queryClient.getQueryData<Task[]>(queryKeys.tasks.ready(scope)),
  ];
  return [
    ...(detail ? [detail] : []),
    ...lists.flatMap(
      (tasks) => tasks?.filter((task) => task.id === taskId) ?? []
    ),
  ];
}

/**
 * Watch a task while it is being read. The returned check reports whether a
 * cached copy was replaced, removed or opened since, in which case the answer
 * may be older than the cache.
 */
export function watchCachedTask(taskId: string, scope: ProjectScope | null) {
  const detailKey = queryKeys.tasks.detail(scope, taskId);
  const before = cachedTaskRows(taskId, scope);
  const hadDetail = queryClient.getQueryData(detailKey) !== undefined;
  return () => {
    const after = new Set(cachedTaskRows(taskId, scope));
    return (
      before.some((row) => !after.has(row)) ||
      (!hadDetail && queryClient.getQueryData(detailKey) !== undefined)
    );
  };
}

export function updateTaskSectionsInQueryCache(
  taskId: string,
  section: Section,
  action: "upsert" | "remove",
  scope = getSelectedProjectScope()
) {
  if (!belongsToCurrentConnection(scope)) return;
  const updateSections = (task: Task): Task => {
    const sections = task.sections ?? [];
    const index = sections.findIndex(
      (item) => item.type === section.type && item.order === section.order
    );

    if (action === "remove") {
      if (index === -1) return task;
      return {
        ...task,
        sections: sections.filter((_, sectionIndex) => sectionIndex !== index),
      };
    }

    if (index === -1) {
      return { ...task, sections: [...sections, section] };
    }

    const nextSections = sections.slice();
    nextSections[index] = section;
    return { ...task, sections: nextSections };
  };

  queryClient.setQueryData<Task | undefined>(
    queryKeys.tasks.detail(scope, taskId),
    (task) => (task ? updateSections(task) : task)
  );

  const lists = queryClient.getQueriesData<Task[]>({
    queryKey: queryKeys.tasks.lists(scope),
  });
  for (const [key] of lists) {
    queryClient.setQueryData<Task[] | undefined>(key, (currentTasks) =>
      currentTasks?.map((task) =>
        task.id === taskId ? updateSections(task) : task
      )
    );
  }

  mapReadyTasks(scope, (task) =>
    task.id === taskId ? updateSections(task) : task
  );
}

export function upsertWorkflowInQueryCache(
  workflow: Workflow,
  scope = getSelectedProjectScope()
) {
  if (!belongsToCurrentConnection(scope)) return;
  markListChanged(queryKeys.workflows.list(scope));
  queryClient.setQueryData<Workflow[] | undefined>(
    queryKeys.workflows.list(scope),
    (workflows) => {
      if (!workflows) return workflows;
      const current = workflows;
      const index = current.findIndex((item) => item.id === workflow.id);
      if (index === -1) return [...current, workflow];
      const next = current.slice();
      next[index] = workflow;
      return next;
    }
  );

  const details = queryClient.getQueriesData<WorkflowWithTasks>({
    queryKey: queryKeys.workflows.details(scope),
  });
  for (const [key, value] of details) {
    const detailKey = key as WorkflowDetailKey;
    if (detailKey.at(-1) !== workflow.id || !value) continue;
    queryClient.setQueryData(key, { ...value, workflow });
  }
}

/**
 * Apply a step to its `steps.byId` entry.
 *
 * Realtime step payloads carry no outgoing edges (`includesTransitions:
 * false`): their `transitions_to` / `transition_sessions` are placeholders, so
 * the cached edges are kept and a step without a complete cached entry is
 * refetched rather than seeded with empty edges.
 */
export function upsertStepInQueryCache(
  step: Step,
  scope = getSelectedProjectScope(),
  { includesTransitions = true }: { includesTransitions?: boolean } = {}
) {
  if (!step.id) return;
  const key = queryKeys.steps.byId(scope, step.id);
  if (includesTransitions) {
    queryClient.setQueryData<Step | null>(key, step);
    return;
  }
  const existing = queryClient.getQueryData<Step | null>(key);
  if (!existing) {
    void queryClient.invalidateQueries({ queryKey: key, exact: true });
    return;
  }
  const next: Step = {
    ...step,
    transitions_to: existing.transitions_to,
    transition_sessions: existing.transition_sessions ?? {},
  };
  queryClient.setQueryData<Step | null>(key, next);
}

/** Apply an outgoing-edge change to the source step's `steps.byId` entry. */
export function applyStepTransitionToQueryCache(
  event: StepTransitionChangedEvent,
  scope = getSelectedProjectScope()
) {
  if (!belongsToCurrentConnection(scope)) return;
  const { from_step_id: fromStepId, to_step_id: toStepId } = event;
  if (!fromStepId || !toStepId) return;
  queryClient.setQueryData<Step | null>(
    queryKeys.steps.byId(scope, fromStepId),
    (step) => {
      if (!step) return step;
      const sessions = { ...step.transition_sessions };
      delete sessions[toStepId];
      if (event.change_type === "Deleted") {
        return {
          ...step,
          transitions_to: step.transitions_to.filter((id) => id !== toStepId),
          transition_sessions: sessions,
        };
      }
      if (event.session) sessions[toStepId] = event.session;
      return {
        ...step,
        transitions_to: step.transitions_to.includes(toStepId)
          ? step.transitions_to
          : [...step.transitions_to, toStepId],
        transition_sessions: sessions,
      };
    }
  );
}

export function removeStepFromQueryCache(
  stepId: string,
  scope = getSelectedProjectScope()
) {
  if (!belongsToCurrentConnection(scope)) return;
  queryClient.removeQueries({
    queryKey: queryKeys.steps.byId(scope, stepId),
    exact: true,
  });
}

export function upsertWorkflowTransitionInQueryCache(
  transition: WorkflowTransitionDetails,
  scope = getSelectedProjectScope()
) {
  if (!belongsToCurrentConnection(scope)) return;
  markListChanged(queryKeys.workflowTransitions.list(scope));
  queryClient.setQueryData<WorkflowTransitionDetails[]>(
    queryKeys.workflowTransitions.list(scope),
    (transitions) => {
      if (!transitions) return transitions;
      const index = transitions.findIndex((item) => item.id === transition.id);
      if (index < 0) return [...transitions, transition];
      const next = transitions.slice();
      next[index] = transition;
      return next;
    }
  );
}

export function removeWorkflowTransitionFromQueryCache(
  transitionId: string,
  scope = getSelectedProjectScope()
) {
  if (!belongsToCurrentConnection(scope)) return;
  markListChanged(queryKeys.workflowTransitions.list(scope));
  queryClient.setQueryData<WorkflowTransitionDetails[]>(
    queryKeys.workflowTransitions.list(scope),
    (transitions) =>
      transitions?.filter((transition) => transition.id !== transitionId)
  );
}

export function removeWorkflowFromQueryCache(
  workflowId: string,
  scope = getSelectedProjectScope()
) {
  if (!belongsToCurrentConnection(scope)) return;
  queryClient.removeQueries({
    queryKey: queryKeys.workflows.detail(scope, workflowId),
  });

  markListChanged(queryKeys.workflows.list(scope));
  queryClient.setQueryData<Workflow[] | undefined>(
    queryKeys.workflows.list(scope),
    (workflows) =>
      workflows?.filter((workflow) => workflow.id !== workflowId)
  );
}

const BACKFILL_REFRESH_SECTIONS = new Set([
  "tasks",
  "taskRuns",
  "taskRunHistory",
  "localChatProjectHistory",
  "pipelineSummary",
]);

/**
 * Invalidate cached task lists, details, and related views for a project after
 * its key prefix changes or backfills. Uses the default active refetch policy
 * so inactive cached projects are marked stale and refetch with their own
 * active scope when reopened rather than invoking unscoped commands early.
 */
export function invalidateProjectTasksAfterBackfill(projectId: string) {
  return queryClient.invalidateQueries({
    predicate: (query) => {
      const [root, , cachedProjectId, section] = query.queryKey;
      return (
        root === "project" &&
        cachedProjectId === projectId &&
        typeof section === "string" &&
        BACKFILL_REFRESH_SECTIONS.has(section)
      );
    },
  });
}
