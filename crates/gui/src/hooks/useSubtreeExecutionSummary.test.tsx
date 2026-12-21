import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { renderHook, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import {
  invalidateSubtreeExecutionSummaries,
  queryClient,
  queryKeys,
} from "../query";
import { useSubtreeExecutionSummary } from "./useSubtreeExecutionSummary";

const mocks = vi.hoisted(() => ({
  getTaskSubtreeExecutionSummary: vi.fn(),
  getTaskExecutions: vi.fn(),
}));

vi.mock("../bindings", () => ({
  commands: {
    getTaskSubtreeExecutionSummary: (...args: unknown[]) =>
      mocks.getTaskSubtreeExecutionSummary(...args) as Promise<unknown>,
    getTaskExecutions: (...args: unknown[]) =>
      mocks.getTaskExecutions(...args) as Promise<unknown>,
  },
}));

const wrapper = ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
);

describe("useSubtreeExecutionSummary", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resetProjectScopedStores();
  });

  afterEach(() => {
    queryClient.clear();
  });

  it("fetches one bounded summary without per-task execution fan-out and refreshes on invalidation", async () => {
    mocks.getTaskSubtreeExecutionSummary
      .mockResolvedValueOnce({
        status: "ok",
        data: {
          total_runs: 2,
          total_executions: 7,
          latest_run: { task_id: "child-1", task_run_id: "run-2" },
        },
      })
      .mockResolvedValueOnce({
        status: "ok",
        data: {
          total_runs: 3,
          total_executions: 9,
          latest_run: { task_id: "child-2", task_run_id: "run-3" },
        },
      });

    const { result } = renderHook(() => useSubtreeExecutionSummary("epic-1"), {
      wrapper,
    });

    await waitFor(() => {
      expect(result.current.summary).toEqual({
        total_runs: 2,
        total_executions: 7,
        latest_run: { task_id: "child-1", task_run_id: "run-2" },
      });
    });

    expect(mocks.getTaskSubtreeExecutionSummary).toHaveBeenCalledTimes(1);
    expect(mocks.getTaskExecutions).not.toHaveBeenCalled();

    invalidateSubtreeExecutionSummaries(getSelectedProjectScope());

    await waitFor(() => {
      expect(result.current.summary?.total_runs).toBe(3);
      expect(result.current.summary?.total_executions).toBe(9);
    });
    expect(mocks.getTaskSubtreeExecutionSummary).toHaveBeenCalledTimes(2);
  });

  it("handles null rootTaskId and surfaces command errors without throwing", async () => {
    const nullHook = renderHook(() => useSubtreeExecutionSummary(null), {
      wrapper,
    });
    expect(nullHook.result.current.summary).toBeNull();
    expect(mocks.getTaskSubtreeExecutionSummary).not.toHaveBeenCalled();

    mocks.getTaskSubtreeExecutionSummary.mockResolvedValueOnce({
      status: "error",
      error: { message: "Summary failed" },
    });

    const errHook = renderHook(() => useSubtreeExecutionSummary("epic-err"), {
      wrapper,
    });

    await waitFor(() => {
      expect(errHook.result.current.error).toBe("Summary failed");
    });
    expect(errHook.result.current.summary).toBeNull();
    expect(
      queryClient.getQueryData(
        queryKeys.executions.subtreeSummary(getSelectedProjectScope(), "epic-err")
      )
    ).toBeUndefined();
  });
});
