import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { StepExecutionChangedEvent, TaskRunTrace } from "../bindings";
import { queryClient, queryKeys } from "../query";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { useNotificationStore } from "../stores";
import { createMockStepExecution, testProjectScope } from "../test/test-utils";

const mockGetTaskExecutions = vi.fn<(...args: unknown[]) => Promise<unknown>>();
const stepExecutionChangedListen = vi.fn();
let handler: ((event: { payload: StepExecutionChangedEvent }) => void) | null = null;

vi.mock("../bindings", () => ({
  commands: { getTaskExecutions: (...args: unknown[]) => mockGetTaskExecutions(...args) },
  events: {
    stepExecutionChangedEvent: {
      listen: (cb: (event: { payload: StepExecutionChangedEvent }) => void) => {
        handler = cb;
        stepExecutionChangedListen(cb);
        return Promise.resolve(() => {});
      },
    },
  },
}));

import { useStepExecutionChangeListener } from "./useStepExecutionChangeListener";

function seed(runId = "run-1") {
  const scope = getSelectedProjectScope();
  queryClient.setQueryData(queryKeys.executions.byTask(scope, "task-1"), []);
  queryClient.setQueryData<TaskRunTrace>(queryKeys.executions.byRun(scope, runId), {
    root_task_run_id: runId, task_runs: [], step_executions: [], session_logs: [],
  });
  return scope;
}

async function mountAndEmit(overrides: Partial<StepExecutionChangedEvent>) {
  renderHook(() => { useStepExecutionChangeListener(); });
  await waitFor(() => { expect(stepExecutionChangedListen).toHaveBeenCalledTimes(1); });
  const cb = handler;
  if (!cb) throw new Error("stepExecutionChanged handler missing");
  act(() => {
    cb({
      payload: {
        scope: { ...testProjectScope }, execution_id: "exec-1", task_id: "task-1", task_run_id: "run-1",
        workflow_id: "workflow-1", step_name: "implement", status: "Running", change_type: "Created", execution: null, ...overrides,
      },
    });
  });
}

describe("useStepExecutionChangeListener", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.spyOn(console, "debug").mockImplementation(() => {});
    resetProjectScopedStores();
    useNotificationStore.getState().clearNotifications();
  });

  it("upserts direct payloads with task_run_id fallback and refetches sparse payloads", async () => {
    const scope = seed();
    const exec1 = createMockStepExecution({ id: "exec-1", task_id: "task-1", task_run_id: "run-1", status: "in_progress" });
    await mountAndEmit({ execution: exec1, task_run_id: "" });
    expect(queryClient.getQueryData(queryKeys.executions.byTask(scope, "task-1"))).toEqual([exec1]);
    expect(queryClient.getQueryData<TaskRunTrace>(queryKeys.executions.byRun(scope, "run-1"))?.step_executions).toEqual([exec1]);

    const exec2 = createMockStepExecution({ id: "exec-fetched", task_id: "task-1", task_run_id: "run-1", status: "in_progress" });
    mockGetTaskExecutions.mockResolvedValue({ status: "ok", data: [exec2] });
    const cb = handler;
    if (!cb) throw new Error("handler missing");
    act(() => {
      cb({
        payload: {
          scope: { ...testProjectScope }, execution_id: "exec-fetched", task_id: "task-1", task_run_id: "run-1",
          workflow_id: "workflow-1", step_name: "implement", status: "Running", change_type: "Created", execution: null,
        },
      });
    });
    await waitFor(() => {
      expect(mockGetTaskExecutions).toHaveBeenCalledWith("task-1", testProjectScope);
      expect(queryClient.getQueryData(queryKeys.executions.byTask(scope, "task-1"))).toEqual([exec1, exec2]);
      expect(queryClient.getQueryData<TaskRunTrace>(queryKeys.executions.byRun(scope, "run-1"))?.step_executions).toEqual([exec1, exec2]);
    });
  });

  it("finishes a sparse execution read in its original project after switching", async () => {
    const scope = seed("run-event");
    const execution = createMockStepExecution({ id: "exec-runless", task_id: "task-1", task_run_id: null, status: "in_progress" });
    let release: (() => void) | undefined;
    mockGetTaskExecutions.mockImplementation(() => new Promise((resolve) => { release = () => { resolve({ status: "ok", data: [execution] }); }; }));

    await mountAndEmit({ execution_id: "exec-runless", task_run_id: "run-event", change_type: "StatusChanged", execution: null });
    act(() => { resetProjectScopedStores(true, { ...testProjectScope, project_id: "second" }); });
    release?.();

    expect(stepExecutionChangedListen).toHaveBeenCalledTimes(1);
    await waitFor(() => { expect(queryClient.getQueryData(queryKeys.executions.byTask(scope, "task-1"))).toEqual([execution]); });
    expect(queryClient.getQueryData<TaskRunTrace>(queryKeys.executions.byRun(scope, "run-event"))?.step_executions).toEqual([]);
  });
});
