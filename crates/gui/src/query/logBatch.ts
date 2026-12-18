import type { SessionLog } from "../bindings";
import type { ExecutionLogBucket, SessionLogBatchEntry } from "./sessionLogs";
import { costFromSessionLog, costFromSessionLogs } from "../utils/computeExecutionRollups";
// Fetched rows also replace object references. Track actual event rows so a
// concurrent history response is never mistaken for a newer realtime update.
let liveLogRows = new WeakSet<SessionLog>();

export function isLiveSessionLog(log: SessionLog): boolean {
  return liveLogRows.has(log);
}

export function clearLiveRows() {
  liveLogRows = new WeakSet();
}
interface MutableExecutionLogs {
  logs: SessionLog[];
  ids: Map<string, number>;
  logicalKeys: Map<string, number>;
  fallbackCost: number;
}

function mutableExecutionLogs(bucket: ExecutionLogBucket | undefined): MutableExecutionLogs {
  const logs = bucket?.logs ?? [];
  const mutable: MutableExecutionLogs = {
    logs: [...logs],
    ids: new Map(),
    logicalKeys: new Map(),
    fallbackCost: bucket?.fallbackCost ?? costFromSessionLogs(logs),
  };
  logs.forEach((log, index) => {
    if (log.id) mutable.ids.set(log.id, index);
    if (log.logical_key) mutable.logicalKeys.set(log.logical_key, index);
  });
  return mutable;
}

function removeIndex(map: Map<string, number>, key: string | null | undefined, index: number) {
  if (key && map.get(key) === index) map.delete(key);
}

function findExistingIndex(mutable: MutableExecutionLogs, entry: SessionLogBatchEntry): number {
  const idIndex = entry.log.id ? mutable.ids.get(entry.log.id) : undefined;
  if (idIndex !== undefined) return idIndex;
  if (entry.operation === "upsert" && entry.log.logical_key) {
    return mutable.logicalKeys.get(entry.log.logical_key) ?? -1;
  }
  return -1;
}

function replaceExecutionLog(mutable: MutableExecutionLogs, index: number, log: SessionLog) {
  liveLogRows.add(log);
  const previous = mutable.logs.at(index);
  if (!previous) throw new Error("Missing indexed log");
  removeIndex(mutable.ids, previous.id, index);
  removeIndex(mutable.logicalKeys, previous.logical_key, index);
  mutable.fallbackCost -= costFromSessionLog(previous);
  mutable.fallbackCost += costFromSessionLog(log);
  mutable.logs[index] = log;
  if (log.id) mutable.ids.set(log.id, index);
  if (log.logical_key) mutable.logicalKeys.set(log.logical_key, index);
}

function appendExecutionLog(mutable: MutableExecutionLogs, log: SessionLog) {
  liveLogRows.add(log);
  const index = mutable.logs.length;
  mutable.logs.push(log);
  mutable.fallbackCost += costFromSessionLog(log);
  if (log.id) mutable.ids.set(log.id, index);
  if (log.logical_key) mutable.logicalKeys.set(log.logical_key, index);
}

export function applyLogBatch(
  bucket: ExecutionLogBucket | undefined,
  entries: readonly SessionLogBatchEntry[]
) {
  const mutable = mutableExecutionLogs(bucket);
  let changed = false;
  for (const entry of entries) {
    const index = findExistingIndex(mutable, entry);
    if (index >= 0 && entry.operation === "append") continue;
    if (index >= 0) replaceExecutionLog(mutable, index, entry.log);
    else appendExecutionLog(mutable, entry.log);
    changed = true;
  }
  return changed ? { logs: mutable.logs, fallbackCost: mutable.fallbackCost } : undefined;
}
