import { QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Workflow } from "../bindings";
import { queryClient, queryKeys, removeWorkflowFromQueryCache, upsertWorkflowInQueryCache } from "../query";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { createMockWorkflow } from "../test/test-utils";
import { useWorkflows } from "./useWorkflows";

const mockListWorkflows = vi.hoisted(() => vi.fn());
vi.mock("../bindings", () => ({ commands: { listWorkflows: mockListWorkflows } }));

const wrapper = ({ children }: { children: ReactNode }) =>
  createElement(QueryClientProvider, { client: queryClient }, children);

describe("useWorkflows", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    queryClient.clear();
    resetProjectScopedStores();
  });

  it("loads workflows, reflects cache upserts/removals, replaces stale data, and surfaces errors", async () => {
    queryClient.setQueryData(queryKeys.workflows.list(getSelectedProjectScope()), [createMockWorkflow({ id: "wf-stale" })]);
    await queryClient.invalidateQueries({ queryKey: queryKeys.workflows.list(getSelectedProjectScope()) });
    mockListWorkflows.mockResolvedValueOnce({ status: "ok", data: [createMockWorkflow({ id: "wf-1", name: "Alpha" })] });

    const { result, unmount } = renderHook(() => useWorkflows(), { wrapper });
    await waitFor(() => { expect(result.current.workflows.at(0)?.id).toBe("wf-1"); });

    act(() => { upsertWorkflowInQueryCache(createMockWorkflow({ id: "wf-2", name: "Beta" })); });
    await waitFor(() => { expect(result.current.workflows.map((w) => w.id)).toEqual(["wf-1", "wf-2"]); });

    act(() => { removeWorkflowFromQueryCache("wf-1"); });
    await waitFor(() => { expect(result.current.workflows.map((w) => w.id)).toEqual(["wf-2"]); });
    unmount();

    queryClient.clear();
    mockListWorkflows.mockResolvedValueOnce({ status: "error", error: { message: "Server error" } });
    const err = renderHook(() => useWorkflows(), { wrapper });
    await waitFor(() => { expect(err.result.current.error).toBe("Server error"); });
    expect(err.result.current.workflows).toEqual([]);
  });

  it.each(["create", "update", "delete"] as const)("preserves a live %s arriving during initial fetch", async (change) => {
    let resolveFetch!: (v: { status: "ok"; data: Workflow[] }) => void;
    mockListWorkflows.mockReturnValueOnce(new Promise((r) => { resolveFetch = r; }));
    const { result } = renderHook(() => useWorkflows(), { wrapper });
    await waitFor(() => { expect(mockListWorkflows).toHaveBeenCalledTimes(1); });

    const original = createMockWorkflow({ id: "wf-1", kanban_column: "Old" });
    const created = createMockWorkflow({ id: "wf-new", kanban_column: "New" });
    const updated = { ...original, kanban_column: null };
    act(() => {
      if (change === "create") upsertWorkflowInQueryCache(created);
      else if (change === "update") upsertWorkflowInQueryCache(updated);
      else removeWorkflowFromQueryCache("wf-1");
    });

    const fresh = change === "create" ? [original, created] : change === "update" ? [updated] : [];
    mockListWorkflows.mockResolvedValueOnce({ status: "ok", data: fresh });
    act(() => { resolveFetch({ status: "ok", data: [original] }); });
    await waitFor(() => { expect(queryClient.getQueryState(queryKeys.workflows.list(getSelectedProjectScope()))?.fetchStatus).toBe("idle"); });
    expect(result.current.workflows).toEqual(fresh);
  });

  it.each(["ok", "error"] as const)("ignores stale %s fetch after project reset", async (outcome) => {
    let resolveFetch!: (v: unknown) => void;
    mockListWorkflows.mockReturnValueOnce(new Promise((r) => { resolveFetch = r; })).mockResolvedValueOnce({ status: "ok", data: [] });
    const { result } = renderHook(() => useWorkflows(), { wrapper });
    await waitFor(() => { expect(mockListWorkflows).toHaveBeenCalledTimes(1); });
    act(() => { resetProjectScopedStores(); });
    act(() => { resolveFetch(outcome === "ok" ? { status: "ok", data: [createMockWorkflow({ id: "old" })] } : { status: "error", error: { message: "old" } }); });
    await waitFor(() => { expect(result.current.isLoading).toBe(false); });
    expect(result.current.workflows).toEqual([]);
    expect(result.current.error).toBeNull();
  });
});
