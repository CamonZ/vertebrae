import type { RunLogEntry, SessionLog, StepExecution } from "../bindings";
import type { ExecutionLogBucket } from "./sessionLogs";
import { costFromSessionLogs } from "../utils/computeExecutionRollups";

function historyLog(log: RunLogEntry["session_log"]): SessionLog {
  return {
    id: log.id,
    step_execution_id: log.step_execution_id,
    created_at: log.inserted_at,
    logical_key: log.logical_key,
    item_started_at: log.item_started_at,
    format: log.oversized ? "text" : log.format,
    content:
      log.content ??
      `Log too large to display (${String(log.content_bytes)} bytes)`,
  };
}

function append(logs: Record<string, SessionLog[]>, log: SessionLog) {
  (logs[log.step_execution_id] ??= []).push(log);
}

// Keep Sacrum's tuple order, including sub-millisecond and UUID ties.
// Never seed executionHistory with a partial execution.
export function projectRunLogs(
  rows: RunLogEntry[],
  live: ReadonlyMap<string, SessionLog>,
  contexts: ReadonlyMap<string, StepExecution>
) {
  const pending = new Map(live);
  let oversized = 0;
  const executions = new Map<string, StepExecution>();
  const logs: Record<string, SessionLog[]> = {};
  const buckets: Record<string, ExecutionLogBucket> = {};
  for (const { step_execution, session_log: log } of rows) {
    const id = log.step_execution_id;
    if (log.oversized) oversized++;
    executions.set(id, contexts.get(id) ?? step_execution);
    const revision = pending.get(log.id);
    pending.delete(log.id);
    append(logs, revision ?? historyLog(log));
  }
  // Deltas may never be persisted. Keep them out of the durable cursor
  // calculation and let the normal harness parser fold them into snapshots.
  for (const log of pending.values()) {
    const id = log.step_execution_id;
    const context = executions.get(id) ?? contexts.get(id);
    if (!context) continue;
    executions.set(id, context);
    append(logs, log);
  }
  for (const [id, entries] of Object.entries(logs)) {
    buckets[id] = { logs: entries, fallbackCost: costFromSessionLogs(entries) };
  }
  return {
    oversized,
    stepExecutions: [...executions.values()],
    logsByExecutionId: logs,
    logBucketsByExecutionId: buckets,
  };
}

export function mergeRunLogPages(
  current: RunLogEntry[],
  fetched: RunLogEntry[],
  older: boolean
) {
  const retained = older ? current : fetched;
  const ids = new Set(retained.map((row) => row.session_log.id));
  const prefix = (older ? fetched : current).filter(
    (row) => !ids.has(row.session_log.id)
  );
  return [...prefix, ...retained];
}
