import { logsFor } from "../query/logFixtures";
import { testProjectScope } from "../test/test-utils";
import { QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor, act } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import type {
  SessionLog,
  SessionLogCreatedEvent,
  SessionLogUpdatedEvent,
  StepExecution,
  TaskRunTrace,
} from "../bindings";
import { queryClient, queryKeys, upsertStepExecutionInQueryCache } from "../query";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { sessionLogs } from "../query/sessionLogs";
import { parseSessionLogs } from "../types/conversation";
import { useRunTrace } from "./useRunTrace";
import { useSessionLogChangeListener } from "./useSessionLogChangeListener";

const { mockGetTaskRunTrace, mockGetExecutionLogs, listeners } = vi.hoisted(() => ({
  mockGetTaskRunTrace: vi.fn(),
  mockGetExecutionLogs: vi.fn(),
  listeners: {} as Record<
    "created" | "updated",
    (event: { payload: SessionLogCreatedEvent | SessionLogUpdatedEvent }) => void
  >,
}));

vi.mock("../bindings", () => ({
  commands: {
    getTaskRunTrace: mockGetTaskRunTrace,
    getExecutionLogs: mockGetExecutionLogs,
  },
  events: {
    sessionLogCreatedEvent: {
      listen: vi.fn((callback: typeof listeners.created) => {
        listeners.created = callback;
        return Promise.resolve(() => {});
      }),
    },
    sessionLogUpdatedEvent: {
      listen: vi.fn((callback: typeof listeners.created) => {
        listeners.updated = callback;
        return Promise.resolve(() => {});
      }),
    },
  },
}));

const wrapper = ({ children }: { children: ReactNode }) =>
  createElement(QueryClientProvider, { client: queryClient }, children);

function execution(overrides: Partial<StepExecution> = {}): StepExecution {
  return {
    id: "exec-1",
    task_id: "task-1",
    task_run_id: "run-1",
    workflow_id: "wf-1",
    step_name: "implement",
    started_at: "2026-01-01T00:00:00.000Z",
    completed_at: null,
    status: "in_progress",
    ...overrides,
  };
}

function sessionLog(overrides: Partial<SessionLog> = {}): SessionLog {
  return {
    id: "log-1",
    step_execution_id: "exec-1",
    content: '{"type":"message"}',
    created_at: "2026-01-01T00:00:01.000Z",
    ...overrides,
  };
}

