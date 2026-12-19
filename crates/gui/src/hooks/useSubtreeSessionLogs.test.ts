import { createMockStepExecution, testProjectScope } from "../test/test-utils";
import { it, expect, vi, beforeEach } from "vitest";
import { renderHook, act, waitFor } from "@testing-library/react";
import type { SessionLog, StepExecution } from "../bindings";
import { sessionLogs } from "../stores";
import { resetProjectScopedStores } from "../stores/projectLifecycle";

const mockGetExecutionLogs = vi.fn<(...args: unknown[]) => Promise<unknown>>();
vi.mock("../bindings", () => ({ commands: { getExecutionLogs: (...args: unknown[]) => mockGetExecutionLogs(...args) } }));

import { useSubtreeSessionLogs } from "./useSubtreeSessionLogs";

const exec = (id: string) => createMockStepExecution({ id });
const log = (id: string, content = "{}"): SessionLog => ({ id, step_execution_id: "e", content, created_at: "2026-01-01T00:00:00Z" });
const mount = (...ids: string[]) => renderHook(() => useSubtreeSessionLogs(ids.map(exec))).result;
function delayed() {
  let resolve: ((data: unknown) => void) | undefined;
  mockGetExecutionLogs.mockReturnValueOnce(new Promise((done) => { resolve = done; }));
  return (...data: SessionLog[]) => { resolve?.({ status: "ok", data }); };
}

beforeEach(() => { mockGetExecutionLogs.mockReset(); sessionLogs.reset(); });

it("deduplicates execution IDs, omits failed buckets, and recovers on retry", async () => {
  mockGetExecutionLogs.mockImplementation((id) =>
    Promise.resolve(id === "bad" ? { status: "err", error: { message: "kaboom" } } : { status: "ok", data: [log(String(id))] })
  );
  const { result, rerender, unmount } = renderHook((rows: StepExecution[]) => useSubtreeSessionLogs(rows), { initialProps: [] as StepExecution[] });
  expect([result.current.logsByExecutionId, result.current.isLoading]).toEqual([{}, false]);
  expect(mockGetExecutionLogs).not.toHaveBeenCalled();
  rerender([exec("a"), exec("b"), exec("a"), exec("bad"), { ...exec("a"), id: null }]);
  await waitFor(() => { expect(result.current.isLoading).toBe(false); });
  expect(mockGetExecutionLogs).toHaveBeenCalledTimes(3);
  expect(mockGetExecutionLogs).toHaveBeenCalledWith("a", testProjectScope);
  expect(result.current.logsByExecutionId).toEqual({ a: [log("a")], b: [log("b")] });
  expect(result.current.error).toBe("kaboom");
  unmount();

  mockGetExecutionLogs.mockReset().mockRejectedValueOnce(new Error("offline")).mockResolvedValueOnce({ status: "ok", data: [log("recovered")] });
  const retry = mount("e");
  await waitFor(() => { expect(retry.current.error).toBe("offline"); });
  expect(retry.current.isLoading).toBe(false);
  act(() => { retry.current.refetch(); });
  await waitFor(() => { expect(retry.current.logsByExecutionId.e).toEqual([log("recovered")]); });
  expect(retry.current.error).toBeNull();
  expect(mockGetExecutionLogs).toHaveBeenCalledTimes(2);
});

it("reconciles partial history, live updates/replacement, and in-flight logical-key merges", async () => {
  const rows = [log("first"), log("second")];
  sessionLogs.setLogs("e", [log("second")]);
  mockGetExecutionLogs.mockResolvedValue({ status: "ok", data: rows });
  let renders = 0;
  const { result, unmount } = renderHook(() => { renders++; return useSubtreeSessionLogs([exec("e")]); });
  await waitFor(() => { expect(result.current.isLoading).toBe(false); });
  expect(result.current.logBucketsByExecutionId.e).toEqual({ logs: rows, fallbackCost: 0 });
  const before = renders;
  act(() => { sessionLogs.appendLog("other", log("x")); sessionLogs.flushPending(); });
  expect(renders).toBe(before);

  const updated = log("second", "new");
  const live = log("third");
  act(() => { sessionLogs.upsertLog("e", updated); sessionLogs.appendLog("e", live); sessionLogs.flushPending(); });
  await waitFor(() => { expect(result.current.logsByExecutionId.e).toEqual([rows[0], updated, live]); });
  for (const logs of [[...rows, live], []]) {
    act(() => { sessionLogs.setLogs("e", logs); });
    await waitFor(() => { expect(result.current.logsByExecutionId.e).toEqual(logs); });
  }
  unmount();

  sessionLogs.reset();
  const old = { ...log("old"), logical_key: "thinking" };
  const replaced = { ...old, id: "new", content: "new" };
  sessionLogs.setLogs("e", [old]);
  const finish = delayed();
  const inFlight = mount("e");
  await waitFor(() => { expect(mockGetExecutionLogs).toHaveBeenCalled(); });
  act(() => { sessionLogs.upsertLog("e", replaced); sessionLogs.appendLog("e", log("live")); sessionLogs.flushPending(); finish(log("history"), old); });
  await waitFor(() => { expect(inFlight.current.logsByExecutionId.e).toEqual([log("history"), replaced, log("live")]); });
});

it.each(["reset", "deselect"])("discards abandoned history after %s", async (mode) => {
  const finish = delayed();
  mockGetExecutionLogs.mockResolvedValue({ status: "ok", data: [log("new")] });
  const { result, rerender } = renderHook((rows: StepExecution[]) => useSubtreeSessionLogs(rows), { initialProps: [exec("e")] });
  await waitFor(() => { expect(mockGetExecutionLogs).toHaveBeenCalledTimes(1); });
  if (mode === "reset") {
    act(() => { resetProjectScopedStores(); });
    await waitFor(() => { expect(result.current.logsByExecutionId.e).toEqual([log("new")]); });
  } else rerender([]);
  await act(async () => { finish(log("old")); await Promise.resolve(); });
  expect(result.current.isLoading).toBe(false);
  expect(sessionLogs.read().logsByExecutionId).toEqual(mode === "reset" ? { e: { logs: [log("new")], fallbackCost: 0 } } : {});
});
