import type { TaskFilterOptions } from "../bindings";

/** Collapse equivalent unfiltered filters to one project-scoped cache key. */
export function normalizeTaskFilter(
  filter: TaskFilterOptions | null | undefined
): TaskFilterOptions | null {
  if (!filter) return null;
  return Object.values(filter).every((value) => value === null) ? null : filter;
}

export const queryKeys = {
  projectRoot: () => ["project"] as const,
  project: (generation: number) => ["project", generation] as const,
  sacrumConnection: () => ["sacrumConnection"] as const,
  daemons: {
    unresolved: "unresolved",
    all: (connectionId: string) => ["sacrum", connectionId, "daemons"] as const,
    fleet: (connectionId: string) =>
      [...queryKeys.daemons.all(connectionId), "fleet"] as const,
    details: (connectionId: string) =>
      [...queryKeys.daemons.all(connectionId), "detail"] as const,
    detail: (connectionId: string, daemonId: string) =>
      [...queryKeys.daemons.details(connectionId), daemonId] as const,
    enrollment: (connectionId: string, daemonId: string) =>
      [...queryKeys.daemons.all(connectionId), "enrollment", daemonId] as const,
  },
  tasks: {
    all: (generation: number) =>
      [...queryKeys.project(generation), "tasks"] as const,
    lists: (generation: number) =>
      [...queryKeys.tasks.all(generation), "list"] as const,
    list: (generation: number, filter: TaskFilterOptions | null | undefined) =>
      [
        ...queryKeys.tasks.lists(generation),
        normalizeTaskFilter(filter),
      ] as const,
    ready: (generation: number) =>
      [...queryKeys.tasks.all(generation), "ready"] as const,
    details: (generation: number) =>
      [...queryKeys.tasks.all(generation), "detail"] as const,
    detail: (generation: number, id: string) =>
      [...queryKeys.tasks.details(generation), id] as const,
  },
  localChatProjectHistory: {
    all: (generation: number) =>
      [...queryKeys.project(generation), "localChatProjectHistory"] as const,
    cachedExclusions: (generation: number, projectId: string) =>
      [
        ...queryKeys.localChatProjectHistory.all(generation),
        "cachedExclusions",
        projectId,
      ] as const,
    reads: (generation: number, projectId: string) =>
      [
        ...queryKeys.localChatProjectHistory.all(generation),
        "read",
        projectId,
      ] as const,
    read: (generation: number, projectId: string, includeCompleted: boolean) =>
      [
        ...queryKeys.localChatProjectHistory.reads(generation, projectId),
        includeCompleted,
      ] as const,
  },
  artifacts: {
    all: (generation: number) =>
      [...queryKeys.project(generation), "artifacts"] as const,
    project: (generation: number) =>
      [...queryKeys.artifacts.all(generation), "project"] as const,
    presentations: (generation: number) =>
      [...queryKeys.artifacts.all(generation), "presentations"] as const,
    inspector: (generation: number, artifactId: string) =>
      [...queryKeys.artifacts.all(generation), "inspector", artifactId] as const,
    tasks: (generation: number) =>
      [...queryKeys.artifacts.all(generation), "task"] as const,
    task: (generation: number, taskId: string) =>
      [...queryKeys.artifacts.tasks(generation), taskId] as const,
  },
  workflows: {
    all: (generation: number) =>
      [...queryKeys.project(generation), "workflows"] as const,
    list: (generation: number) =>
      [...queryKeys.workflows.all(generation), "list"] as const,
    details: (generation: number) =>
      [...queryKeys.workflows.all(generation), "detail"] as const,
    detail: (generation: number, id: string) =>
      [...queryKeys.workflows.details(generation), id] as const,
  },
  steps: {
    all: (generation: number) =>
      [...queryKeys.project(generation), "steps"] as const,
    byId: (generation: number, stepId: string) =>
      [...queryKeys.steps.all(generation), "byId", stepId] as const,
  },
  workflowTransitions: {
    all: (generation: number) =>
      [...queryKeys.project(generation), "workflowTransitions"] as const,
    list: (generation: number) =>
      [...queryKeys.workflowTransitions.all(generation), "list"] as const,
  },
  pipelineSummary: (generation: number) =>
    [...queryKeys.project(generation), "pipelineSummary"] as const,
  executions: {
    all: (generation: number) =>
      [...queryKeys.project(generation), "executions"] as const,
    byTask: (generation: number, taskId: string) =>
      [...queryKeys.executions.all(generation), "byTask", taskId] as const,
    byRun: (generation: number, runId: string) =>
      [...queryKeys.executions.all(generation), "byRun", runId] as const,
  },
  humanInputDrafts: {
    all: (generation: number) =>
      [...queryKeys.project(generation), "humanInputDrafts"] as const,
    byExecution: (generation: number, executionId: string) =>
      [...queryKeys.humanInputDrafts.all(generation), executionId] as const,
    /** Keyed by the draft's last change, so a change reads it again. */
    detail: (
      generation: number,
      executionId: string,
      updatedAt: string | null
    ) =>
      [
        ...queryKeys.humanInputDrafts.byExecution(generation, executionId),
        updatedAt,
      ] as const,
  },
  taskRuns: {
    all: (generation: number) =>
      [...queryKeys.project(generation), "taskRuns"] as const,
    byTask: (generation: number, taskId: string) =>
      [...queryKeys.taskRuns.all(generation), "byTask", taskId] as const,
  },
  /** Project-scoped, paginated run history; separate from per-task caches. */
  taskRunHistory: {
    all: (generation: number) =>
      [...queryKeys.project(generation), "taskRunHistory"] as const,
    list: (generation: number, includeCompleted: boolean, search: string) =>
      [
        ...queryKeys.taskRunHistory.all(generation),
        { includeCompleted, search },
      ] as const,
  },
};
