import { testProjectScope } from "../test/projectScope";
import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { renderHook, act } from "@testing-library/react";
import { createMockSessionLog, logsFor } from "../query/logFixtures";
import { useSessionLogChangeListener } from "./useSessionLogChangeListener";
import { useNotificationStore, sessionLogs } from "../stores";

type Listener = (event: { payload: Record<string, unknown> }) => void;
const events = vi.hoisted(() => {
  function source() {
    const listeners = new Set<Listener>();
    return {
      listeners,
      listen: (callback: Listener) => {
        listeners.add(callback);
        return Promise.resolve(() => listeners.delete(callback));
      },
    };
  }
  return { sessionLogCreatedEvent: source(), sessionLogUpdatedEvent: source() };
});
vi.mock("../bindings", () => ({ events }));

function send(id: string, execution = "e", content: string | null = id, updated = false) {
  const source = updated ? events.sessionLogUpdatedEvent : events.sessionLogCreatedEvent;
  const row = content === null ? null : createMockSessionLog({ id, step_execution_id: execution, content });
  for (const notify of source.listeners)
    notify({
      payload: { scope: testProjectScope, log_id: id, step_execution_id: execution, session_log: row },
    });
}
describe("execution log delivery", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    sessionLogs.reset();
    useNotificationStore.getState().clearNotifications();
  });
  afterEach(() => {
    sessionLogs.reset();
    vi.useRealTimers();
  });
  it("batches by execution, corrects rows in place and accepts updates before creates without toasts", () => {
    renderHook(() => {
      useSessionLogChangeListener();
    });
    send("a");
    send("b");
    send("a", "e", "corrected", true);
    send("c", "other", "early", true);
    send("ignored", "empty", null);
    expect(logsFor("e")).toEqual([]);
    act(() => {
      vi.advanceTimersByTime(50);
    });
    expect(logsFor("e").map((row) => row.content)).toEqual(["corrected", "b"]);
    expect(logsFor("other")).toMatchObject([{ id: "c", content: "early" }]);
    expect(logsFor("empty")).toEqual([]);
    expect(useNotificationStore.getState().notifications).toHaveLength(0);
  });
  it("disposes both listeners without flushing pending rows", async () => {
    const { unmount } = renderHook(() => {
      useSessionLogChangeListener();
    });
    for (const event of Object.values(events)) expect(event.listeners.size).toBe(1);
    send("pending");
    unmount();
    await act(async () => {
      await Promise.resolve();
    });
    for (const event of Object.values(events)) expect(event.listeners.size).toBe(0);
    expect(logsFor("e")).toEqual([]);
  });
  it("ignores events while disabled", () => {
    renderHook(() => {
      useSessionLogChangeListener({ enabled: false });
    });
    send("ignored");
    sessionLogs.flushPending();
    expect(logsFor("e")).toEqual([]);
  });
});
