import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Task, TaskRun, TaskRunHistoryCursor, TaskRunHistoryPage } from "../bindings";
import {
  hydrateActiveTaskRunsFromTasks,
  queryClient,
  queryKeys,
  reconcileTaskRunHistory,
  upsertTaskRunInHistoryCache,
} from "../query";
import { removeTaskFromQueryCache } from "../query/serverCache";
import { selectProjectScope } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { createMockTask, createMockTaskRun } from "../test/test-utils";
import { HISTORY_SEARCH_DEBOUNCE_MS, isCompletedRun, runMatchesQuery, useHistoryRuns } from "./useHistoryRuns";

const mocks = vi.hoisted(() => ({
  tasks: [] as Task[],
  server: { runs: [] as TaskRun[], tasks: new Map<string, Task>() },
  getTaskRunHistory: vi.fn(),
  getTaskRuns: vi.fn(),
  listTasks: vi.fn(),
}));

vi.mock("./useTasks", () => ({ useTasks: () => ({ tasks: mocks.tasks }) }));
vi.mock("../bindings", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../bindings")>();
  return { ...actual, commands: { ...actual.commands, listTasks: mocks.listTasks, getTaskRuns: mocks.getTaskRuns, getTaskRunHistory: mocks.getTaskRunHistory } };
});

const finished = (r: TaskRun) => r.status === "completed" || r.status === "stopped";
const at = (minute: number) => new Date(Date.UTC(2026, 10, 15, 6, minute)).toISOString();

function serveHistory(includeCompleted: boolean, search: string | null, after: TaskRunHistoryCursor | null, limit: number | null): { status: "ok"; data: TaskRunHistoryPage } {
  const q = (search ?? "").trim().toLowerCase();
  const matching = mocks.server.runs.flatMap((run) => {
    const task = mocks.server.tasks.get(run.task_id);
    if (!task?.workflow_id || task.archived) return [];
    if (q && !run.id.startsWith(q) && !task.id.startsWith(q) && !task.title.toLowerCase().includes(q)) return [];
    return [{ run, task }];
  });
  const hidden = includeCompleted ? 0 : matching.filter(({ run, task }) => !task.completed_at && finished(run)).length;
  const visible = matching
    .filter(({ run, task }) => includeCompleted || (!task.completed_at && !finished(run)))
    .sort((a, b) => (b.run.updated_at ?? "").localeCompare(a.run.updated_at ?? "") || b.run.id.localeCompare(a.run.id))
    .filter(({ run }) => !after || (run.updated_at ?? "") < after.updated_at || (run.updated_at === after.updated_at && run.id < after.id));
  const size = limit ?? 50;
  return {
    status: "ok",
    data: {
      entries: visible.slice(0, size).map(({ run, task }) => ({
        task_run: run,
        task: { id: task.id, title: task.title, level: task.level, parent_id: task.parent_id ?? null, workflow_id: task.workflow_id ?? null, workflow_name: task.workflow_name ?? null, completed_at: task.completed_at ?? null },
      })),
      has_more: visible.length > size,
      hidden_completed_count: hidden,
    },
  };
}

const serverTask = (overrides: Partial<Task>) => {
  const t = createMockTask({ workflow_id: "wf", workflow_name: "Delivery", ...overrides });
  mocks.server.tasks.set(t.id, t);
  return t;
};
const serverRun = (task_id: string, id: string, minute: number, status: TaskRun["status"] = "executing") => {
  const r = createMockTaskRun({ id, task_id, status, updated_at: at(minute) });
  mocks.server.runs.push(r);
  return r;
};
const historyCalls = (): unknown[][] => mocks.getTaskRunHistory.mock.calls.map((a) => (a as unknown[]).slice(0, 4));
const firstRun = () => { const r = mocks.server.runs.at(0); if (!r) throw new Error("Missing run"); return r; };
const renderHistory = (props: { showCompleted?: boolean; searchQuery?: string; enabled?: boolean } = {}) =>
  renderHook((p: typeof props) => useHistoryRuns({ enabled: p.enabled ?? true, showCompleted: p.showCompleted ?? false, searchQuery: p.searchQuery ?? "" }), { initialProps: props });

async function settled(result: { current: ReturnType<typeof useHistoryRuns> }) {
  await waitFor(() => { expect(historyCalls().length).toBeGreaterThan(0); expect(result.current.rows.length).toBeGreaterThan(0); });
}

