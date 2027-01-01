import type {
  ProjectRevisions,
  ProjectScope,
  SyncBranch,
  WorkspaceReadOperation,
  WorkspaceReadTarget,
} from "../bindings";
import type { TaskFilterOptions } from "../bindings";
import { artifactSourceKey, type ExecutionArtifactSource, type LatestArtifactSource } from "./artifactSource";

/** Collapse equivalent unfiltered filters to one project-scoped cache key. */
export function normalizeTaskFilter(
  filter: TaskFilterOptions | null | undefined
): TaskFilterOptions | null {
  if (!filter) return null;
  return Object.values(filter).every((value) => value === null) ? null : filter;
}

export const queryKeys = {
  github: {
    root: ["github"] as const,
    worktree: (path: string, branch: string) =>
      ["github", "worktree", path, branch] as const,
    head: (path: string, branch: string) =>
      ["github", "head", path, branch] as const,
    remotes: ["github", "remote"] as const,
    branches: ["github", "branches"] as const,
    branchPrs: (scope: ProjectScope | null) =>
      ["github", "branches", ...queryKeys.project(scope)] as const,
    ofBranches: (scope: ProjectScope | null, branches: readonly string[]) =>
      [...queryKeys.github.branchPrs(scope), branches] as const,
    listsChecks: ["github", "branches", "checks"] as const,
    /** Checks read for a whole list, by pull request. */
    listChecks: (prs: readonly string[]) =>
      [...queryKeys.github.listsChecks, prs] as const,
    remote: (key: string, branches: string[], numbers: number[]) =>
      ["github", "remote", key, branches, numbers] as const,
    checks: (path: string, branch: string, repo: string, number: number) =>
      ["github", "checks", path, branch, repo, number] as const,
    ciRunsOf: (host: string, repo: string) =>
      ["github", "ci-run", host, repo] as const,
    /** One attempt of a workflow run; the latest is `null`. */
    ciRun: (host: string, repo: string, run: string, attempt: number | null) =>
      ["github", "ci-run", host, repo, run, attempt] as const,
    threads: (path: string, branch: string, repo: string, number: number) =>
      ["github", "threads", path, branch, repo, number] as const,
  },
  chatSaveFailures: ["local-chat-save-failures"] as const,
  localChatSessions: ["local-chat-sessions"] as const,
  projectRoot: () => ["project"] as const,
  connection: (id: string | null) => [...queryKeys.projectRoot(), id] as const,
  project: (scope: ProjectScope | null) =>
    [
      ...queryKeys.connection(scope?.connection_id ?? null),
      scope?.project_id ?? null,
    ] as const,
  executionLogs:(scope:ProjectScope|null,id?:string)=>[...queryKeys.project(scope),"executionLogs",...(id?[id]:[])] as const,
  savedProjects: (connectionId: string | null) =>
    ["sacrum", connectionId, "savedProjects"] as const,
  currentProject: (scope: ProjectScope | null) =>
    [...queryKeys.project(scope), "currentProject"] as const,
  sacrumConnection: () => ["sacrumConnection"] as const,
  projectNameCheck: (path: string, name: string) =>
    ["projectNameCheck", path, name] as const,
  backendProjects: () => ["backendProjects"] as const,
  projectNumbering: (projectId: string) => ["projectNumbering", projectId] as const,
  homeDirectory: () => ["homeDirectory"] as const,
  machine: {
    root: ["machine"] as const,
    tools: ["machine", "tools"] as const,
    agents: ["machine", "agents"] as const,
    backend: ["machine", "backend"] as const,
    daemon: ["machine", "daemon"] as const,
    assets: ["machine", "assets"] as const,
    runtimes: ["machine", "runtimes"] as const,
  },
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
    projectLocations: (connectionId: string) =>
      [...queryKeys.daemons.all(connectionId), "projectLocations"] as const,
    revisionFreshness: (
      connectionId: string,
      projects: readonly ProjectRevisions[]
    ) =>
      [
        ...queryKeys.daemons.all(connectionId),
        "revisionFreshness",
        projects,
      ] as const,
    taskPlacements: (connectionId: string) =>
      [...queryKeys.daemons.all(connectionId), "taskPlacements"] as const,
    remoteWorkspace: (
      connectionId: string,
      { location_id, project_id, task_id }: WorkspaceReadTarget,
      operation: WorkspaceReadOperation
    ) =>
      [
        ...queryKeys.daemons.all(connectionId),
        "remoteWorkspace",
        location_id,
        project_id,
        task_id,
        operation,
      ] as const,
  },
  tasks: {
    all: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "tasks"] as const,
    lists: (scope: ProjectScope | null) =>
      [...queryKeys.tasks.all(scope), "list"] as const,
    list: (
      scope: ProjectScope | null,
      filter: TaskFilterOptions | null | undefined
    ) =>
      [...queryKeys.tasks.lists(scope), normalizeTaskFilter(filter)] as const,
    ready: (scope: ProjectScope | null) =>
      [...queryKeys.tasks.all(scope), "ready"] as const,
    details: (scope: ProjectScope | null) =>
      [...queryKeys.tasks.all(scope), "detail"] as const,
    detail: (scope: ProjectScope | null, id: string) =>
      [...queryKeys.tasks.details(scope), id] as const,
  },
  localChatProjectHistory: {
    all: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "localChatProjectHistory"] as const,
    cachedExclusions: (scope: ProjectScope | null, projectId: string) =>
      [
        ...queryKeys.localChatProjectHistory.all(scope),
        "cachedExclusions",
        projectId,
      ] as const,
    reads: (scope: ProjectScope | null, projectId: string) =>
      [
        ...queryKeys.localChatProjectHistory.all(scope),
        "read",
        projectId,
      ] as const,
    read: (
      scope: ProjectScope | null,
      projectId: string,
      includeCompleted: boolean
    ) =>
      [
        ...queryKeys.localChatProjectHistory.reads(scope, projectId),
        includeCompleted,
      ] as const,
  },
  artifacts: {
    all: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "artifacts"] as const,
    project: (scope: ProjectScope | null) =>
      [...queryKeys.artifacts.all(scope), "project"] as const,
    presentations: (scope: ProjectScope | null) =>
      [...queryKeys.artifacts.all(scope), "presentations"] as const,
    /** Every source's reading of the latest version. */
    inspectors: (scope: ProjectScope | null, artifactId: string) =>
      [...queryKeys.artifacts.all(scope), "inspector", artifactId] as const,
    inspector: (scope: ProjectScope | null, artifactId: string, source: LatestArtifactSource) =>
      [...queryKeys.artifacts.inspectors(scope, artifactId), ...artifactSourceKey(source)] as const,
    tasks: (scope: ProjectScope | null) =>
      [...queryKeys.artifacts.all(scope), "task"] as const,
    task: (scope: ProjectScope | null, taskId: string) =>
      [...queryKeys.artifacts.tasks(scope), taskId] as const,
    runs: (scope: ProjectScope | null) =>
      [...queryKeys.artifacts.all(scope), "run"] as const,
    run: (scope: ProjectScope | null, runId: string) =>
      [...queryKeys.artifacts.runs(scope), runId] as const,
  },
  reviews: {
    all: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "reviews"] as const,
    list: (scope: ProjectScope | null) =>
      [...queryKeys.reviews.all(scope), "list"] as const,
    detail: (scope: ProjectScope | null, id: string) =>
      [...queryKeys.reviews.all(scope), "detail", id] as const,
    standings: (scope: ProjectScope | null) =>
      [...queryKeys.reviews.all(scope), "standing"] as const,
    standing: (scope: ProjectScope | null, branches: readonly SyncBranch[]) =>
      [...queryKeys.reviews.standings(scope), branches] as const,
  },
  /** Apart from `reviews`: a chunk marked reviewed does not list the tasks again. */
  reviewTickets: (scope: ProjectScope | null, reviewIds: readonly string[]) =>
    [...queryKeys.project(scope), "reviewTickets", reviewIds] as const,
  /** Apart from `reviews`: a chunk marked reviewed does not ask GitHub again. */
  reviewIntent: (scope: ProjectScope | null, reviewId: string, pr: number | null) =>
    [...queryKeys.project(scope), "reviewIntent", reviewId, pr] as const,
  /** Apart from `reviews`: a review that changes does not change these. */
  reviewBranches: {
    list: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "reviewBranches", "list"] as const,
    sizes: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "reviewBranches", "size"] as const,
    size: (scope: ProjectScope | null, branch: string, remote: string | null) =>
      [...queryKeys.reviewBranches.sizes(scope), branch, remote] as const,
    asks: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "reviewBranches", "asked"] as const,
    /** Asking the remote: a change to the review does not ask it again. */
    asked: (scope: ProjectScope | null, reviewId: string, prHead: string | null) =>
      [...queryKeys.reviewBranches.asks(scope), reviewId, prHead] as const,
    /** Reading GitHub and the remote on demand. */
    refresh: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "reviewBranches", "refresh"] as const,
  },
  workflows: {
    all: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "workflows"] as const,
    list: (scope: ProjectScope | null) =>
      [...queryKeys.workflows.all(scope), "list"] as const,
    details: (scope: ProjectScope | null) =>
      [...queryKeys.workflows.all(scope), "detail"] as const,
    detail: (scope: ProjectScope | null, id: string) =>
      [...queryKeys.workflows.details(scope), id] as const,
  },
  steps: {
    all: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "steps"] as const,
    byId: (scope: ProjectScope | null, stepId: string) =>
      [...queryKeys.steps.all(scope), "byId", stepId] as const,
  },
  workflowTransitions: {
    all: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "workflowTransitions"] as const,
    list: (scope: ProjectScope | null) =>
      [...queryKeys.workflowTransitions.all(scope), "list"] as const,
  },
  pipelineSummary: (scope: ProjectScope | null) =>
    [...queryKeys.project(scope), "pipelineSummary"] as const,
  executions: {
    all: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "executions"] as const,
    byTask: (scope: ProjectScope | null, taskId: string) =>
      [...queryKeys.executions.all(scope), "byTask", taskId] as const,
    byId: (scope: ProjectScope | null, executionId: string) =>
      [...queryKeys.executions.all(scope), "byId", executionId] as const,
    byRun: (scope: ProjectScope | null, runId: string) =>
      [...queryKeys.executions.all(scope), "byRun", runId] as const,
    subtreeSummaries: (scope: ProjectScope | null) =>
      [...queryKeys.executions.all(scope), "subtreeSummary"] as const,
    subtreeSummary: (scope: ProjectScope | null, taskId: string) =>
      [...queryKeys.executions.subtreeSummaries(scope), taskId] as const,
  },
  /** A revision never changes, so nothing invalidates its changes. */
  reviewChanges: (revisionId: string) =>
    ["reviewChanges", revisionId] as const,
  /** Nor does what an edit changed. */
  reviewEditChanges: (editId: string) => ["reviewEditChanges", editId] as const,
  /** Gate fields derived by Rust from an `output_schema`, keyed by its JSON. */
  gateFields: (schemaJson: string) => ["gateFields", schemaJson] as const,
  humanInputDrafts: {
    all: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "humanInputDrafts"] as const,
    byExecution: (scope: ProjectScope | null, executionId: string) =>
      [...queryKeys.humanInputDrafts.all(scope), executionId] as const,
    /** Keyed by the draft's last change, so a change reads it again. */
    detail: (
      scope: ProjectScope | null,
      executionId: string,
      updatedAt: string | null
    ) =>
      [
        ...queryKeys.humanInputDrafts.byExecution(scope, executionId),
        updatedAt,
      ] as const,
  },
  runSnapshot: (scope: ProjectScope | null, runId: string) =>
    [...queryKeys.project(scope), "runSnapshot", runId] as const,
  taskRuns: {
    all: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "taskRuns"] as const,
    byTask: (scope: ProjectScope | null, taskId: string) =>
      [...queryKeys.taskRuns.all(scope), "byTask", taskId] as const,
  },
  /** What runs originally did. Nothing edited afterwards invalidates these. */
  runHistory: {
    all: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "runHistory"] as const,
    trees: (scope: ProjectScope | null) =>
      [...queryKeys.runHistory.all(scope), "tree"] as const,
    tree: (scope: ProjectScope | null, rootRunId: string) =>
      [...queryKeys.runHistory.trees(scope), rootRunId] as const,
    executions: (scope: ProjectScope | null, runId: string) =>
      [...queryKeys.runHistory.all(scope), "executions", runId] as const,
    evidence: (scope: ProjectScope | null, runId: string, executionId: string) =>
      [...queryKeys.runHistory.all(scope), "evidence", runId, executionId] as const,
    /** Apart from `artifacts`, whose readings follow every write. */
    artifactVersion: (scope: ProjectScope | null, artifactId: string, source: ExecutionArtifactSource) =>
      [...queryKeys.runHistory.all(scope), "artifactVersion", artifactId, ...artifactSourceKey(source)] as const,
  },
  /** Project-scoped, paginated run history; separate from per-task caches. */
  taskRunHistory: {
    all: (scope: ProjectScope | null) =>
      [...queryKeys.project(scope), "taskRunHistory"] as const,
    list: (
      scope: ProjectScope | null,
      includeCompleted: boolean,
      search: string
    ) =>
      [
        ...queryKeys.taskRunHistory.all(scope),
        { includeCompleted, search },
      ] as const,
    openTasks: (scope: ProjectScope | null) =>
      [
        ...queryKeys.taskRunHistory.all(scope),
        "openTasks",
        { includeCompleted: false, search: "" },
      ] as const,
  },
};
