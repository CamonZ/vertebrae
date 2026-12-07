import { testProjectScope } from "../test/test-utils";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { renderHook, act, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { selectProjectScope, resetProjectScopedStores } from "../stores/projectScopedStores";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { queryClient, queryKeys, upsertTaskInQueryCache } from "../query";

const mockListTasks = vi.fn();

vi.mock("../bindings", () => ({
  commands: {
    listTasks: (...args: unknown[]) => mockListTasks(...args),
  },
}));

import { useTasks } from "./useTasks";
import type { Task, TaskFilterOptions } from "../bindings";
import { createMockTask, createMockTaskRun } from "../test/test-utils";

const wrapper = ({ children }: { children: ReactNode }) =>
  createElement(QueryClientProvider, { client: queryClient }, children);

describe("useTasks", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("keeps only matching rows mounted while a filter request is pending and preserves live changes", async () => {
    queryClient.clear();
    resetProjectScopedStores();
    const keep = createMockTask({ id: "keep-placeholder", title: "Keep this" });
    const other = createMockTask({ id: "other-placeholder", title: "Other" });
    let finish!: (value: { status: "ok"; data: Task[] }) => void;
    mockListTasks
      .mockResolvedValueOnce({ status: "ok", data: [keep, other] })
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            finish = resolve;
          })
      );
    const filter = {
      step_names: null,
      levels: null,
      tags: null,
      root_only: null,
      children_of: null,
      search: null,
      workflow_id: null,
      step_id: null,
    };
    const { result, rerender } = renderHook(
      ({ search }) => useTasks({ ...filter, search }),
      { wrapper, initialProps: { search: null as string | null } }
    );
    await waitFor(() => expect(result.current.tasks).toHaveLength(2));
    rerender({ search: "Keep" });
    expect(result.current.tasks).toEqual([keep]);
    expect(result.current.tasks[0]).toBe(keep);
    expect(result.current.isLoading).toBe(false);
    const live = {
      ...keep,
      title: "Keep live update",
      updated_at: "2099-01-01T00:00:00Z",
    };
    act(() => upsertTaskInQueryCache(live));
    expect(
      queryClient.getQueryData(
        queryKeys.tasks.list(getSelectedProjectScope(), {
          ...filter,
          search: "Keep",
        })
      )
    ).toBeUndefined();
    expect(result.current.tasks).toHaveLength(1);
    await act(async () => finish({ status: "ok", data: [keep] }));
    await waitFor(() =>
      expect(result.current.tasks[0].title).toBe("Keep live update")
    );
  });

  it("does not retain placeholder rows when the project scope changes", async () => {
    queryClient.clear();
    resetProjectScopedStores();
    let finish!: (value: { status: "ok"; data: Task[] }) => void;
    mockListTasks
      .mockResolvedValueOnce({
        status: "ok",
        data: [createMockTask({ id: "old-scope-placeholder" })],
      })
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            finish = resolve;
          })
      );
    const { result } = renderHook(() => useTasks(), { wrapper });
    await waitFor(() => expect(result.current.tasks).toHaveLength(1));
    act(() => selectProjectScope({ same_connection: true, scope: { connection_id: "test-connection", project_id: "project-b" } }));
    expect(result.current.tasks).toEqual([]);
    expect(result.current.isLoading).toBe(true);
    await act(async () => finish({ status: "ok", data: [] }));
  });

  it("shares one request for null and all-null unfiltered filters", async () => {
    queryClient.clear();
    resetProjectScopedStores();
    mockListTasks.mockResolvedValue({ status: "ok", data: [] });
    const emptyFilter: TaskFilterOptions = {
      step_names: null,
      levels: null,
      tags: null,
      root_only: null,
      children_of: null,
      search: null,
      workflow_id: null,
      step_id: null,
    };

    const first = renderHook(() => useTasks(emptyFilter), { wrapper });
    await waitFor(() => expect(first.result.current.isLoading).toBe(false));
    const second = renderHook(() => useTasks(), { wrapper });
    await waitFor(() => expect(second.result.current.isLoading).toBe(false));

    expect(mockListTasks).toHaveBeenCalledTimes(1);
    expect(mockListTasks).toHaveBeenCalledWith(null, testProjectScope);
  });

  it("returns tasks from the query cache", async () => {
    const task1 = createMockTask({ id: "t-1", title: "Query Task" });
    mockListTasks.mockResolvedValue({ status: "ok", data: [task1] });

    const { result } = renderHook(() => useTasks(), { wrapper });

    await waitFor(() => {
      expect(result.current.isLoading).toBe(false);
    });

    expect(result.current.tasks).toHaveLength(1);
    expect(result.current.tasks[0].id).toBe("t-1");
    expect(result.current.tasks[0].title).toBe("Query Task");
  });

  it("hydrates an active run from the bulk task response without fetching history", async () => {
    const activeRun = createMockTaskRun({
      id: "run-active",
      task_id: "t-active",
      status: "executing",
    });
    const task = createMockTask({
      id: "t-active",
      run_controls: {
        runnable: false,
        stoppable: true,
        disabled_reason_code: "active_run",
        disabled_reason: "A TaskRun is already active",
        active_run: activeRun,
      },
    });
    mockListTasks.mockResolvedValue({ status: "ok", data: [task] });

    const { result } = renderHook(() => useTasks(), { wrapper });

    await waitFor(() => expect(result.current.tasks).toHaveLength(1));
    expect(
      queryClient.getQueryData(
        queryKeys.taskRuns.byTask(getSelectedProjectScope(), "t-active")
      )
    ).toEqual([activeRun]);
  });

  it("reflects query cache mutations (e.g. from WebSocket upserts)", async () => {
    const task1 = createMockTask({ id: "t-1", title: "Original" });
    mockListTasks.mockResolvedValue({ status: "ok", data: [task1] });

    const { result } = renderHook(() => useTasks(), { wrapper });

    await waitFor(() => {
      expect(result.current.tasks).toHaveLength(1);
    });

    const newTask = createMockTask({ id: "t-2", title: "WebSocket Task" });
    act(() => {
      upsertTaskInQueryCache(newTask);
    });

    await waitFor(() => {
      expect(result.current.tasks).toHaveLength(2);
    });
    expect(result.current.tasks.map((t: Task) => t.id)).toContain("t-2");
    expect(result.current.tasks.find((t: Task) => t.id === "t-2")?.title).toBe(
      "WebSocket Task"
    );
  });

  it("preserves tasks upserted during fetch flight", async () => {
    // The fetch will return [t-1], but during the fetch, t-2 is upserted
    const task1 = createMockTask({ id: "t-1", title: "Fetched" });

    mockListTasks.mockImplementation(async () => {
      // Simulate a WebSocket upsert arriving during the fetch
      const wsTask = createMockTask({ id: "t-2", title: "During Flight" });
      upsertTaskInQueryCache(wsTask);
      return { status: "ok", data: [task1] };
    });

    const { result } = renderHook(() => useTasks(), { wrapper });

    await waitFor(() => {
      expect(result.current.isLoading).toBe(false);
    });

    // Both the fetched task and the in-flight WebSocket task should be present
    const ids = result.current.tasks.map((t: Task) => t.id);
    expect(ids).toContain("t-1");
    expect(ids).toContain("t-2");
  });

  it("preserves existing task updates that arrive during fetch flight", async () => {
    const serverTask = createMockTask({
      id: "t-1",
      title: "Server stale",
      updated_at: "2026-06-11T10:00:00Z",
    });
    const websocketTask = {
      ...serverTask,
      title: "WebSocket fresh",
      updated_at: "2026-06-11T10:00:01Z",
    };
    mockListTasks.mockResolvedValueOnce({ status: "ok", data: [serverTask] });

    const { result } = renderHook(() => useTasks(), { wrapper });

    await waitFor(() => {
      expect(result.current.tasks[0]?.title).toBe("Server stale");
    });

    mockListTasks.mockImplementationOnce(async () => {
      upsertTaskInQueryCache(websocketTask);
      return { status: "ok", data: [serverTask] };
    });

    act(() => {
      result.current.refetch();
    });

    await waitFor(() => {
      expect(result.current.tasks[0]?.title).toBe("WebSocket fresh");
    });
    expect(mockListTasks).toHaveBeenCalledTimes(2);
  });

  it("preserves same-id detail upserts that arrive during the first list fetch", async () => {
    const serverTask = createMockTask({
      id: "t-1",
      title: "Server stale",
      updated_at: "2026-06-11T10:00:00Z",
    });
    const websocketTask = {
      ...serverTask,
      title: "WebSocket first fetch",
      updated_at: "2026-06-11T10:00:01Z",
    };
    mockListTasks.mockImplementationOnce(async () => {
      upsertTaskInQueryCache(websocketTask);
      return { status: "ok", data: [serverTask] };
    });

    const { result } = renderHook(() => useTasks(), { wrapper });

    await waitFor(() => {
      expect(result.current.tasks[0]?.title).toBe("WebSocket first fetch");
    });
  });

  it("ignores stale fetch results after project-scoped stores reset", async () => {
    let resolveFetch!: (value: { status: "ok"; data: Task[] }) => void;
    mockListTasks.mockResolvedValueOnce(
      new Promise((resolve) => {
        resolveFetch = resolve;
      })
    );
    mockListTasks.mockResolvedValueOnce({ status: "ok", data: [] });

    const { result } = renderHook(() => useTasks(), { wrapper });

    await waitFor(() => {
      expect(mockListTasks).toHaveBeenCalledTimes(1);
    });

    act(() => {
      resetProjectScopedStores();
    });

    const staleTask = createMockTask({
      id: "old-project-task",
      title: "Old Project Task",
    });
    await act(async () => {
      resolveFetch({ status: "ok", data: [staleTask] });
    });

    await waitFor(() => {
      expect(result.current.isLoading).toBe(false);
    });

    expect(result.current.tasks).toEqual([]);
  });

  it("ignores stale fetch errors after project-scoped stores reset", async () => {
    let resolveFetch!: (value: {
      status: "error";
      error: { message: string };
    }) => void;
    mockListTasks.mockResolvedValueOnce(
      new Promise((resolve) => {
        resolveFetch = resolve;
      })
    );
    mockListTasks.mockResolvedValueOnce({ status: "ok", data: [] });

    const { result } = renderHook(() => useTasks(), { wrapper });

    await waitFor(() => {
      expect(mockListTasks).toHaveBeenCalledTimes(1);
    });

    act(() => {
      resetProjectScopedStores();
    });

    await act(async () => {
      resolveFetch({
        status: "error",
        error: { message: "old project error" },
      });
    });

    await waitFor(() => {
      expect(result.current.isLoading).toBe(false);
    });

    expect(result.current.error).toBeNull();
  });

  it("passes filter options to the listTasks command", async () => {
    mockListTasks.mockResolvedValue({ status: "ok", data: [] });

    const filter: TaskFilterOptions = {
      step_names: null,
      levels: ["epic"],
      tags: null,
      root_only: null,
      children_of: null,
      search: null,
      workflow_id: null,
      step_id: null,
    };

    renderHook(() => useTasks(filter), { wrapper });

    await waitFor(() => {
      expect(mockListTasks).toHaveBeenCalledWith(filter, testProjectScope);
    });
  });

  it("sets error state on fetch failure without returning stale store data", async () => {
    mockListTasks.mockResolvedValue({
      status: "error",
      error: { message: "Network error" },
    });

    const { result } = renderHook(() => useTasks(), { wrapper });

    await waitFor(() => {
      expect(result.current.error).toBe("Network error");
    });

    expect(result.current.tasks).toEqual([]);
  });

  it("drops pre-existing query tasks that are absent from a fresh project fetch", async () => {
    const preExisting = createMockTask({ id: "t-pre", title: "Pre-existing" });
    upsertTaskInQueryCache(preExisting);
    await queryClient.invalidateQueries({
      queryKey: queryKeys.tasks.lists(getSelectedProjectScope()),
    });

    const fresh = createMockTask({ id: "t-fresh", title: "Fresh" });
    mockListTasks.mockResolvedValue({ status: "ok", data: [fresh] });

    const { result } = renderHook(() => useTasks(), { wrapper });

    await waitFor(() => {
      expect(result.current.isLoading).toBe(false);
    });

    const ids = result.current.tasks.map((t: Task) => t.id);
    expect(ids).toContain("t-fresh");
    expect(ids).not.toContain("t-pre");
    expect(result.current.tasks).toHaveLength(1);
  });
});
