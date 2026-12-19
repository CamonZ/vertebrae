import { describe, expect, it } from "vitest";
import type { SessionLog, StepExecution, TokenUsage } from "../bindings";
import { computeExecutionRollups, costFromSessionLogs } from "./computeExecutionRollups";

const usage = (
  input_tokens: number,
  output_tokens: number,
  cache_read_input_tokens?: number
): TokenUsage =>
  cache_read_input_tokens === undefined
    ? { input_tokens, output_tokens }
    : { input_tokens, output_tokens, cache_read_input_tokens };

const sessionEndLog = (execId: string, costUsd: number, idx = 0): SessionLog => ({
  id: `log-${execId}-${String(idx)}`,
  step_execution_id: execId,
  format: "harness",
  content: JSON.stringify({
    version: 1,
    event_id: `event-${execId}-${String(idx)}`,
    stream_id: "stream-1",
    correlation: { session_id: "session-1", thread_id: "thread-1" },
    timestamp: "2026-01-01T00:00:00.000Z",
    semantics: "snapshot",
    type: "run_finished",
    data: { status: "completed", metrics: { duration_ms: 1234, turn_count: 3, total_cost_usd: costUsd } },
  }),
  created_at: "2026-01-01T00:00:00.000Z",
});

const exec = (overrides: Partial<StepExecution> = {}): StepExecution => ({
  id: `exec-${Math.random().toString(36).slice(2, 8)}`,
  task_id: "t",
  workflow_id: "wf",
  step_name: "step",
  started_at: "2026-01-01T00:00:00.000Z",
  completed_at: null,
  status: "completed",
  ...overrides,
});

const bucket = (logs: SessionLog[]) => ({ logs, fallbackCost: costFromSessionLogs(logs) });

describe("computeExecutionRollups", () => {
  it("handles empty inputs, sums costs/tokens/wall time, and falls back to timestamps", () => {
    expect(computeExecutionRollups([])).toEqual({
      totalRuns: 0, totalAttempts: 0, totalCost: 0, totalTokens: 0,
      rawInputTokens: 0, cacheReadTokens: 0, outputTokens: 0, totalWallTimeMs: 0,
    });

    const rollups = computeExecutionRollups([
      exec({ cost_usd: 0.25, token_usage: usage(100, 50), duration_ms: 1200 }),
      exec({ cost_usd: 0.5, token_usage: usage(200, 75), duration_ms: 800 }),
      exec({ cost_usd: null, token_usage: null, duration_ms: null, completed_at: "2026-01-01T00:00:05.000Z" }),
    ]);
    expect(rollups).toMatchObject({
      totalRuns: 1,
      totalAttempts: 3,
      rawInputTokens: 300,
      outputTokens: 125,
      cacheReadTokens: 0,
      totalTokens: 425,
      totalWallTimeMs: 7000,
    });
    expect(rollups.totalCost).toBeCloseTo(0.75, 10);
  });

  it("uses each run's latest cumulative cache_read and counts distinct runs + unknown bucket", () => {
    const rollups = computeExecutionRollups([
      exec({ task_run_id: "run-X", completed_at: "2026-01-01T00:00:01.000Z", token_usage: usage(100, 40, 3000), status: "failed" }),
      exec({ task_run_id: "run-X", completed_at: "2026-01-01T00:00:03.000Z", token_usage: usage(0, 0, 9000) }),
      exec({ task_run_id: "run-X", completed_at: "2026-01-01T00:00:02.000Z", token_usage: usage(0, 0, 6000) }),
      exec({ task_run_id: "run-B", token_usage: usage(0, 0, 2000) }),
      exec({ task_run_id: null }),
      exec({ task_run_id: null }),
    ]);
    expect(rollups).toMatchObject({
      totalRuns: 3,
      totalAttempts: 6,
      rawInputTokens: 100,
      outputTokens: 40,
      cacheReadTokens: 11000,
      totalTokens: 11140,
    });
  });

  it("falls back to session_end log cost when cost_usd is null, prefers canonical cost, and ignores missing ids", () => {
    const logs = [sessionEndLog("exec-1", 0.05, 0), sessionEndLog("exec-1", 0.07, 1)];
    expect(costFromSessionLogs(logs)).toBeCloseTo(0.12, 10);
    expect(costFromSessionLogs(logs)).toBeCloseTo(0.12, 10);

    const buckets = {
      "exec-1": bucket(logs),
      "exec-2": bucket([sessionEndLog("exec-2", 0.99)]),
    };
    const rollups = computeExecutionRollups(
      [exec({ id: "exec-1", cost_usd: null }), exec({ id: "exec-2", cost_usd: 0.01 }), exec({ id: null, cost_usd: null })],
      buckets
    );
    expect(rollups.totalCost).toBeCloseTo(0.13, 10);
  });
});
