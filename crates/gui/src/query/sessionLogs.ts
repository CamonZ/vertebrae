import { hashKey, notifyManager } from "@tanstack/react-query";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { applyLogBatch, clearLiveRows, isLiveSessionLog } from "./logBatch";
import { commands, type ProjectScope, type SessionLog } from "../bindings";
import { queryClient } from "./queryClient";
import { queryKeys } from "./queryKeys";
import { unwrapCommand } from "./commandResult";
import { mergeFetchedSessionLogs } from "./mergeFetchedSessionLogs";
import { costFromSessionLogs } from "../utils/computeExecutionRollups";

export interface ExecutionLogBucket {
  logs: SessionLog[];
  fallbackCost: number;
}
export interface SessionLogBatchEntry {
  executionId: string;
  log: SessionLog;
  operation: "append" | "upsert";
}
const key = queryKeys.executionLogs;
type Key = ReturnType<typeof key>;
const bucket = (logs: SessionLog[]) => ({ logs, fallbackCost: costFromSessionLogs(logs) });
export function executionHistory(scope: ProjectScope | null, id: string) {
  const queryKey = key(scope, id);
  const read = () => queryClient.getQueryData<ExecutionLogBucket>(queryKey)?.logs;
  return {
    queryKey,
    structuralSharing: false,
    staleTime: 0,
    queryFn: async ({ signal }: { signal: AbortSignal }) => {
      const before = read();
      const fetched = await unwrapCommand(commands.getExecutionLogs(id, scope));
      signal.throwIfAborted();
      return bucket(mergeFetchedSessionLogs(fetched, read(), before, isLiveSessionLog));
    },
  };
}
type Entry = { queryKey: Key; entry: SessionLogBatchEntry };
const pending: Entry[] = [];
let frame: number | undefined;
let timer: ReturnType<typeof setTimeout> | undefined;
function cancel() {
  if (frame !== undefined && typeof globalThis.cancelAnimationFrame === "function")
    globalThis.cancelAnimationFrame(frame);
  clearTimeout(timer);
  frame = timer = undefined;
}
function schedule() {
  if (timer !== undefined || !pending.length) return;
  if (typeof globalThis.requestAnimationFrame === "function")
    frame = globalThis.requestAnimationFrame(flushPending);
  timer = setTimeout(flushPending, 50);
}
function enqueue(scope: ProjectScope | null, entry: SessionLogBatchEntry) {
  pending.push({ queryKey: key(scope, entry.executionId), entry });
  schedule();
}
// Preserve live row identity even before an observer has mounted.
function ensureDefaults(queryKey: Key) {
  if (!queryClient.getQueryCache().get(hashKey(queryKey)))
    queryClient.getQueryCache().build(queryClient, { queryKey, structuralSharing: false });
}
function apply(entries: Entry[]) {
  const groups = new Map<string, { queryKey: Key; rows: SessionLogBatchEntry[] }>();
  for (const { queryKey, entry } of entries) {
    const hash = hashKey(queryKey);
    const group = groups.get(hash);
    if (group) group.rows.push(entry);
    else groups.set(hash, { queryKey, rows: [entry] });
  }
  notifyManager.batch(() => {
    for (const { queryKey, rows } of groups.values()) {
      ensureDefaults(queryKey);
      queryClient.setQueryData<ExecutionLogBucket>(queryKey, (held) => applyLogBatch(held, rows));
    }
  });
}
function flushPending() {
  cancel();
  const batch = pending.splice(0, 256);
  try {
    apply(batch);
  } catch (error) {
    pending.unshift(...batch);
    throw error;
  } finally {
    schedule();
  }
}
function read(scope = getSelectedProjectScope()) {
  const logsByExecutionId: Record<string, ExecutionLogBucket> = {};
  for (const [k, value] of queryClient.getQueriesData<ExecutionLogBucket>({ queryKey: key(scope) })) {
    const id = k.at(-1);
    if (typeof id === "string" && value) logsByExecutionId[id] = value;
  }
  return { logsByExecutionId };
}
export const sessionLogs = {
  read,
  enqueue,
  flushPending,
  setLogs(id: string, logs: SessionLog[], scope = getSelectedProjectScope()) {
    ensureDefaults(key(scope, id));
    queryClient.setQueryData(key(scope, id), bucket(logs));
  },
  appendLog(executionId: string, log: SessionLog) {
    enqueue(getSelectedProjectScope(), { executionId, log, operation: "append" });
  },
  upsertLog(executionId: string, log: SessionLog) {
    enqueue(getSelectedProjectScope(), { executionId, log, operation: "upsert" });
  },
  applyLogBatch(entries: readonly SessionLogBatchEntry[]) {
    apply(entries.map((entry) => ({ queryKey: key(getSelectedProjectScope(), entry.executionId), entry })));
  },
  clearLogs(id: string) {
    queryClient.removeQueries({ queryKey: key(getSelectedProjectScope(), id) });
  },
  reset() {
    cancel();
    pending.length = 0;
    clearLiveRows();
    queryClient.removeQueries({
      queryKey: queryKeys.projectRoot(),
      predicate: (q) => q.queryKey[3] === "executionLogs",
    });
  },
};