describe("useHistoryRuns", () => {
  beforeEach(() => {
    queryClient.clear();
    mocks.server = { runs: [], tasks: new Map() };
    mocks.getTaskRunHistory.mockReset().mockImplementation(serveHistory);
    mocks.getTaskRuns.mockReset();
    mocks.listTasks.mockReset();
    const parser = serverTask({ id: "task-a", title: "Build parser" });
    const done = serverTask({ id: "task-c", title: "Done", completed_at: "2026-01-01T00:00:00Z" });
    serverRun(parser.id, "run-active", 5);
    serverRun(parser.id, "run-failed", 4, "failed");
    serverRun(parser.id, "run-done", 3, "completed");
    serverRun(done.id, "run-c", 2, "failed");
    mocks.tasks = [...mocks.server.tasks.values()];
  });

  afterEach(() => { vi.useRealTimers(); });

  it("fetches one page, reuses cache across remounts, toggles completed, and retries errors with active fallback", async () => {
    expect(renderHistory({ enabled: false, showCompleted: true }).result.current.rows).toEqual([]);
    expect(historyCalls()).toHaveLength(0);

    hydrateActiveTaskRunsFromTasks([{ run_controls: { active_run: firstRun() } as NonNullable<Task["run_controls"]> }], getSelectedProjectScope());
    const first = renderHistory();
    await settled(first.result);
    expect(first.result.current.rows.map((r) => r.id)).toEqual(["run-active", "run-failed"]);
    expect(first.result.current.rows.at(0)?.label).toBe("Delivery run");
    expect(first.result.current.hiddenCompletedCount).toBe(1);
    first.unmount();

    const second = renderHistory();
    expect(second.result.current.rows.map((r) => r.id)).toEqual(["run-active", "run-failed"]);
    expect(historyCalls()).toHaveLength(1);
    second.rerender({ showCompleted: true });
    await waitFor(() => { expect(second.result.current.rows.map((r) => r.id)).toEqual(["run-active", "run-failed", "run-done", "run-c"]); });
    second.unmount();

    queryClient.clear();
    const active = { ...firstRun(), status: "waiting" as const };
    mocks.tasks = mocks.tasks.map((t) => (t.id === active.task_id ? { ...t, run_controls: { active_run: active } as NonNullable<Task["run_controls"]> } : t));
    mocks.getTaskRunHistory.mockResolvedValueOnce({ status: "error", error: { message: "rejected" } });
    const third = renderHistory();
    await waitFor(() => { expect(third.result.current.isError).toBe(true); });
    expect(third.result.current.rows.map((r) => r.id)).toEqual([active.id]);
    act(() => { third.result.current.retry(); });
    await waitFor(() => { expect(third.result.current.rows).toHaveLength(2); });
    expect(third.result.current.isError).toBe(false);
  });

  it("paginates from fetch-time cursor and merges open active runs beyond page 1 without regressing terminal history", async () => {
    for (let i = 0; i < 60; i += 1) serverRun("task-a", `older-${String(i).padStart(2, "0")}`, 0, "failed");
    const { result, unmount } = renderHistory();
    await waitFor(() => { expect(result.current.rows).toHaveLength(50); });
    const last = result.current.rows.at(-1)?.run;
    if (!last) throw new Error("Missing last row");
    act(() => { upsertTaskRunInHistoryCache({ ...last, updated_at: at(30), actual_daemon_id: "daemon-a" }, getSelectedProjectScope()); });
    act(() => { result.current.loadMore(); });
    await waitFor(() => { expect(result.current.rows).toHaveLength(62); });
    expect(historyCalls().at(1)?.at(2)).toEqual({ updated_at: last.updated_at, id: last.id });
    expect(result.current.hasMore).toBe(false);
    unmount();

    queryClient.clear();
    const active = firstRun();
    mocks.tasks = mocks.tasks.map((t) => (t.id === active.task_id ? { ...t, level: "epic", run_controls: { active_run: active } as NonNullable<Task["run_controls"]> } : t));
    for (let i = 0; i < 60; i += 1) serverRun("task-a", `newer-${String(i)}`, 20, "failed");
    const merged = renderHistory();
    await waitFor(() => { expect(merged.result.current.rows).toHaveLength(51); });
    expect(merged.result.current.rows.map((r) => r.id)).toContain(active.id);
    merged.rerender({ showCompleted: true });
    await waitFor(() => { expect(merged.result.current.rows.length).toBeGreaterThan(0); });
    act(() => { upsertTaskRunInHistoryCache({ ...active, status: "completed", updated_at: at(40), actual_daemon_id: "daemon-a" }, getSelectedProjectScope()); });
    await waitFor(() => { expect(merged.result.current.rows.find((r) => r.id === active.id)?.run.status).toBe("completed"); });
  });

  it("applies realtime upserts, deduplicates hidden counts, reconciles unknown/missed runs, debounces search, and resets on scope switch", async () => {
    const { result, rerender } = renderHistory();
    await settled(result);
    const scope = getSelectedProjectScope();
    queryClient.setQueryData(queryKeys.tasks.list(scope, null), mocks.tasks);

    act(() => { upsertTaskRunInHistoryCache(createMockTaskRun({ id: "run-new", task_id: "task-a", updated_at: at(9), actual_daemon_id: "daemon-a" }), scope); });
    await waitFor(() => { expect(result.current.rows.map((r) => r.id)).toContain("run-new"); });

    const doneRun = { ...firstRun(), status: "completed" as const, updated_at: at(10) };
    act(() => { upsertTaskRunInHistoryCache(doneRun, scope); });
    await waitFor(() => { expect(result.current.hiddenCompletedCount).toBe(2); });

    const key = queryKeys.taskRunHistory.list(scope, false, "");
    const before = queryClient.getQueryData(key);
    act(() => {
      upsertTaskRunInHistoryCache(doneRun, scope);
      const stale = mocks.server.runs.at(1);
      if (stale) upsertTaskRunInHistoryCache({ ...stale, status: "executing", updated_at: at(0) }, scope);
    });
    expect(queryClient.getQueryData(key)).toBe(before);

    const stranger = serverTask({ id: "task-new", title: "Brand new" });
    act(() => { upsertTaskRunInHistoryCache(serverRun(stranger.id, "run-stranger", 20), scope); });
    await waitFor(() => { expect(result.current.rows.map((r) => r.id)).toContain("run-stranger"); });

    serverRun("task-a", "run-missed", 30, "failed");
    act(() => { reconcileTaskRunHistory(scope); });
    await waitFor(() => { expect(result.current.rows.map((r) => r.id)).toContain("run-missed"); });

    vi.useFakeTimers();
    rerender({ searchQuery: "RUN-FAI" });
    expect(result.current.rows.map((r) => r.id)).toEqual(["run-failed"]);
    act(() => { vi.advanceTimersByTime(HISTORY_SEARCH_DEBOUNCE_MS); });
    vi.useRealTimers();
    await waitFor(() => { expect(historyCalls().at(-1)).toEqual([false, "run-fai", null, 50]); });

    rerender({ searchQuery: "" });
    mocks.tasks = mocks.tasks.map((t) => (t.id === "task-a" ? { ...t, archived: true } : t));
    rerender({});
    expect(result.current.rows.some((r) => r.run.task_id === "task-a")).toBe(false);
    act(() => { removeTaskFromQueryCache("task-new", scope); });
    await waitFor(() => { expect(result.current.rows).toEqual([]); });

    act(() => { selectProjectScope({ same_connection: true, scope: { connection_id: "test-connection", project_id: "project-b" } }); });
    expect(result.current.rows).toEqual([]);
  });

  it.each(["waiting", "stopping", "failed", "completed", "stopped"] as const)(
    "asks once for the owner of a run that goes from queued to %s", async (status) => {
      const queued = serverRun("task-a", "run-queued", 6, "queued");
      const { result } = renderHistory({ showCompleted: true });
      await settled(result);
      const owner = () => result.current.rows.find((row) => row.id === queued.id)?.run.actual_location_id;
      const moved = { ...queued, status, updated_at: at(8) };
      mocks.server.runs = mocks.server.runs.map((run) =>
        run.id === queued.id ? { ...moved, actual_location_id: "location-a" } : run);

      act(() => { upsertTaskRunInHistoryCache(moved, { connection_id: "other-account", project_id: "other" }); });
      expect(owner()).toBeUndefined();
      act(() => { for (let copy = 0; copy < 3; copy += 1) upsertTaskRunInHistoryCache(moved, getSelectedProjectScope()); });
      await waitFor(() => { expect(owner()).toBe("location-a"); });
      act(() => { upsertTaskRunInHistoryCache(moved, getSelectedProjectScope()); });

      expect(owner()).toBe("location-a");
      expect(historyCalls()).toHaveLength(2);
    });

  it("classifies completed runs and matches title, task id, and run id", () => {
    expect(isCompletedRun({ status: "completed" })).toBe(true);
    expect(isCompletedRun({ status: "stopped" })).toBe(true);
    expect(isCompletedRun({ status: "failed" })).toBe(false);
    const run = { id: "abc12345-run", task_id: "def67890-task" };
    expect(runMatchesQuery(run, { title: "Fix parser" }, "parser")).toBe(true);
    expect(runMatchesQuery(run, { title: "Fix" }, "def678")).toBe(true);
    expect(runMatchesQuery(run, { title: "Fix" }, "abc1")).toBe(true);
    expect(runMatchesQuery(run, { title: "Fix" }, "zzz")).toBe(false);
  });
});
