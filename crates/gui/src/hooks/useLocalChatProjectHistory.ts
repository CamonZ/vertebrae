import { useCallback, useEffect, useMemo } from "react";
import { useQueries, type UseQueryResult } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { commands, events, type ProjectScope } from "../bindings";
import { queryClient } from "../query";
import { queryKeys } from "../query/queryKeys";
import { applyCatalogEntries, readSessions } from "../query/localChatSessionQueries";
import { hydrateLocalChatSessionIndex, summarizeLocalChatSession } from "../query/localChatPersistence";
import {
  getConnectionGeneration,
  getSelectedProjectScope,
  siblingProjectScope,
  useConnectionGeneration,
  useSelectedProjectScope,
} from "../stores/projectSelection";
import { localChatSessionTaskId } from "../utils/localChatSessionGroups";

const EMPTY_IDS: ReadonlySet<string> = new Set();
const GC_TIME_MS = 5 * 60 * 1000;

export interface LocalChatProjectHistoryView {
  excludedIds: ReadonlySet<string>;
  completedIds: ReadonlySet<string>;
  /** A shown project's history has not been read yet. */
  isLoading: boolean;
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

export interface HistoryProject {
  projectId: string;
  projectPath: string | null;
}

interface ProjectExclusions {
  cached: ReadonlySet<string> | undefined;
  active: ReadonlySet<string> | undefined;
  full: ReadonlySet<string> | undefined;
}

export function projectChatVisibility(
  { cached, active, full }: ProjectExclusions,
  includeCompleted: boolean
): { excluded: ReadonlySet<string>; completed: ReadonlySet<string> } {
  const hidden = active ?? cached ?? EMPTY_IDS;
  if (!includeCompleted || !full)
    return { excluded: hidden, completed: EMPTY_IDS };

  return {
    excluded: full,
    completed: new Set([...hidden].filter((id) => !full.has(id))),
  };
}

function union(sets: readonly ReadonlySet<string>[]): ReadonlySet<string> {
  return new Set(sets.flatMap((set) => [...set]));
}

function readsOf(results: UseQueryResult<ReadonlySet<string>>[]) {
  return {
    data: results.map((result) => result.data),
    isLoading: results.some((result) => result.isPending),
    isError: results.some((result) => result.isError),
    isFetching: results.some((result) => result.isFetching),
  };
}

function isTaskChangeStale(
  owner: ProjectScope | null,
  { projectId, projectPath }: HistoryProject,
  taskId: string,
  completed: boolean
): boolean {
  const keys = queryKeys.localChatProjectHistory;
  const hidden =
    queryClient.getQueryData<ReadonlySet<string>>(keys.read(owner, projectId, false)) ??
    queryClient.getQueryData<ReadonlySet<string>>(keys.cachedExclusions(owner, projectId));

  return Object.values(readSessions(projectPath)).some(
    (s) => localChatSessionTaskId(summarizeLocalChatSession(s)) === taskId && (hidden?.has(s.id) ?? false) !== completed
  );
}

export function useLocalChatProjectHistory({
  projects, visible, includeCompleted,
}: { projects: readonly HistoryProject[]; visible: boolean; includeCompleted: boolean }): LocalChatProjectHistoryView {
  const scope = useSelectedProjectScope();
  const connection = useConnectionGeneration();
  const keys = queryKeys.localChatProjectHistory;

  const cached = useQueries({
    queries: projects.map(({ projectId }) => ({
      queryKey: keys.cachedExclusions(siblingProjectScope(scope, projectId), projectId),
      enabled: visible, staleTime: Infinity, gcTime: GC_TIME_MS, networkMode: "always" as const,
      queryFn: async (): Promise<ReadonlySet<string>> => {
        const result = await commands.loadCachedLocalChatProjectExclusions(projectId);
        return result.status === "ok" ? new Set(result.data) : EMPTY_IDS;
      },
    })),
    combine: readsOf,
  }, queryClient);

  const historyQueries = (completed: boolean) =>
    projects.map(({ projectId }) => ({
      queryKey: keys.read(siblingProjectScope(scope, projectId), projectId, completed),
      enabled: visible && (!completed || includeCompleted), staleTime: 0, gcTime: GC_TIME_MS,
      // An offline read fails and offers a retry instead of waiting unseen.
      networkMode: "always" as const,
      queryFn: () => readProjectHistory(connection, projectId, completed),
    }));
  const active = useQueries({ queries: historyQueries(false), combine: readsOf }, queryClient);
  const full = useQueries({ queries: historyQueries(true), combine: readsOf }, queryClient);

  const { excludedIds, completedIds } = useMemo(() => {
    const visibility = active.data.map((activeIds, index) =>
      projectChatVisibility(
        { cached: cached.data[index], active: activeIds, full: full.data[index] },
        includeCompleted
      )
    );

    return {
      excludedIds: union(visibility.map(({ excluded }) => excluded)),
      completedIds: union(visibility.map(({ completed }) => completed)),
    };
  }, [active.data, cached.data, full.data, includeCompleted]);

  const retry = useCallback(() => {
    for (const { projectId } of projects) {
      const queryKey = keys.read(siblingProjectScope(scope, projectId), projectId, includeCompleted);
      if (queryClient.getQueryState(queryKey)?.status === "error") void queryClient.refetchQueries({ queryKey, exact: true });
    }
  }, [includeCompleted, keys, projects, scope]);

  useEffect(() => {
    if (!projects.length || !visible) return;

    let disposed = false;
    const refreshes = new Map(
      projects.map((project) => {
        const owner = siblingProjectScope(scope, project.projectId);
        const refresh = createCoalescedRefresh(keys.reads(owner, project.projectId), () => disposed);
        return [project.projectId, { project, owner, refresh }] as const;
      })
    );

    const subscriptions = [
      listen<string>("websocket-state-changed", ({ payload }) => {
        if (payload !== "connected") return;
        for (const { refresh } of refreshes.values()) void refresh();
      }),
      events.taskChangedEvent.listen(({ payload }) => {
        const changed = refreshes.get(payload.scope.project_id);
        if (disposed || !payload.task || !changed || payload.scope.connection_id !== getSelectedProjectScope()?.connection_id) return;

        const completed = payload.task.completed_at != null;
        if (isTaskChangeStale(changed.owner, changed.project, payload.task_id, completed)) void changed.refresh();
      }),
    ].map((sub) => sub.catch(() => {
      console.warn("[LocalChatProjectHistory] listener_failed");
      return () => undefined;
    }));

    return () => {
      disposed = true;
      for (const sub of subscriptions) void sub.then((u) => { u(); });
    };
  }, [keys, projects, scope, visible]);

  const shown = includeCompleted ? full : active;
  return { excludedIds, completedIds, isLoading: visible && shown.isLoading, isError: shown.isError, isFetching: shown.isFetching, retry };
}

/**
 * A read outlives a switch to another project of the same account: returning to
 * the project joins it, and its rows name their own project.
 */
async function readProjectHistory(connection: number, projectId: string, includeCompleted: boolean): Promise<ReadonlySet<string>> {
  await hydrateLocalChatSessionIndex();
  const before = readSessions();
  const result = await commands.loadLocalChatProjectHistory(projectId, includeCompleted);
  if (result.status !== "ok") throw new Error("Could not load project chat history");
  if (connection !== getConnectionGeneration()) throw new Error("The account changed while loading project chat history");

  const current = readSessions();
  applyCatalogEntries(result.data.sessions.filter((s) => current[s.id] === before[s.id]).map((session) => ({ id: session.id, session })));
  return new Set(result.data.excludedIds);
}
