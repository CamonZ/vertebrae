import { QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Task, TaskFilterOptions } from "../bindings";
import { queryClient, queryKeys, upsertTaskInQueryCache } from "../query";
import { resetProjectScopedStores, selectProjectScope } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { createMockTask, createMockTaskRun, testProjectScope } from "../test/test-utils";
import { useTasks } from "./useTasks";

const mockListTasks = vi.hoisted(() => vi.fn());
vi.mock("../bindings", () => ({ commands: { listTasks: mockListTasks } }));

const wrapper = ({ children }: { children: ReactNode }) =>
  createElement(QueryClientProvider, { client: queryClient }, children);

const EMPTY: TaskFilterOptions = {
  step_names: null, levels: null, tags: null, root_only: null, children_of: null, search: null, workflow_id: null, step_id: null,
};

describe("useTasks", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    queryClient.clear();
    resetProjectScopedStores();
  });

  it("keeps matching placeholder rows during filter transitions, preserves live updates, and clears on scope switch", async () => {
    const [keep, other] = [createMockTask({ id: "keep", title: "Keep this" }), createMockTask({ id: "other", title: "Other" })];
    let finishFilter!: (v: { status: "ok"; data: Task[] }) => void;
    let finishScope!: (v: { status: "ok"; data: Task[] }) => void;
    mockListTasks
      .mockResolvedValueOnce({ status: "ok", data: [keep, other] })
      .mockImplementationOnce(() => new Promise((r) => { finishFilter = r; }))
      .mockImplementationOnce(() => new Promise((r) => { finishScope = r; }));

    const { result, rerender } = renderHook(({ search }: { search: string | null }) => useTasks({ ...EMPTY, search }), { wrapper, initialProps: { search: null as string | null } });
    await waitFor(() => { expect(result.current.tasks).toHaveLength(2); });

    rerender({ search: "Keep" });
    expect(result.current.tasks).toEqual([keep]);
    expect(result.current.isLoading).toBe(false);

    act(() => { upsertTaskInQueryCache({ ...keep, title: "Keep live", updated_at: "2099-01-01T00:00:00Z" }); });
    expect(queryClient.getQueryData(queryKeys.tasks.list(getSelectedProjectScope(), { ...EMPTY, search: "Keep" }))).toBeUndefined();
    act(() => { finishFilter({ status: "ok", data: [keep] }); });
    await waitFor(() => { expect(result.current.tasks.at(0)?.title).toBe("Keep live"); });

    act(() => { selectProjectScope({ same_connection: true, scope: { connection_id: "test-connection", project_id: "project-b" } }); });
    expect(result.current.tasks).toEqual([]);
    expect(result.current.isLoading).toBe(true);
    act(() => { finishScope({ status: "ok", data: [] }); });
  });

  it("deduplicates unfiltered queries, passes explicit filters, hydrates active runs, and merges in-flight upserts", async () => {
    const activeRun = createMockTaskRun({ id: "run-active", task_id: "t-1", status: "executing" });
    const stale = createMockTask({
      id: "t-1", title: "Server stale", updated_at: "2026-06-11T10:00:00Z",
      run_controls: { runnable: false, stoppable: true, disabled_reason_code: "active_run", disabled_reason: "Active", active_run: activeRun },
    });
    const fresh = { ...stale, title: "WS fresh", updated_at: "2026-06-11T10:00:01Z" };
    const wsNew = createMockTask({ id: "t-2", title: "During Flight" });

    upsertTaskInQueryCache(createMockTask({ id: "t-pre", title: "Pre" }));
    await queryClient.invalidateQueries({ queryKey: queryKeys.tasks.lists(getSelectedProjectScope()) });
    mockListTasks.mockImplementationOnce(() => {
      upsertTaskInQueryCache(fresh);
      upsertTaskInQueryCache(wsNew);
      return Promise.resolve({ status: "ok", data: [stale] });
    });

    const first = renderHook(() => useTasks(EMPTY), { wrapper });
    await waitFor(() => { expect(first.result.current.isLoading).toBe(false); });
    const second = renderHook(() => useTasks(), { wrapper });
    await waitFor(() => { expect(second.result.current.isLoading).toBe(false); });
    expect(mockListTasks).toHaveBeenCalledTimes(1);
    expect(mockListTasks).toHaveBeenCalledWith(null, testProjectScope);
    expect(first.result.current.tasks.map((t) => [t.id, t.title])).toEqual([["t-1", "WS fresh"], ["t-2", "During Flight"]]);
    expect(queryClient.getQueryData(queryKeys.taskRuns.byTask(getSelectedProjectScope(), "t-1"))).toEqual([activeRun]);

    const epicFilter: TaskFilterOptions = { ...EMPTY, levels: ["epic"] };
    mockListTasks.mockResolvedValueOnce({ status: "ok", data: [] });
    renderHook(() => useTasks(epicFilter), { wrapper });
    await waitFor(() => { expect(mockListTasks).toHaveBeenCalledWith(epicFilter, testProjectScope); });
  });

  it.each(["ok", "error"] as const)("ignores stale %s fetch after project reset and surfaces real errors", async (outcome) => {
    let resolveFetch!: (v: unknown) => void;
    mockListTasks.mockReturnValueOnce(new Promise((r) => { resolveFetch = r; })).mockResolvedValueOnce({ status: "ok", data: [] });
    const { result, unmount } = renderHook(() => useTasks(), { wrapper });
    await waitFor(() => { expect(mockListTasks).toHaveBeenCalledTimes(1); });
    act(() => { resetProjectScopedStores(); });
    act(() => {
      resolveFetch(outcome === "ok" ? { status: "ok", data: [createMockTask({ id: "old" })] } : { status: "error", error: { message: "old" } });
    });
    await waitFor(() => { expect(result.current.isLoading).toBe(false); });
    expect(result.current.tasks).toEqual([]);
    expect(result.current.error).toBeNull();
    unmount();

    queryClient.clear();
    mockListTasks.mockResolvedValueOnce({ status: "error", error: { message: "Network error" } });
    const err = renderHook(() => useTasks(), { wrapper });
    await waitFor(() => { expect(err.result.current.error).toBe("Network error"); });
    expect(err.result.current.tasks).toEqual([]);
  });
});
