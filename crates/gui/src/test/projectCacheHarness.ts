import { QueryObserver } from "@tanstack/react-query";
import { act, renderHook } from "@testing-library/react";
import type { ProjectScope, Task, TaskRun } from "../bindings";
import { recoverAccountConnection } from "../hooks/useAccountReconnect";
import { taskDetailQueryOptions } from "../hooks/useTask";
import { useTaskChangeListener } from "../hooks/useTaskChangeListener";
import { useTaskRunChangeListener } from "../hooks/useTaskRunChangeListener";
import { queryClient } from "../query";
import { taskListOptions } from "../query/taskListOptions";
import { taskRunsQueryOptions } from "../query/taskRunQueries";
import { selectProjectScope } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { createMockTask, createMockTaskRun } from "./test-utils";

export const PROJECTS = ["a", "b"] as const;
export type Project = (typeof PROJECTS)[number];
export const SURFACES = ["list", "detail", "runs"] as const;
export type Surface = (typeof SURFACES)[number];
/** On the list surface the last version is the task's deletion. */
export const VERSIONS = 3;

type ProjectAction = "Select" | "Mutate" | "Deliver" | "Serve" | "Reply" | "Late" | "Replace";
export type Step =
  | readonly ["Disconnect", undefined?]
  | readonly ["Reconnect", undefined?]
  | readonly [ProjectAction, Project];
type Reply = { status: "ok"; data: Task[] | Task | TaskRun[] };
type Read = { answer: Reply | null; resolve: (reply: Reply) => void };
type Row = { by: string; v: number };

/** The two boundaries replaced by the test: daemon commands and events. */
export interface Boundary {
  read: (scope: ProjectScope) => Promise<Reply>;
  emit: Partial<Record<string, (event: { payload: unknown }) => void>>;
}

const scopeOf = (project: Project): ProjectScope => ({ connection_id: "account", project_id: project });
const both = <T>(of: (project: Project) => T): Record<Project, T> => ({ a: of("a"), b: of("b") });
const stamp = (version: number) => `2026-01-01T00:00:0${String(version)}Z`;
const UNLOADED: Row = { by: "", v: 0 };

/** The same row ID in both projects. Its text names the project and version. */
const taskAt = (project: Project, version: number) =>
  createMockTask({ id: "shared", title: `${project}:${String(version)}`, created_at: stamp(1), updated_at: stamp(version) });
const runAt = (project: Project, version: number) =>
  createMockTaskRun({
    id: "run", task_id: "shared", outcome_kind: `${project}:${String(version)}`,
    started_at: stamp(1), inserted_at: stamp(1), updated_at: stamp(version),
  });

const optionsFor = {
  list: (project: Project) => taskListOptions(scopeOf(project)),
  detail: (project: Project) => taskDetailQueryOptions(scopeOf(project), "shared"),
  runs: (project: Project) => taskRunsQueryOptions(scopeOf(project), "shared"),
};

/**
 * Drives the production queries, listeners, scope store and reconnect handler
 * through a schedule of ProjectCache.tla actions. Cache contents, the selected
 * project and pending reads are read back from production state.
 */
export class ProjectCacheHarness {
  private readonly rules: Record<ProjectAction, { can: (project: Project) => boolean; run: (project: Project) => void }> = {
    Select: {
      can: (project) => getSelectedProjectScope()?.project_id !== project,
      run: (project) => {
        selectProjectScope({ scope: scopeOf(project), same_connection: true });
        this.view(project);
      },
    },
    Replace: { can: () => true, run: (project) => { this.replaceConnection(project); } },
    Mutate: {
      can: (project) => this.server[project] < VERSIONS,
      run: (project) => {
        this.server[project] += 1;
        if (this.up) this.queue[project].push(this.server[project]);
      },
    },
    Deliver: {
      can: (project) => this.queue[project].length > 0,
      run: (project) => { this.deliver(project); },
    },
    Serve: {
      can: (project) => this.pending[project]?.answer === null,
      run: (project) => {
        const read = this.pending[project];
        if (read) read.answer = this.answer(project);
      },
    },
    Reply: {
      can: (project) => Boolean(this.pending[project]?.answer),
      run: (project) => { this.respond(this.pending, project); },
    },
    Late: {
      can: (project) => this.late[project] !== null,
      run: (project) => { this.respond(this.late, project); },
    },
  };
  readonly trace: { action?: string; params?: Project[]; state: unknown }[] = [];
  private readonly server = both(() => 1);
  private readonly known = both(() => 0);
  private readonly queue = both<number[]>(() => []);
  private readonly pending: Record<Project, Read | null> = both(() => null);
  private readonly late: Record<Project, Read | null> = both(() => null);
  private views: Partial<Record<Project, () => void>> = {};
  private up = true;

  private readonly surface: Surface;
  private readonly boundary: Boundary;

  constructor(surface: Surface, boundary: Boundary) {
    this.surface = surface;
    this.boundary = boundary;
  }

  async start() {
    queryClient.clear();
    this.boundary.read = (scope) => this.ask(scope.project_id as Project);
    selectProjectScope({ scope: scopeOf("a"), same_connection: false });
    renderHook(() => {
      useTaskChangeListener();
      useTaskRunChangeListener();
    });
    this.view("a");
    await this.settle();
    this.trace.push({ state: this.state() });
  }

  close() {
    for (const stop of Object.values(this.views)) stop();
    this.views = {};
  }

