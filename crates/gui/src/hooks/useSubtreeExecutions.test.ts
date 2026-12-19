import { describe, it, expect, vi, beforeEach } from "vitest";
import { renderHook, act, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import type { StepExecution, Task } from "../bindings";
import { createMockTask } from "../test/test-utils";
import { sessionLogs } from "../query/sessionLogs";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { queryClient, queryKeys, upsertStepExecutionInQueryCache } from "../query";

const mockGetTaskExecutions = vi.fn<(taskId: string) => Promise<unknown>>();
vi.mock("../bindings", () => ({
  commands: {
    listTasks: vi.fn(() => Promise.resolve({ status: "ok", data: [] })),
    getTaskExecutions: (taskId: string) => mockGetTaskExecutions(taskId),
  },
}));

import { useSubtreeExecutions } from "./useSubtreeExecutions";

const wrapper = ({ children }: { children: ReactNode }) => createElement(QueryClientProvider, { client: queryClient }, children);
const exec = (o: Partial<StepExecution> = {}): StepExecution => ({
  id: `exec-${Math.random().toString(36).slice(2, 8)}`, task_id: "t", workflow_id: "wf", step_name: "step",
  started_at: "2026-01-01T00:00:00.000Z", completed_at: null, status: "completed", ...o,
});
const logEntry = (id: string, step_execution_id: string) => ({ id, step_execution_id, content: "{}", created_at: "2026-01-01T00:00:00.000Z" });

describe("useSubtreeExecutions", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resetProjectScopedStores();
    const tasks: Task[] = [
      createMockTask({ id: "epic", parent_id: null }),
      createMockTask({ id: "ticket-1", parent_id: "epic" }),
      createMockTask({ id: "ticket-2", parent_id: "epic" }),
      createMockTask({ id: "task-1", parent_id: "ticket-1" }),
      createMockTask({ id: "unrelated", parent_id: null }),
    ];
    queryClient.setQueryData(queryKeys.tasks.list(getSelectedProjectScope(), null), tasks);
  });

  it("fans out in parallel, merges rollups, ignores outside tasks/logs, and updates on upsert/log", async () => {
    let inFlight = 0;
    let maxConcurrent = 0;
    mockGetTaskExecutions.mockImplementation(async (taskId) => {
      maxConcurrent = Math.max(maxConcurrent, ++inFlight);
      await new Promise((r) => setTimeout(r, 10));
      inFlight--;
      return { status: "ok", data: [exec({ id: `${taskId}-e1`, task_id: taskId, task_run_id: `run-${taskId}`, cost_usd: 0.1, token_usage: { input_tokens: 50, output_tokens: 25 }, duration_ms: 1000 })] };
    });

    let renders = 0;
    const { result } = renderHook(() => { renders += 1; return useSubtreeExecutions("epic"); }, { wrapper });
    await waitFor(() => { expect(result.current.isLoading).toBe(false); });

    expect(maxConcurrent).toBe(4);
    expect(new Set(mockGetTaskExecutions.mock.calls.map(([id]) => id))).toEqual(new Set(["epic", "ticket-1", "ticket-2", "task-1"]));
    expect(result.current.executions).toHaveLength(4);
    expect(result.current.rollups).toEqual({ totalRuns: 4, totalAttempts: 4, totalCost: 0.4, totalTokens: 300, rawInputTokens: 200, cacheReadTokens: 0, outputTokens: 100, totalWallTimeMs: 4000 });
    expect([result.current.isInSubtree("unrelated"), result.current.isInSubtree("task-1")]).toEqual([false, true]);

    const settled = renders;
    act(() => {
      queryClient.setQueryData(queryKeys.executions.byTask(getSelectedProjectScope(), "unrelated"), [exec({ id: "stray", task_id: "unrelated", cost_usd: 99 })]);
      sessionLogs.appendLog("unrelated-execution", logEntry("l1", "unrelated-execution"));
    });
    expect(renders).toBe(settled);
    expect(result.current.executions).toHaveLength(4);

    act(() => {
      upsertStepExecutionInQueryCache(
        exec({ id: "new-exec", task_id: "task-1", task_run_id: "run-task-1", cost_usd: 1.0, token_usage: { input_tokens: 100, output_tokens: 200 }, duration_ms: 5000 }),
        { taskId: "task-1", taskRunId: "run-task-1", scope: getSelectedProjectScope() }
      );
    });
    await waitFor(() => { expect(result.current.rollups.totalAttempts).toBe(5); });
    expect(result.current.rollups).toMatchObject({ totalRuns: 4, totalTokens: 600, totalWallTimeMs: 9000 });
    expect(result.current.rollups.totalCost).toBeCloseTo(1.4, 10);

    const beforeLog = renders;
    act(() => { sessionLogs.appendLog("epic-e1", logEntry("l2", "epic-e1")); });
    await waitFor(() => { expect(renders).toBeGreaterThan(beforeLog); });
  });

  it("skips fetch for null root and surfaces the first fan-out error", async () => {
    const nullHook = renderHook(() => useSubtreeExecutions(null), { wrapper });
    await waitFor(() => { expect(nullHook.result.current.isLoading).toBe(false); });
    expect(mockGetTaskExecutions).not.toHaveBeenCalled();
    expect(nullHook.result.current.executions).toEqual([]);
    expect(nullHook.result.current.subtreeTaskIds).toEqual([]);

    mockGetTaskExecutions.mockImplementation((taskId) =>
      Promise.resolve(taskId === "ticket-1" ? { status: "error", error: { message: "boom" } } : { status: "ok", data: [] })
    );
    const errHook = renderHook(() => useSubtreeExecutions("epic"), { wrapper });
    await waitFor(() => { expect(errHook.result.current.isLoading).toBe(false); });
    expect(errHook.result.current.error).toBe("boom");
  });
});