function trace(session_logs: SessionLog[] = [], step = execution()): TaskRunTrace {
  return { root_task_run_id: "run-1", task_runs: [], step_executions: [step], session_logs };
}
function pending() {
  let resolve!: (result: unknown) => void;
  const promise = new Promise((done) => {
    resolve = done;
  });
  return {
    promise,
    finish: (data: unknown) => {
      resolve({ status: "ok", data });
    },
  };
}
function mount() {
  return renderHook(() => useRunTrace("task-1", "run-1"), { wrapper });
}
beforeEach(() => {
  vi.clearAllMocks();
  resetProjectScopedStores();
  mockGetExecutionLogs.mockResolvedValue({ status: "ok", data: [] });
});
it.each([false, true])("keeps execution status live with history enabled=%s", async (enabled) => {
  mockGetTaskRunTrace.mockResolvedValue({ status: "ok", data: trace() });
  const { result, rerender } = renderHook(
    (includeExecutionLogs: boolean) => useRunTrace("task-1", "run-1", { includeExecutionLogs }),
    { wrapper, initialProps: enabled }
  );
  await waitFor(() => {
    expect(result.current.stepExecutions).toEqual([execution()]);
  });
  const done = execution({ status: "completed", completed_at: "2026-01-01T00:05:00.000Z" });
  act(() => {
    upsertStepExecutionInQueryCache(done, {
      taskId: "task-1",
      taskRunId: "run-1",
      scope: getSelectedProjectScope(),
    });
  });
  await waitFor(() => {
    expect(result.current.stepExecutions).toEqual([done]);
  });
  if (!enabled) {
    expect(mockGetExecutionLogs).not.toHaveBeenCalled();
    rerender(true);
  }
  await waitFor(() => {
    expect(mockGetExecutionLogs).toHaveBeenCalledWith("exec-1", testProjectScope);
  });
});
it("seeds execution logs once and omits the copy from the run cache", async () => {
  const log = sessionLog();
  mockGetTaskRunTrace.mockResolvedValue({ status: "ok", data: trace([log]) });
  const { result } = mount();
  await waitFor(() => {
    expect(result.current.logsByExecutionId).toEqual({ "exec-1": [log] });
  });
  expect(mockGetTaskRunTrace).toHaveBeenCalledWith("run-1", testProjectScope);
  expect(
    queryClient.getQueryData<TaskRunTrace>(queryKeys.executions.byRun(testProjectScope, "run-1"))
      ?.session_logs
  ).toEqual([]);
  expect(sessionLogs.read().logsByExecutionId).toEqual({ "exec-1": { logs: [log], fallbackCost: 0 } });
});
it("applies live changes to history that grew beyond the trace snapshot", async () => {
  const first = sessionLog(),
    second = sessionLog({ id: "log-2" }),
    third = sessionLog({ id: "log-3" });
  mockGetTaskRunTrace.mockResolvedValue({ status: "ok", data: trace([first]) });
  mockGetExecutionLogs.mockResolvedValue({ status: "ok", data: [first, second, third] });
  const { result } = renderHook(
    () => {
      useSessionLogChangeListener();
      return useRunTrace("task-1", "run-1");
    },
    { wrapper }
  );
  await waitFor(() => {
    expect(result.current.logsByExecutionId["exec-1"]).toHaveLength(3);
  });
  const updated = { ...second, content: "new thinking" },
    appended = sessionLog({ id: "log-4" });
  act(() => {
    for (const [kind, row] of [
      ["updated", updated],
      ["created", appended],
    ] as const) {
      listeners[kind]({
        payload: {
          scope: testProjectScope,
          log_id: row.id ?? "",
          step_execution_id: "exec-1",
          session_log: row,
        },
      });
    }
    sessionLogs.flushPending();
  });
  await waitFor(() => {
    expect(result.current.logsByExecutionId["exec-1"]).toEqual([first, updated, third, appended]);
  });
});
it("ignores stale generations", async () => {
  const old = pending();
  mockGetTaskRunTrace.mockReturnValue(old.promise);
  const { unmount } = mount();
  await waitFor(() => {
    expect(mockGetTaskRunTrace).toHaveBeenCalled();
  });
  unmount();
  resetProjectScopedStores();
  await act(async () => {
    old.finish(trace([sessionLog()]));
    await old.promise;
  });
  expect(sessionLogs.read().logsByExecutionId).toEqual({});
});
it.each(["trace", "history"])("preserves newer history when %s resolves first", async (first) => {
  const old = sessionLog({ content: "old" }),
    refreshed = { ...old };
  const snapshot = pending(),
    history = pending();
  mockGetTaskRunTrace
    .mockResolvedValueOnce({ status: "ok", data: trace([old]) })
    .mockReturnValueOnce(snapshot.promise);
  mockGetExecutionLogs.mockReturnValue(history.promise);
  const { result } = mount();
  await waitFor(() => {
    expect(mockGetExecutionLogs).toHaveBeenCalled();
  });
  act(() => {
    result.current.refetch();
  });
  await waitFor(() => {
    expect(mockGetTaskRunTrace).toHaveBeenCalledTimes(2);
  });
  const rows = [sessionLog({ content: "new" }), sessionLog({ id: "extra" })];
  const finishTrace = () =>
    act(async () => {
      snapshot.finish(trace([refreshed]));
      await snapshot.promise;
    });
  if (first === "trace") {
    await finishTrace();
    await waitFor(() => {
      expect(logsFor("exec-1").at(0)).toBe(refreshed);
    });
  }
  await act(async () => {
    history.finish(rows);
    await history.promise;
  });
  await waitFor(() => {
    expect(result.current.logsByExecutionId["exec-1"]).toEqual(rows);
  });
  if (first === "history") await finishTrace();
  expect(logsFor("exec-1")).toEqual(rows);
});
it("keeps equal execute messages distinct across live delivery and hydration", async () => {
  const record = (sequence: number) =>
    sessionLog({
      id: `log-${String(sequence)}`,
      logical_key: `harness:event-${String(sequence)}`,
      format: "harness",
      content: JSON.stringify({
        version: 1,
        event_id: `event-${String(sequence)}`,
        sequence,
        stream_id: "exec-1",
        timestamp: "2026-01-01T00:00:01.000Z",
        correlation: { item_id: `event-${String(sequence)}` },
        semantics: "snapshot",
        type: "text",
        data: { text: "same Rhai message" },
      }),
    });
  const first = record(1);
  const second = record(2);

  const snapshot = pending();
  mockGetTaskRunTrace.mockReturnValue(snapshot.promise);
  const { result } = mount();
  await waitFor(() => {
    expect(mockGetTaskRunTrace).toHaveBeenCalled();
  });
  act(() => {
    for (const row of [first, second]) sessionLogs.upsertLog("exec-1", row);
    sessionLogs.flushPending();
    snapshot.finish(trace([{ ...first }], execution({ step_type: "execute" })));
  });
  await waitFor(() => {
    const logs = result.current.logsByExecutionId["exec-1"] ?? [];
    expect(logs.map((row) => row.logical_key)).toEqual([first.logical_key, second.logical_key]);
    expect(parseSessionLogs(logs)).toMatchObject(
      Array(2).fill({ kind: "assistant_message", text: "same Rhai message" })
    );
  });
});
it("reconciles delayed trace rows by durable and logical identity", async () => {
  const old = sessionLog(),
    partial = sessionLog({ id: "old", logical_key: "thinking" });
  const rows = [
    { ...old, content: "new" },
    { ...partial, id: "live", content: "finished" },
    sessionLog({ id: "extra" }),
  ];
  const snapshot = pending();
  mockGetTaskRunTrace.mockReturnValue(snapshot.promise);
  const { result } = mount();
  await waitFor(() => {
    expect(mockGetTaskRunTrace).toHaveBeenCalled();
  });
  act(() => {
    rows.forEach((row, i) => {
      if (i === 2) sessionLogs.appendLog("exec-1", row);
      else sessionLogs.upsertLog("exec-1", row);
    });
    sessionLogs.flushPending();
    snapshot.finish(trace([old, partial]));
  });
  await waitFor(() => {
    expect(result.current.logsByExecutionId["exec-1"]).toEqual(rows);
  });
});
