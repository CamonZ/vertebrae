import type { SessionLog, StepExecution } from "../bindings";
import type { ExecutionLogBucket } from "../query/sessionLogs";
import { parseSessionLogs } from "../types/conversation";

export interface ExecutionRollups {
  totalRuns: number;
  totalAttempts: number;
  totalCost: number;
  totalTokens: number;
  rawInputTokens: number;
  cacheReadTokens: number;
  outputTokens: number;
  totalWallTimeMs: number;
}

function durationMs(execution: StepExecution): number {
  if (typeof execution.duration_ms === "number") return execution.duration_ms;
  if (execution.started_at && execution.completed_at) {
    const start = Date.parse(execution.started_at);
    const end = Date.parse(execution.completed_at);
    if (Number.isFinite(start) && Number.isFinite(end) && end >= start) return end - start;
  }
  return 0;
}

function execOrder(execution: StepExecution): number {
  const t = execution.completed_at ?? execution.started_at;
  const ms = t ? Date.parse(t) : NaN;
  return Number.isFinite(ms) ? ms : 0;
}

function cacheReadByLatestPerRun(executions: readonly StepExecution[]): number {
  const latest = new Map<string | null, StepExecution>();
  for (const exec of executions) {
    const key = exec.task_run_id ?? null;
    const cur = latest.get(key);
    if (!cur || execOrder(exec) >= execOrder(cur)) latest.set(key, exec);
  }
  let sum = 0;
  for (const exec of latest.values()) sum += exec.token_usage?.cache_read_input_tokens ?? 0;
  return sum;
}

const sessionLogCostCache = new WeakMap<readonly SessionLog[], number>();

function sumSessionEndCosts(logs: readonly SessionLog[]): number {
  let sum = 0;
  for (const event of parseSessionLogs([...logs])) {
    if (event.kind === "session_end" && typeof event.costUsd === "number") sum += event.costUsd;
  }
  return sum;
}

export function costFromSessionLog(log: SessionLog): number {
  if (log.format !== "harness") return 0;
  let type: unknown;
  try {
    const payload: unknown = JSON.parse(log.content);
    if (payload && typeof payload === "object" && !Array.isArray(payload)) {
      type = (payload as { type?: unknown }).type;
    }
  } catch {
    return 0;
  }
  return type === "turn_finished" || type === "run_finished" ? sumSessionEndCosts([log]) : 0;
}

export function costFromSessionLogs(logs: SessionLog[] | undefined): number {
  if (!logs || logs.length === 0) return 0;
  const cached = sessionLogCostCache.get(logs);
  if (cached !== undefined) return cached;
  const sum = sumSessionEndCosts(logs);
  sessionLogCostCache.set(logs, sum);
  return sum;
}

function executionCost(
  exec: StepExecution,
  logBucketsByExecutionId?: Readonly<Record<string, ExecutionLogBucket>>
): number {
  const cost = exec.cost_usd;
  if (typeof cost === "number" && Number.isFinite(cost)) return cost;
  return (exec.id ? logBucketsByExecutionId?.[exec.id]?.fallbackCost : undefined) ?? 0;
}

export function computeExecutionRollups(
  executions: readonly StepExecution[],
  logBucketsByExecutionId?: Readonly<Record<string, ExecutionLogBucket>>
): ExecutionRollups {
  let totalCost = 0;
  let rawInputTokens = 0;
  let outputTokens = 0;
  let totalWallTimeMs = 0;
  const distinctRunIds = new Set<string | null>();
  for (const exec of executions) {
    totalCost += executionCost(exec, logBucketsByExecutionId);
    rawInputTokens += exec.token_usage?.input_tokens ?? 0;
    outputTokens += exec.token_usage?.output_tokens ?? 0;
    totalWallTimeMs += durationMs(exec);
    distinctRunIds.add(exec.task_run_id ?? null);
  }
  const cacheReadTokens = cacheReadByLatestPerRun(executions);
  return {
    totalRuns: distinctRunIds.size,
    totalAttempts: executions.length,
    totalCost,
    totalTokens: rawInputTokens + cacheReadTokens + outputTokens,
    rawInputTokens,
    cacheReadTokens,
    outputTokens,
    totalWallTimeMs,
  };
}
