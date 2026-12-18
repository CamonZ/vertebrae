import type { SessionLog } from "../bindings";
import { sessionLogs } from "./sessionLogs";

export function createMockSessionLog(overrides?: Partial<SessionLog>): SessionLog {
  return {
    id: "log-1",
    step_execution_id: "exec-1",
    content: "Some log content",
    created_at: new Date().toISOString(),
    ...overrides,
  };
}

export function createSessionEndLog(id: string, costUsd: number, logical_key?: string): SessionLog {
  return createMockSessionLog({
    id,
    ...(logical_key === undefined ? {} : { logical_key }),
    format: "harness",
    content: JSON.stringify({
      version: 1,
      event_id: `event-${id}`,
      stream_id: "stream-1",
      timestamp: "2026-01-01T00:00:00.000Z",
      semantics: "snapshot",
      type: "run_finished",
      data: {
        status: "completed",
        metrics: { total_cost_usd: costUsd },
      },
    }),
  });
}

export function logsFor(executionId: string): SessionLog[] {
  const buckets: Partial<ReturnType<typeof sessionLogs.read>["logsByExecutionId"]> =
    sessionLogs.read().logsByExecutionId;
  return buckets[executionId]?.logs ?? [];
}
