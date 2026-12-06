import { commands, type ProjectScope } from "../bindings";
import { unwrapCommand } from "./commandResult";
import {
  isLiveSessionLog,
  projectLogs,
  setProjectLogs,
} from "../stores/sessionLogStore";
import { mergeFetchedSessionLogs } from "../stores/mergeFetchedSessionLogs";

export async function fetchExecutionLogs(
  scope: ProjectScope | null,
  id: string,
  isCurrent: () => boolean
) {
  const before = projectLogs(scope).logsByExecutionId[id]?.logs;
  const fetched = await unwrapCommand(commands.getExecutionLogs(id, scope));
  if (isCurrent()) {
    const current = projectLogs(scope).logsByExecutionId[id]?.logs;
    setProjectLogs(
      scope,
      id,
      mergeFetchedSessionLogs(fetched, current, before, isLiveSessionLog)
    );
  }
}

interface ExecutionLogReader {
  scope: ProjectScope;
  ids: readonly string[];
  refetch: () => Promise<void>;
}
const readers = new Set<ExecutionLogReader>();

export function observeExecutionLogs(reader: ExecutionLogReader) {
  readers.add(reader);
  return () => readers.delete(reader);
}

export function recoverExecutionLogs(
  scope: ProjectScope,
  isCurrent: () => boolean
) {
  const unattended = new Set(Object.keys(projectLogs(scope).logsByExecutionId));
  for (const reader of readers) {
    if (
      reader.scope.connection_id !== scope.connection_id ||
      reader.scope.project_id !== scope.project_id
    )
      continue;
    for (const id of reader.ids) unattended.delete(id);
    void reader.refetch();
  }
  for (const id of unattended) {
    void fetchExecutionLogs(scope, id, isCurrent).catch((error) =>
      console.warn("Could not recover execution logs", error)
    );
  }
}
