import { testProjectScope } from "../test/test-utils";
import { act, renderHook } from "@testing-library/react";
import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";

type EventCallback = (event: { payload: Record<string, unknown> }) => void;

const { mockEvents, eventListeners, emitEvent } = vi.hoisted(() => {
  const listeners = new Map<string, EventCallback[]>();
  const createEventListener = (eventName: string) => ({
    listen: vi.fn((callback: EventCallback) => {
      const list = listeners.get(eventName) ?? [];
      list.push(callback);
      listeners.set(eventName, list);
      return Promise.resolve(() => {
        const current = listeners.get(eventName);
        if (!current) return;
        const idx = current.indexOf(callback);
        if (idx >= 0) current.splice(idx, 1);
      });
    }),
  });
  return {
    mockEvents: {
      sessionLogCreatedEvent: createEventListener("sessionLogCreated"),
      sessionLogUpdatedEvent: createEventListener("sessionLogUpdated"),
    },
    eventListeners: listeners,
    emitEvent: (eventName: string, payload: Record<string, unknown>) => {
      for (const cb of listeners.get(eventName) ?? []) cb({ payload: { scope: testProjectScope, ...payload } });
    },
  };
});

vi.mock("../bindings", () => ({ events: mockEvents }));

import { useSessionLogChangeListener } from "../hooks/useSessionLogChangeListener";
import { sessionLogs } from "../query/sessionLogs";
import { computeExecutionRollups } from "./computeExecutionRollups";
import type { SessionLog, StepExecution } from "../bindings";

const EXECUTION_IDS = ["exec-a", "exec-b", "exec-c"] as const;
const TS = "2026-01-01T00:00:00.000Z";

const execution = (id: string): StepExecution => ({
  id,
  task_id: "task-1",
  workflow_id: "workflow-1",
  task_run_id: `run-${id}`,
  step_name: "step",
  started_at: TS,
  completed_at: "2026-01-01T00:00:01.000Z",
  status: "completed",
  cost_usd: null,
  token_usage: { input_tokens: 100, output_tokens: 50 },
  duration_ms: 1000,
});

const log = (id: string, step_execution_id: string): SessionLog => ({
  id,
  step_execution_id,
  content: "ordinary session output",
  created_at: TS,
});

const terminalLog = (id: string, executionId: string, costUsd: number): SessionLog => ({
  ...log(id, executionId),
  format: "harness",
  content: JSON.stringify({
    version: 1,
    event_id: id,
    stream_id: "stream-1",
    correlation: { session_id: "session-1", thread_id: "thread-1" },
    timestamp: TS,
    semantics: "snapshot",
    type: "run_finished",
    data: { status: "completed", metrics: { total_cost_usd: costUsd } },
  }),
});

describe("session-log realtime regression", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("requestAnimationFrame", undefined);
    eventListeners.clear();
    sessionLogs.reset();
  });

  afterEach(() => {
    sessionLogs.reset();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  const flushBatch = () => act(async () => { await vi.advanceTimersByTimeAsync(50); });
  const registerListener = async () => {
    renderHook(() => { useSessionLogChangeListener(); });
    await act(async () => { await Promise.resolve(); });
  };

  it("keeps high-rate concurrent delivery bounded while preserving every record", async () => {
    await registerListener();
    const totals: number[] = [];
    for (const executionId of EXECUTION_IDS) {
      for (let i = 0; i < 300; i += 1) {
        const logId = `${executionId}-${String(i)}`;
        emitEvent("sessionLogCreated", { log_id: logId, step_execution_id: executionId, session_log: log(logId, executionId) });
      }
    }
    for (let i = 0; i < 4; i += 1) {
      await flushBatch();
      totals.push(Object.values(sessionLogs.read().logsByExecutionId).reduce((sum, b) => sum + b.logs.length, 0));
    }
    expect(totals).toEqual([256, 512, 768, 900]);
    const buckets = new Map(Object.entries(sessionLogs.read().logsByExecutionId));
    for (const id of EXECUTION_IDS) {
      expect(buckets.get(id)?.logs).toHaveLength(300);
    }
  });

  it("keeps terminal fallback cost in the same bucket consumed by rollups", async () => {
    await registerListener();
    emitEvent("sessionLogCreated", {
      log_id: "terminal-a",
      step_execution_id: "exec-a",
      session_log: terminalLog("terminal-a", "exec-a", 0.42),
    });
    await flushBatch();
    const bucket = new Map(Object.entries(sessionLogs.read().logsByExecutionId)).get("exec-a");
    expect(bucket?.fallbackCost).toBeCloseTo(0.42, 10);
    expect(computeExecutionRollups([execution("exec-a")], bucket ? { "exec-a": bucket } : {}).totalCost).toBeCloseTo(0.42, 10);
  });
});
