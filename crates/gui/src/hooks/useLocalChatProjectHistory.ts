import { useCallback, useEffect, useMemo } from "react";
import { useQuery } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { commands, events, type ProjectScope } from "../bindings";
import { queryClient } from "../query";
import { queryKeys } from "../query/queryKeys";
import { applyCatalogEntries, readSessions } from "../query/localChatSessionQueries";
import { hydrateLocalChatSessionIndex, summarizeLocalChatSession } from "../query/localChatPersistence";
import {
  getSelectedProjectScope, isCurrentProjectScopeGeneration,
  useProjectScopeGeneration, useSelectedProjectScope,
} from "../stores/projectSelection";
import { localChatSessionTaskId } from "../utils/localChatSessionGroups";

const EMPTY_IDS: ReadonlySet<string> = new Set();
const GC_TIME_MS = 5 * 60 * 1000;

export interface LocalChatProjectHistoryView {
  excludedIds: ReadonlySet<string>;
  completedIds: ReadonlySet<string>;
  isError: boolean;
  isFetching: boolean;
  retry: () => void;
}

function createCoalescedRefresh(reads: readonly unknown[], isDisposed: () => boolean) {
  let running = false;
  let dirty = false;
  return async () => {
    dirty = true;
    if (running) return;
    running = true;
    try {
      while (dirty && !isDisposed()) {
        dirty = false;
        const stale = queryClient.isFetching({ queryKey: reads }) > 0;
        await queryClient.invalidateQueries({ queryKey: reads }, { cancelRefetch: false });
        if (stale && !isDisposed()) await queryClient.invalidateQueries({ queryKey: reads }, { cancelRefetch: false });
      }
    } finally {
      running = false;
    }
  };
}

function isTaskChangeStale(
  projectPath: string | null, taskId: string, completed: boolean,
  activeKey: readonly unknown[], cachedKey: readonly unknown[]
): boolean {
  const hidden = queryClient.getQueryData<ReadonlySet<string>>(activeKey) ?? queryClient.getQueryData<ReadonlySet<string>>(cachedKey);
  return Object.values(readSessions(projectPath)).some(
    (s) => localChatSessionTaskId(summarizeLocalChatSession(s)) === taskId && (hidden?.has(s.id) ?? false) !== completed
  );
}

export function useLocalChatProjectHistory({
  projectId, projectPath, visible, includeCompleted,
}: { projectId: string | null; projectPath: string | null; visible: boolean; includeCompleted: boolean }): LocalChatProjectHistoryView {
  const scope = useSelectedProjectScope();
  const viewGeneration = useProjectScopeGeneration();
  const owner = useMemo<ProjectScope | null>(() => (scope && projectId ? { ...scope, project_id: projectId } : null), [scope, projectId]);
  const enabled = visible && !!projectId;

  const cached = useQuery({
    queryKey: queryKeys.localChatProjectHistory.cachedExclusions(owner, projectId ?? ""),
    enabled, staleTime: Infinity, gcTime: GC_TIME_MS,
    queryFn: async () => {
      const result = await commands.loadCachedLocalChatProjectExclusions(projectId ?? "");
      return result.status === "ok" ? new Set(result.data) : EMPTY_IDS;
    },
  }, queryClient);

  const historyQuery = (completed: boolean) => ({
    queryKey: queryKeys.localChatProjectHistory.read(owner, projectId ?? "", completed),
    staleTime: 0, gcTime: GC_TIME_MS,
    queryFn: () => readProjectHistory(viewGeneration, projectId ?? "", completed),
  });
  const active = useQuery({ ...historyQuery(false), enabled }, queryClient);
  const full = useQuery({ ...historyQuery(true), enabled: enabled && includeCompleted }, queryClient);

  const activeExcluded = active.data ?? cached.data ?? EMPTY_IDS;
  const excludedIds = includeCompleted ? (full.data ?? activeExcluded) : activeExcluded;
  const completedIds = useMemo(
    () => (includeCompleted && full.data ? new Set([...activeExcluded].filter((id) => !full.data.has(id))) : EMPTY_IDS),
    [includeCompleted, full.data, activeExcluded]
  );
  const shown = includeCompleted ? full : active;
  const refetchShown = shown.refetch;
  const retry = useCallback(() => { void refetchShown(); }, [refetchShown]);

  useEffect(() => {
    if (!projectId || !visible) return;
    const reads = queryKeys.localChatProjectHistory.reads(owner, projectId);
    const activeKey = queryKeys.localChatProjectHistory.read(owner, projectId, false);
    const cachedKey = queryKeys.localChatProjectHistory.cachedExclusions(owner, projectId);
    let disposed = false;
    const refresh = createCoalescedRefresh(reads, () => disposed);

    const subscriptions = [
      listen<string>("websocket-state-changed", ({ payload }) => { if (payload === "connected") void refresh(); }),
      events.taskChangedEvent.listen(({ payload }) => {
        if (disposed || !payload.task || payload.scope.project_id !== projectId || payload.scope.connection_id !== getSelectedProjectScope()?.connection_id) return;
        if (isTaskChangeStale(projectPath, payload.task_id, payload.task.completed_at != null, activeKey, cachedKey)) void refresh();
      }),
    ].map((sub) => sub.catch(() => {
      console.warn("[LocalChatProjectHistory] listener_failed");
      return () => undefined;
    }));

    return () => {
      disposed = true;
      for (const sub of subscriptions) void sub.then((u) => { u(); });
    };
  }, [owner, projectId, projectPath, visible]);

  return { excludedIds, completedIds, isError: shown.isError, isFetching: shown.isFetching, retry };
}

async function readProjectHistory(viewGeneration: number, projectId: string, includeCompleted: boolean): Promise<ReadonlySet<string>> {
  await hydrateLocalChatSessionIndex();
  const before = readSessions();
  const result = await commands.loadLocalChatProjectHistory(projectId, includeCompleted);
  if (result.status !== "ok") throw new Error("Could not load project chat history");
  if (isCurrentProjectScopeGeneration(viewGeneration)) {
    const current = readSessions();
    applyCatalogEntries(result.data.sessions.filter((s) => current[s.id] === before[s.id]).map((session) => ({ id: session.id, session })));
  }
  return new Set(result.data.excludedIds);
}
