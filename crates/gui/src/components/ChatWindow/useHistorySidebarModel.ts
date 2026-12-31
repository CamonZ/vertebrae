import { useCallback, useMemo, useState } from "react";
import type { RunLocation } from "../../hooks/useRunLocations";
import { useSelectedProjectScope } from "../../stores/projectSelection";
import { useChatStore } from "../../stores/chatStore";
import { useSessionCatalogLoad } from "../../query/localChatSessionQueries";
import { useLocalChatProjectHistory } from "../../hooks/useLocalChatProjectHistory";
import {
  filterLocalChatSessionGroups,
  groupLocalChatSessionsByTicket,
  type LocalChatSessionGroup,
} from "../../utils/localChatSessionGroups";
import {
  buildHistoryChildOutlines,
  buildSessionChildOutline,
  type SpawnOutlineItem,
} from "./sessionListUtils";

/** Load state of the shown projects' history read, for the sidebar. */
export interface HistoryLoadState {
  /** No answer yet, so an empty list is not known to be empty. */
  isLoading: boolean;
  isError: boolean;
  isFetching: boolean;
  retry: () => void;
}

/** Locations belong to one account, so another connection starts unfiltered. */
function useRunLocationFilter() {
  const connectionId = useSelectedProjectScope()?.connection_id ?? null;
  const [filter, setFilter] = useState<{ connectionId: string | null; location: RunLocation | null } | null>(null);

  const setLocation = useCallback(
    (location: RunLocation | null) => { setFilter({ connectionId, location }); },
    [connectionId]
  );

  const location = filter?.connectionId === connectionId ? filter.location : null;
  return [location, setLocation] as const;
}

/**
 * The maximized sidebar's view of the shown projects: catalog-filtered rows,
 * their child outlines and the completed-chat preference.
 */
export function useHistorySidebarModel({
  visible,
  projects,
  isResolvingProject = false,
  sessionList,
  spawnOutlineToken,
  discoveredChildOutlines,
  sessionQuery,
}: {
  visible: boolean;
  projects: readonly LocalChatSessionGroup[];
  isResolvingProject?: boolean;
  sessionList: string[];
  /** Changes when an open session's agent tool calls change. */
  spawnOutlineToken: string;
  discoveredChildOutlines: ReadonlyMap<string, SpawnOutlineItem[]>;
  sessionQuery: string;
}) {
  // Sidebar-only, mount-scoped preference. Filtering never closes a pane or
  // stops runtime work.
  const [showCompletedHistory, setShowCompletedHistory] = useState(false);
  const [runLocation, setRunLocation] = useRunLocationFilter();
  const historyProjects = useMemo(
    () =>
      projects.flatMap(({ projectId, projectPath }) =>
        projectId ? [{ projectId, projectPath }] : []
      ),
    [projects]
  );
  const history = useLocalChatProjectHistory({
    projects: historyProjects,
    visible,
    includeCompleted: showCompletedHistory,
  });
  const { excludedIds } = history;
  const catalog = useSessionCatalogLoad(visible);

  const visibleHistoryProjects = useMemo(() => {
    const shown = (session: { id: string }) => !excludedIds.has(session.id);

    return projects.map((project) => ({
      ...project,
      sessions: project.sessions.filter(shown),
      ...(project.allSessions && {
        allSessions: project.allSessions.filter(shown),
      }),
    }));
  }, [projects, excludedIds]);

  const hiddenProjects = useMemo(
    () =>
      projects.map((project) => ({
        ...project,
        sessions: project.sessions.filter((session) =>
          excludedIds.has(session.id)
        ),
        allSessions: undefined,
      })),
    [projects, excludedIds]
  );
  const hiddenSessions = useMemo(
    () => hiddenProjects.flatMap((project) => project.sessions),
    [hiddenProjects]
  );
  const hiddenCompletedCount = useMemo(
    () =>
      filterLocalChatSessionGroups(hiddenProjects, sessionQuery).flatMap(
        (group) => group.sessions
      ).length,
    [hiddenProjects, sessionQuery]
  );
  const hiddenThreads = useMemo(
    () =>
      new Set(
        hiddenSessions.flatMap((session) =>
          session.providerResumeId
            ? [`${session.harness}:${session.providerResumeId}`]
            : []
        )
      ),
    [hiddenSessions]
  );

  const historyChildOutlines = useMemo(
    () => buildHistoryChildOutlines(
        visibleHistoryProjects.flatMap((project) => project.sessions)
      ),
    [visibleHistoryProjects]
  );

  const spawnOutlineBySessionId = useMemo(() => {
    const outlines = new Map(historyChildOutlines);
    for (const sessionId of sessionList) {
      const session = useChatStore.getState().sessions[sessionId];
      if (!session) continue;
      outlines.set(
        session.id,
        buildSessionChildOutline(
          session,
          discoveredChildOutlines.get(session.id) ?? [],
          historyChildOutlines.get(session.id) ?? [],
          hiddenThreads
        )
      );
    }
    return outlines;
    // Intentionally keyed by top-level agent tool-call inputs only; assistant
    // streaming text should not re-render the mini-panel outline.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    sessionList,
    spawnOutlineToken,
    discoveredChildOutlines,
    hiddenThreads,
    historyChildOutlines,
  ]);

  const childProviderThreadIds = useMemo(
    () =>
      new Set(
        [...spawnOutlineBySessionId.values()].flatMap((outline) =>
          outline.flatMap((spawn) => (spawn.threadId ? [spawn.threadId] : []))
        )
      ),
    [spawnOutlineBySessionId]
  );

  const nestedHistoryIds = useMemo(
    () =>
      new Set(
        [...historyChildOutlines.values()].flatMap((outline) =>
          outline.flatMap((row) => (row.sessionId ? [row.sessionId] : []))
        )
      ),
    [historyChildOutlines]
  );

  const matchingHistorySessions = useMemo(
    () =>
      filterLocalChatSessionGroups(
        visibleHistoryProjects,
        sessionQuery,
        childProviderThreadIds,
        nestedHistoryIds
      ).flatMap((project) =>
        groupLocalChatSessionsByTicket(project.sessions).flatMap(
          (group) => group.sessions
        )
      ),
    [
      visibleHistoryProjects,
      sessionQuery,
      childProviderThreadIds,
      nestedHistoryIds,
    ]
  );

  const isLoading = isResolvingProject || catalog.isLoading || history.isLoading;
  const isError = catalog.isError || history.isError;
  const { isFetching, retry: retryHistory } = history;
  const { retry: retryCatalog } = catalog;
  const historyLoad: HistoryLoadState = useMemo(
    () => ({
      isLoading,
      isError,
      isFetching,
      retry: () => {
        retryCatalog();
        retryHistory();
      },
    }),
    [isLoading, isError, isFetching, retryCatalog, retryHistory]
  );

  return {
    visibleHistoryProjects,
    spawnOutlineBySessionId,
    childProviderThreadIds,
    nestedHistoryIds,
    matchingHistorySessions,
    completedHistoryIds: history.completedIds,
    hiddenCompletedCount: showCompletedHistory ? 0 : hiddenCompletedCount,
    showCompletedHistory,
    setShowCompletedHistory,
    runLocation,
    setRunLocation,
    historyLoad,
  };
}
