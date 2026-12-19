import { QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import type { SessionLog, SessionLogCreatedEvent, SessionLogUpdatedEvent, StepExecution, TaskRunTrace } from "../bindings";
import { queryClient, queryKeys, upsertStepExecutionInQueryCache } from "../query";
import { logsFor } from "../query/logFixtures";
import { sessionLogs } from "../query/sessionLogs";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { testProjectScope } from "../test/test-utils";
import { parseSessionLogs } from "../types/conversation";
import { useRunTrace } from "./useRunTrace";
import { useSessionLogChangeListener } from "./useSessionLogChangeListener";

type LogEvent = { payload: SessionLogCreatedEvent | SessionLogUpdatedEvent };

const { mockGetTaskRunTrace, mockGetExecutionLogs, listeners } = vi.hoisted(() => ({
  mockGetTaskRunTrace: vi.fn(),
  mockGetExecutionLogs: vi.fn(),
  listeners: {} as Record<"created" | "updated", (event: LogEvent) => void>,
}));

vi.mock("../bindings", () => ({
  commands: { getTaskRunTrace: mockGetTaskRunTrace, getExecutionLogs: mockGetExecutionLogs },
  events: {
    sessionLogCreatedEvent: { listen: vi.fn((cb: (e: LogEvent) => void) => { listeners.created = cb; return Promise.resolve(() => {}); }) },
    sessionLogUpdatedEvent: { listen: vi.fn((cb: (e: LogEvent) => void) => { listeners.updated = cb; return Promise.resolve(() => {}); }) },
  },
}));

const wrapper = ({ children }: { children: ReactNode }) => createElement(QueryClientProvider, { client: queryClient }, children);
const execution = (overrides: Partial<StepExecution> = {}): StepExecution => ({
  id: "exec-1", task_id: "task-1", task_run_id: "run-1", workflow_id: "wf-1",
  step_name: "implement", started_at: "2026-01-01T00:00:00.000Z", completed_at: null, status: "in_progress", ...overrides,
});
const sessionLog = (overrides: Partial<SessionLog> = {}): SessionLog => ({
  id: "log-1", step_execution_id: "exec-1", content: '{"type":"message"}', created_at: "2026-01-01T00:00:01.000Z", ...overrides,
});
const trace = (session_logs: SessionLog[] = [], step = execution()): TaskRunTrace => ({
  root_task_run_id: "run-1", task_runs: [], step_executions: [step], session_logs,
});
const pending = () => {
  let resolve!: (r: unknown) => void;
  const promise = new Promise((done) => { resolve = done; });
  return { promise, finish: (data: unknown) => { resolve({ status: "ok", data }); } };
};

beforeEach(() => {
  vi.clearAllMocks();
  resetProjectScopedStores();
  mockGetExecutionLogs.mockResolvedValue({ status: "ok", data: [] });
});

it("keeps execution status live, seeds logs without cache duplication, lazy-loads history, and applies live updates", async () => {
  const [first, second, third] = [sessionLog(), sessionLog({ id: "log-2" }), sessionLog({ id: "log-3" })];
  mockGetTaskRunTrace.mockResolvedValue({ status: "ok", data: trace([first]) });
  mockGetExecutionLogs.mockResolvedValue({ status: "ok", data: [first, second, third] });

  const { result, rerender, unmount } = renderHook(
    (includeExecutionLogs: boolean) => {
      useSessionLogChangeListener();
      return useRunTrace("task-1", "run-1", { includeExecutionLogs });
    },
    { wrapper, initialProps: false }
  );
  await waitFor(() => { expect(result.current.stepExecutions).toEqual([execution()]); });
  expect(mockGetExecutionLogs).not.toHaveBeenCalled();
  expect(queryClient.getQueryData<TaskRunTrace>(queryKeys.executions.byRun(testProjectScope, "run-1"))?.session_logs).toEqual([]);

  const done = execution({ status: "completed", completed_at: "2026-01-01T00:05:00.000Z" });
  act(() => { upsertStepExecutionInQueryCache(done, { taskId: "task-1", taskRunId: "run-1", scope: getSelectedProjectScope() }); });
  await waitFor(() => { expect(result.current.stepExecutions).toEqual([done]); });

  rerender(true);
  await waitFor(() => { expect(result.current.logsByExecutionId["exec-1"]).toHaveLength(3); });
  const updated = { ...second, content: "new thinking" };
  const appended = sessionLog({ id: "log-4" });
  act(() => {
    for (const [kind, row] of [["updated", updated], ["created", appended]] as const) {
      listeners[kind]({ payload: { scope: testProjectScope, log_id: row.id ?? "", step_execution_id: "exec-1", session_log: row } });
    }
    sessionLogs.flushPending();
  });
  await waitFor(() => { expect(result.current.logsByExecutionId["exec-1"]).toEqual([first, updated, third, appended]); });
  unmount();

  resetProjectScopedStores();
  const old = pending();
  mockGetTaskRunTrace.mockReturnValue(old.promise);
  const stale = renderHook(() => useRunTrace("task-1", "run-1"), { wrapper });
  await waitFor(() => { expect(mockGetTaskRunTrace).toHaveBeenCalled(); });
  stale.unmount();
  resetProjectScopedStores();
  await act(async () => { old.finish(trace([sessionLog()])); await old.promise; });
  expect(sessionLogs.read().logsByExecutionId).toEqual({});
});

it.each(["trace", "history"])("preserves newer history when %s resolves first", async (first) => {
  const old = sessionLog({ content: "old" });
  const refreshed = { ...old };
  const [snapshot, history] = [pending(), pending()];
  mockGetTaskRunTrace.mockResolvedValueOnce({ status: "ok", data: trace([old]) }).mockReturnValueOnce(snapshot.promise);
  mockGetExecutionLogs.mockReturnValue(history.promise);

  const { result } = renderHook(() => useRunTrace("task-1", "run-1"), { wrapper });
  await waitFor(() => { expect(mockGetExecutionLogs).toHaveBeenCalled(); });
  act(() => { result.current.refetch(); });
  await waitFor(() => { expect(mockGetTaskRunTrace).toHaveBeenCalledTimes(2); });

  const rows = [sessionLog({ content: "new" }), sessionLog({ id: "extra" })];
  const finishTrace = () => act(async () => { snapshot.finish(trace([refreshed])); await snapshot.promise; });
  if (first === "trace") {
    await finishTrace();
    await waitFor(() => { expect(logsFor("exec-1").at(0)).toBe(refreshed); });
  }
  await act(async () => { history.finish(rows); await history.promise; });
  await waitFor(() => { expect(result.current.logsByExecutionId["exec-1"]).toEqual(rows); });
  if (first === "history") await finishTrace();
  expect(logsFor("exec-1")).toEqual(rows);
});

it("keeps distinct logical keys across live delivery and delayed trace hydration", async () => {
  const record = (seq: number) =>
    sessionLog({
      id: `log-${String(seq)}`, logical_key: `harness:event-${String(seq)}`, format: "harness",
      content: JSON.stringify({
        version: 1, event_id: `event-${String(seq)}`, sequence: seq, stream_id: "exec-1",
        timestamp: "2026-01-01T00:00:01.000Z", correlation: { item_id: `event-${String(seq)}` },
        semantics: "snapshot", type: "text", data: { text: "same Rhai message" },
      }),
    });
  const [r1, r2] = [record(1), record(2)];
  const snap = pending();
  mockGetTaskRunTrace.mockReturnValue(snap.promise);
  const { result } = renderHook(() => useRunTrace("task-1", "run-1"), { wrapper });
  await waitFor(() => { expect(mockGetTaskRunTrace).toHaveBeenCalled(); });
  act(() => {
    sessionLogs.upsertLog("exec-1", r1);
    sessionLogs.upsertLog("exec-1", r2);
    sessionLogs.flushPending();
    snap.finish(trace([{ ...r1 }], execution({ step_type: "execute" })));
  });
  await waitFor(() => {
    const logs = result.current.logsByExecutionId["exec-1"] ?? [];
    expect(logs.map((r) => r.logical_key)).toEqual([r1.logical_key, r2.logical_key]);
    expect(parseSessionLogs(logs)).toMatchObject([
      { kind: "assistant_message", text: "same Rhai message" },
      { kind: "assistant_message", text: "same Rhai message" },
    ]);
  });
});