  can([action, project]: Step): boolean {
    if (action === "Disconnect") return this.up;
    if (action === "Reconnect") return !this.up;
    return this.rules[action].can(project);
  }

  async run(step: Step) {
    const [action, project] = step;
    if (!this.can(step)) throw new Error(`${step.join(" ")} is not possible here`);
    await act(async () => {
      this.perform(step);
      await this.settle();
    });
    for (const each of PROJECTS) this.known[each] = Math.max(this.known[each], this.cached(each).v);
    // A reply the query chose to discard is followed by another request.
    const reread = action === "Reply" && this.pending[project] !== null;
    this.trace.push({
      action: reread ? "Reread" : action,
      ...(project ? { params: [project] } : {}),
      state: this.state(),
    });
  }

  schedule() {
    return this.trace.flatMap(({ action, params = [] }) => (action ? [[action, ...params].join(" ")] : [])).join(", ");
  }

  /** The model's invariants, checked against production state. */
  violations(): string[] {
    const { cache, read } = this.state();
    return PROJECTS.flatMap((project) => {
      const row = cache[project];
      if (row.v === 0) return [];
      const settled = this.up && read[project] === "idle" && !this.queue[project].length;
      return [
        ...(row.by === project ? [] : [`Isolated ${project}`]),
        ...(row.v >= this.known[project] ? [] : [`Fresh ${project}`]),
        ...(settled && row.v !== this.server[project] ? [`Converged ${project}`] : []),
      ];
    });
  }

  state() {
    return {
      selected: getSelectedProjectScope()?.project_id,
      up: this.up,
      server: { ...this.server },
      queue: both((project) => [...this.queue[project]]),
      cache: both((project) => this.cached(project)),
      read: both((project) => this.readState(project)),
    };
  }

  private perform([action, project]: Step) {
    if (action === "Disconnect") {
      this.up = false;
      this.dropEvents();
    } else if (action === "Reconnect") {
      this.up = true;
      recoverAccountConnection();
    } else {
      this.rules[action].run(project);
    }
  }

  private replaceConnection(project: Project) {
    selectProjectScope({ scope: scopeOf(project), same_connection: false });
    this.close();
    for (const other of PROJECTS) {
      this.abandon(other);
      this.known[other] = 0;
    }
    this.dropEvents();
    this.up = true;
    this.view(project);
  }

  private respond(reads: Record<Project, Read | null>, project: Project) {
    const read = reads[project];
    reads[project] = null;
    if (read?.answer) read.resolve(read.answer);
  }

  private ask(project: Project) {
    this.abandon(project);
    return new Promise<Reply>((resolve) => {
      this.pending[project] = { answer: null, resolve };
    });
  }

  /** The model lets a replaced read answer once, with what it had been served. */
  private abandon(project: Project) {
    const read = this.pending[project];
    if (!read) return;
    read.answer ??= this.answer(project);
    this.late[project] = read;
    this.pending[project] = null;
  }

  private view(project: Project) {
    if (this.views[project]) return;
    const { queryKey, queryFn } = optionsFor[this.surface](project) as ReturnType<typeof taskRunsQueryOptions>;
    this.views[project] = new QueryObserver(queryClient, { queryKey, queryFn }).subscribe(() => undefined);
  }

  private deliver(project: Project) {
    const version = this.queue[project].shift();
    if (version === undefined) return;
    this.known[project] = Math.max(this.known[project], version);
    const event = { scope: scopeOf(project), task_id: "shared", change_type: "Updated" };
    if (this.surface === "runs") {
      this.boundary.emit.taskRunChangedEvent?.({
        payload: { ...event, task_run: runAt(project, version), run_controls: { kind: "present", controls: null } },
      });
    } else if (this.deleted(version)) {
      this.boundary.emit.taskChangedEvent?.({ payload: { ...event, change_type: "Deleted", task: null, archived: null } });
    } else {
      this.boundary.emit.taskChangedEvent?.({
        payload: { ...event, task: taskAt(project, version), archived: false },
      });
    }
  }

  private answer(project: Project): Reply {
    const version = this.server[project];
    if (this.surface === "detail") return { status: "ok", data: taskAt(project, version) };
    if (this.surface === "runs") return { status: "ok", data: [runAt(project, version)] };
    return { status: "ok", data: this.deleted(version) ? [] : [taskAt(project, version)] };
  }

  private dropEvents() {
    for (const project of PROJECTS) this.queue[project] = [];
  }

  private deleted(version: number) {
    return this.surface === "list" && version === VERSIONS;
  }

  private cached(project: Project): Row {
    const data: unknown = queryClient.getQueryData(optionsFor[this.surface](project).queryKey);
    if (Array.isArray(data) && data.length === 0) return { by: project, v: VERSIONS };
    const row = (Array.isArray(data) ? data[0] : data) as Partial<Task & TaskRun> | undefined;
    const [by = "", v] = (row?.title ?? row?.outcome_kind ?? "").split(":");
    return v ? { by, v: Number(v) } : UNLOADED;
  }

  private readState(project: Project) {
    const state = queryClient.getQueryState(optionsFor[this.surface](project).queryKey);
    if (state?.fetchStatus !== "fetching") return "idle";
    return this.pending[project]?.answer ? "served" : "asked";
  }

  private async settle() {
    for (let turn = 0; turn < 20; turn++) await Promise.resolve();
  }
}
