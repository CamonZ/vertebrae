import { queryClient } from "./queryClient";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { resetProjectScopedStores, selectProjectScope } from "../stores/projectLifecycle";
import { testProjectScope } from "../test/projectScope";
import { required } from "../test/required";
import { sessionLogs } from "./sessionLogs";

import { createMockSessionLog, createSessionEndLog, logsFor } from "./logFixtures";
describe("session log cache", () => {
  beforeEach(() => {
    sessionLogs.reset();
  });

  afterEach(() => {
    sessionLogs.reset();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("replaces history per execution, retaining other buckets and ignoring unknown clears", () => {
    const first = createMockSessionLog({ id: "a" });
    const second = createMockSessionLog({ id: "b" });
    expect(sessionLogs.read().logsByExecutionId).toEqual({});
    sessionLogs.setLogs("a", [first, second]);
    sessionLogs.setLogs("b", [second]);
    expect(logsFor("a")).toEqual([first, second]);
    sessionLogs.setLogs("a", [second]);
    sessionLogs.clearLogs("missing");
    expect(logsFor("a")).toEqual([second]);
    sessionLogs.clearLogs("a");
    expect(sessionLogs.read().logsByExecutionId.a).toBeUndefined();
    expect(logsFor("b")).toEqual([second]);
    sessionLogs.clearLogs("b");
    expect(sessionLogs.read().logsByExecutionId).toEqual({});
  });

  it.each(["appendLog", "upsertLog"] as const)(
    "queues %s across executions and preserves order",
    (operation) => {
      const first = createMockSessionLog({ id: "first", logical_key: "thinking" });
      const second = createMockSessionLog({ id: "second" });
      const correction = { ...first, content: "updated" };
      const snapshot = { ...correction, id: "new-id" };
      sessionLogs.setLogs("a", [first]);
      sessionLogs[operation]("a", second);
      sessionLogs[operation]("b", second);
      sessionLogs[operation]("a", correction);
      sessionLogs.flushPending();
      expect(logsFor("a")).toEqual([operation === "appendLog" ? first : correction, second]);
      sessionLogs[operation]("a", snapshot);
      sessionLogs.flushPending();
      expect(logsFor("a")).toEqual(
        operation === "appendLog" ? [first, second, snapshot] : [snapshot, second]
      );
      expect(logsFor("b")).toEqual([second]);
    }
  );

  it("applies queued records in batches of at most 256", () => {
    const notificationSizes: number[] = [];
    const unsubscribe = queryClient.getQueryCache().subscribe(({ type }) => {
      if (type !== "updated") return;
      const state = sessionLogs.read();
      notificationSizes.push(required(state.logsByExecutionId["exec-1"]).logs.length);
    });

    for (let index = 0; index < 600; index += 1) {
      sessionLogs.appendLog("exec-1", createMockSessionLog({ id: `log-${String(index)}` }));
    }

    expect(logsFor("exec-1")).toHaveLength(0);
    sessionLogs.flushPending();
    expect(logsFor("exec-1")).toHaveLength(256);
    sessionLogs.flushPending();
    expect(logsFor("exec-1")).toHaveLength(512);
    sessionLogs.flushPending();
    expect(logsFor("exec-1")).toHaveLength(600);

    unsubscribe();
    expect(notificationSizes).toEqual([256, 512, 600]);
  });

  it("uses the timer fallback when animation frames are unavailable", () => {
    vi.useFakeTimers();
    vi.stubGlobal("requestAnimationFrame", undefined);

    sessionLogs.appendLog("exec-timer", createMockSessionLog({ id: "timer-log" }));

    vi.advanceTimersByTime(49);
    expect(logsFor("exec-timer")).toHaveLength(0);
    vi.advanceTimersByTime(1);
    expect(logsFor("exec-timer")).toHaveLength(1);
  });

  describe("applyLogBatch", () => {
    it("applies ordered appends and updates with one store notification", () => {
      const notifications: string[][] = [];
      const unsubscribe = queryClient.getQueryCache().subscribe(({ type }) => {
        if (type !== "updated") return;
        const state = sessionLogs.read();
        notifications.push(Object.keys(state.logsByExecutionId));
      });

      sessionLogs.applyLogBatch([
        {
          executionId: "exec-1",
          operation: "append",
          log: createMockSessionLog({ id: "log-1", content: "first" }),
        },
        {
          executionId: "exec-1",
          operation: "append",
          log: createMockSessionLog({ id: "log-2", content: "second" }),
        },
        {
          executionId: "exec-1",
          operation: "upsert",
          log: createMockSessionLog({ id: "log-1", content: "corrected" }),
        },
      ]);

      unsubscribe();

      const logs = logsFor("exec-1");
      expect(notifications).toHaveLength(1);
      expect(logs.map(({ id, content }) => ({ id, content }))).toEqual([
        { id: "log-1", content: "corrected" },
        { id: "log-2", content: "second" },
      ]);
    });

    it("deduplicates replayed appends and reconciles logical-key updates in order", () => {
      const existing = [
        createMockSessionLog({
          id: "ephemeral-old",
          logical_key: "thinking:1",
          content: "old snapshot",
        }),
        createMockSessionLog({ id: "durable", content: "durable row" }),
      ];
      sessionLogs.setLogs("exec-1", existing);

      sessionLogs.applyLogBatch([
        {
          executionId: "exec-1",
          operation: "append",
          log: createMockSessionLog({ id: "durable", content: "replayed row" }),
        },
        {
          executionId: "exec-1",
          operation: "upsert",
          log: createMockSessionLog({
            id: "ephemeral-new",
            logical_key: "thinking:1",
            content: "new snapshot",
          }),
        },
        {
          executionId: "exec-1",
          operation: "append",
          log: createMockSessionLog({
            id: "after-reconnect",
            content: "new row",
          }),
        },
      ]);

      const logs = logsFor("exec-1");
      expect(logs.map(({ id, content }) => ({ id, content }))).toEqual([
        { id: "ephemeral-new", content: "new snapshot" },
        { id: "durable", content: "durable row" },
        { id: "after-reconnect", content: "new row" },
      ]);
    });

    it("preserves untouched execution bucket references for duplicate-only entries", () => {
      const unchanged = [createMockSessionLog({ id: "log-2", content: "untouched" })];
      sessionLogs.setLogs("exec-1", [createMockSessionLog({ id: "log-1", content: "existing" })]);
      sessionLogs.setLogs("exec-2", unchanged);
      const before = sessionLogs.read().logsByExecutionId;

      sessionLogs.applyLogBatch([
        {
          executionId: "exec-1",
          operation: "append",
          log: createMockSessionLog({ id: "log-1", content: "replayed" }),
        },
        {
          executionId: "exec-2",
          operation: "append",
          log: createMockSessionLog({ id: "log-2", content: "replayed" }),
        },
      ]);

      const after = sessionLogs.read().logsByExecutionId;

      expect(after["exec-1"]).toBe(before["exec-1"]);
      expect(after["exec-2"]).toBe(before["exec-2"]);
    });
  });

  describe("incremental fallback costs", () => {
    it("maintains fallback cost for appended and corrected records", () => {
      const baseline = createSessionEndLog("log-1", 0.1, "terminal");
      sessionLogs.setLogs("exec-1", [baseline]);
      sessionLogs.applyLogBatch([
        { executionId: "exec-1", operation: "append", log: createSessionEndLog("log-2", 0.2) },
        { executionId: "exec-1", operation: "append", log: createSessionEndLog("log-1", 0.9) },
        {
          executionId: "exec-1",
          operation: "upsert",
          log: createSessionEndLog("log-corrected", 0.3, "terminal"),
        },
      ]);

      expect(required(sessionLogs.read().logsByExecutionId["exec-1"]).fallbackCost).toBeCloseTo(0.5, 10);
      expect(logsFor("exec-1").map(({ id }) => id)).toEqual(["log-corrected", "log-2"]);
    });
  });

  it("drops pending records when the project-scoped store is reset", () => {
    sessionLogs.appendLog("stale-execution", createMockSessionLog({ id: "stale-log" }));

    sessionLogs.reset();
    sessionLogs.flushPending();

    expect(sessionLogs.read().logsByExecutionId).toEqual({});
  });
});

it("keeps queued events with the project that received them", () => {
  const a = testProjectScope;
  const b = { ...a, project_id: "b" };
  for (let i = 0; i < 600; i++) sessionLogs.appendLog("run", createMockSessionLog({ id: String(i) }));
  selectProjectScope({ scope: b, same_connection: true });
  for (let i = 0; i < 3; i++) sessionLogs.flushPending();
  expect(logsFor("run")).toEqual([]);
  selectProjectScope({ scope: a, same_connection: true });
  expect(logsFor("run")).toHaveLength(600);
});
it("discards queued active and background logs when the account changes", () => {
  const background = testProjectScope;
  const active = { ...background, project_id: "b" };
  selectProjectScope({ scope: active, same_connection: true });
  const entry = {
    executionId: "e",
    log: createMockSessionLog(),
    operation: "append" as const,
  };
  // A normal flush delivers only to the project that owns the event.
  sessionLogs.enqueue(background, { ...entry, executionId: "before" });
  sessionLogs.flushPending();
  expect(required(sessionLogs.read(background).logsByExecutionId.before).logs).toEqual([entry.log]);
  expect(logsFor("before")).toEqual([]);
  sessionLogs.enqueue(background, entry);
  sessionLogs.appendLog("e", entry.log);
  expect(sessionLogs.read(background).logsByExecutionId.e).toBeUndefined();
  resetProjectScopedStores(false, { ...active, connection_id: "replacement" });
  sessionLogs.flushPending();
  expect(logsFor("e")).toEqual([]);
  expect(sessionLogs.read(background).logsByExecutionId.e).toBeUndefined();
  expect(sessionLogs.read(active).logsByExecutionId.e).toBeUndefined();
});
