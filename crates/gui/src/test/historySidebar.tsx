import { useLocalChatHistory } from "../hooks/useLocalChatHistory";
import { LocalChatMiniPanel } from "../components/ChatWindow/LocalChatMiniPanel";
import { useHistorySidebarModel } from "../components/ChatWindow/useHistorySidebarModel";

const NO_OUTLINES = new Map<string, never[]>();
const NO_SESSIONS: string[] = [];
const ignore = () => undefined;

/** The chat sidebar wired as ChatWindowManager wires it, without the panes. */
export function HistorySidebar({
  onSelect = ignore,
}: {
  onSelect?: (sessionId: string) => void;
}) {
  const history = useLocalChatHistory();
  const sidebar = useHistorySidebarModel({
    visible: true,
    projects: history.shownProjects,
    isResolvingProject: history.isResolvingProject,
    sessionList: NO_SESSIONS,
    spawnOutlineToken: "",
    discoveredChildOutlines: NO_OUTLINES,
    sessionQuery: history.sessionQuery,
  });

  return (
    <LocalChatMiniPanel
      width={320}
      projects={sidebar.visibleHistoryProjects}
      activeSessionId=""
      searchQuery={history.sessionQuery}
      onSearchQueryChange={history.setSessionQuery}
      deleteError={null}
      projectWarning={history.projectGroupingWarning}
      isLoadingProjects={history.isLoadingProjects}
      onRetryProjects={history.retryProjects}
      nestedSessionIds={sidebar.nestedHistoryIds}
      completedSessionIds={sidebar.completedHistoryIds}
      hiddenCompletedCount={sidebar.hiddenCompletedCount}
      showCompleted={sidebar.showCompletedHistory}
      onShowCompletedChange={sidebar.setShowCompletedHistory}
      runLocation={sidebar.runLocation}
      onRunLocationChange={sidebar.setRunLocation}
      historyLoad={sidebar.historyLoad}
      spawnOutlineBySessionId={sidebar.spawnOutlineBySessionId}
      onSelect={onSelect}
      onDelete={ignore}
    />
  );
}

export const shownChats = () =>
  [...document.querySelectorAll<HTMLElement>("[data-history-session]")].map(
    (row) => row.dataset.historySession ?? ""
  );
