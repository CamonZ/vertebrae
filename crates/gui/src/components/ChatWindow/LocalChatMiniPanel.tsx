import { paneAttributes } from "../../panes/paneAttributes";
import { memo, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PanelMotionProps } from "../../hooks/usePanelExitTransition";
import { locationChoices, type RunLocation } from "../../hooks/useRunLocations";
import type { ThinkingIndicatorStyle } from "../../stores/preferencesStore";
import { siblingProjectScope, useSelectedProjectScope } from "../../stores/projectSelection";
import {
  filterLocalChatSessionGroups,
  type LocalChatRunRow,
  normalizeLocalChatSessionQuery,
  type LocalChatSessionGroup,
} from "../../utils/localChatSessionGroups";
import { OverflowMenu } from "../molecules/OverflowMenu";
import { SearchInput } from "../molecules/SearchInput";
import { focusHistoryRow, historyRowButtons, type RevealedSession } from "./historyReveal";
import { ProjectHistorySection, type ProjectHistoryStatus } from "./ProjectHistorySection";
import { NoRunsAtLocation, RunLocationBar, runLocationItems } from "./RunLocationFilter";
import { RetryAlert } from "./RetryAlert";
import type { LocalChatSessionActivity } from "./SessionHistoryRow";
import type { SpawnOutlineItem } from "./sessionListUtils";
import type { HistoryLoadState } from "./useHistorySidebarModel";

export interface LocalChatMiniPanelProps {
  width: number;
  motion?: PanelMotionProps;
  activeSessionId: string;
  activeRunId?: string | null;
  activeProviderThreadId?: string | null | undefined;
  searchQuery: string;
  onSearchQueryChange: (query: string) => void;
  projects: readonly LocalChatSessionGroup[];
  allProjects?: boolean;
  revealSession?: RevealedSession | null;
  deleteError: string | null;
  projectWarning: string | null;
  isLoadingProjects?: boolean;
  onRetryProjects?: () => void;
  excludedProviderThreadIds?: ReadonlySet<string>;
  nestedSessionIds?: ReadonlySet<string>;
  completedSessionIds?: ReadonlySet<string>;
  hiddenCompletedCount?: number;
  showCompleted: boolean;
  onShowCompletedChange: (show: boolean) => void;
  /** Shows only the runs executing here; chats belong to this computer. */
  runLocation: RunLocation | null;
  onRunLocationChange: (location: RunLocation | null) => void;
  historyLoad?: HistoryLoadState;
  spawnOutlineBySessionId: Map<string, SpawnOutlineItem[]>;
  activityBySessionId?: ReadonlyMap<string, LocalChatSessionActivity>;
  thinkingIndicatorStyle?: ThinkingIndicatorStyle;
  onSelect: (sessionId: string) => void | Promise<void>;
  onSelectAgent?: ((parentSessionId: string, agent: SpawnOutlineItem) => void | Promise<void>) | undefined;
  onDelete: (sessionId: string) => void | Promise<void>;
  onSelectRun?: (run: LocalChatRunRow) => void;
}

const NO_STATUSES: ReadonlyMap<string, ProjectHistoryStatus> = new Map();

function useProjectStatuses() {
  const [statuses, setStatuses] = useState(NO_STATUSES);

  const reportStatus = useCallback((projectId: string, status: ProjectHistoryStatus | null) => {
    setStatuses((current) => {
      const next = new Map(current);
      if (status) next.set(projectId, status);
      else next.delete(projectId);
      return next;
    });
  }, []);

  return { statuses: useMemo(() => [...statuses.values()], [statuses]), reportStatus };
}

function useExpandedTickets() {
  const [expandedTickets, setExpandedTickets] = useState<ReadonlySet<string>>(() => new Set());

  const toggleTicket = useCallback((key: string) => {
    setExpandedTickets((current) => {
      const next = new Set(current);
      if (!next.delete(key)) next.add(key);
      return next;
    });
  }, []);

  const expandTickets = useCallback((keys: readonly string[]) => {
    setExpandedTickets((current) => (keys.every((key) => current.has(key)) ? current : new Set([...current, ...keys])));
  }, []);

  return { expandedTickets, toggleTicket, expandTickets };
}

export const LocalChatMiniPanel = memo(function LocalChatMiniPanel({
  width,
  motion,
  activeSessionId,
  activeRunId,
  activeProviderThreadId,
  searchQuery,
  onSearchQueryChange,
  projects,
  allProjects = false,
  revealSession,
  deleteError,
  projectWarning,
  isLoadingProjects = false,
  onRetryProjects,
  excludedProviderThreadIds,
  nestedSessionIds,
  completedSessionIds,
  hiddenCompletedCount = 0,
  showCompleted,
  onShowCompletedChange: setShowCompleted,
  runLocation,
  onRunLocationChange: setRunLocation,
  historyLoad,
  spawnOutlineBySessionId,
  activityBySessionId,
  thinkingIndicatorStyle = "shimmer",
  onSelect,
  onSelectAgent,
  onDelete,
  onSelectRun,
}: LocalChatMiniPanelProps) {
  const searchInputRef = useRef<HTMLInputElement>(null);

  const revealPreference = useRef(revealSession);
  useEffect(() => {
    if (!revealSession || revealPreference.current === revealSession) return;
    revealPreference.current = revealSession;
    setShowCompleted(true);
    setRunLocation(null);
  }, [revealSession, setShowCompleted, setRunLocation]);

  const selectedScope = useSelectedProjectScope();
  const sections = useMemo(
    () =>
      projects.map((project) => ({
        project,
        scope: allProjects ? siblingProjectScope(selectedScope, project.projectId) : undefined,
        sessions: runLocation
          ? []
          : filterLocalChatSessionGroups([project], searchQuery, excludedProviderThreadIds, nestedSessionIds).flatMap(
              (group) => group.allSessions ?? group.sessions
            ),
      })),
    [runLocation, allProjects, projects, selectedScope, searchQuery, excludedProviderThreadIds, nestedSessionIds]
  );
  const sessionItems = useMemo(() => sections.flatMap((section) => section.sessions), [sections]);

  const { statuses, reportStatus } = useProjectStatuses();
  const { expandedTickets, toggleTicket, expandTickets } = useExpandedTickets();

  const listRef = useRef<HTMLDivElement>(null);
  const [keyboardSessionId, setKeyboardSessionId] = useState<string | null>(activeSessionId);
  const hasSearchQuery = normalizeLocalChatSessionQuery(searchQuery) !== "";

  useEffect(() => {
    if (sessionItems.length === 0) { setKeyboardSessionId(null); return; }
    if (sessionItems.some((s) => s.id === keyboardSessionId)) return;
    setKeyboardSessionId(sessionItems.find((s) => s.id === activeSessionId)?.id ?? sessionItems[0].id);
  }, [activeSessionId, keyboardSessionId, sessionItems]);

  const handleHistoryKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLElement>) => {
      const target = event.target as HTMLElement;
      const isSearch = target.closest("[data-mini-history-search]") !== null;
      if (target.closest("[data-mini-delete], [data-mini-history-toggle], .hc-mini-history-agent, .conversation-associations"))
        return;
      if (isSearch && event.key !== "ArrowDown" && event.key !== "ArrowUp") return;

      const visible = historyRowButtons(listRef.current);
      if (visible.length === 0) return;

      const sessionIdAt = (index: number) => visible[index].dataset.historySession ?? "";
      const cursorId = isSearch ? activeSessionId : keyboardSessionId;
      const foundIdx = visible.findIndex((button) => button.dataset.historySession === cursorId);
      const curIdx = Math.max(0, foundIdx);
      let nextIdx: number | null = null;
      if (event.key === "ArrowDown") nextIdx = isSearch && foundIdx < 0 ? 0 : Math.min(visible.length - 1, curIdx + 1);
      else if (event.key === "ArrowUp") nextIdx = isSearch && foundIdx < 0 ? visible.length - 1 : Math.max(0, curIdx - 1);
      else if (!isSearch && event.key === "Home") nextIdx = 0;
      else if (!isSearch && event.key === "End") nextIdx = visible.length - 1;

      if (nextIdx !== null) {
        event.preventDefault();
        setKeyboardSessionId(sessionIdAt(nextIdx));

        if (isSearch) void onSelect(sessionIdAt(nextIdx));
        else focusHistoryRow(visible[nextIdx]);
        return;
      }
      if (event.key !== "Enter" && event.key !== " ") return;
      event.preventDefault();
      void onSelect(keyboardSessionId ?? sessionIdAt(0));
    },
    [activeSessionId, keyboardSessionId, onSelect]
  );

  const isLoading = statuses.some((status) => status.isLoading);
  const showsRuns = statuses.some((status) => status.runCount > 0 || status.isError);
  const hasMoreRuns = statuses.some((status) => status.hasMore);
  const locations = useMemo(() => locationChoices(statuses.flatMap((status) => status.locations)), [statuses]);
  const lacksLocatedRuns = runLocation !== null && !showsRuns && !isLoading;
  const isLoadingChats = !runLocation && !!historyLoad?.isLoading && !sessionItems.length;
  const hasSessions = projects.some((project) => project.sessions.length > 0);
  const totalHiddenCompleted = statuses.reduce((total, status) => total + status.hiddenCompletedCount, hiddenCompletedCount);
  // Only a finished, successful read can say that a project has no chats.
  const lacksProjects = projectWarning !== null && (allProjects || !projects.some((project) => project.projectId));
  const isUnconfirmed = isLoadingChats || !!historyLoad?.isError || lacksProjects;
  const isFilteredOut = totalHiddenCompleted > 0 || (hasSearchQuery && hasSessions);
  const isEmpty = !runLocation && sessionItems.length === 0 && !showsRuns && !isLoading && (isFilteredOut || !isUnconfirmed);
  const chatsLabel = allProjects ? "All projects chats" : projects.length ? `${projects[0].label} chats` : "Project chats";

  return (
    <aside
      {...paneAttributes("chat-history")}
      data-testid="local-chat-mini-panel"
      data-sidebar-width={width}
      aria-label="Local chat threads for active pane"
      className="hc-mini-history"
      {...motion}
      style={{ width: `${String(width)}px`, "--panel-width": width } as CSSProperties}
      onKeyDown={handleHistoryKeyDown}
    >
      <section className="hc-mini-history-sessions" aria-label={chatsLabel}>
        <div className="hc-mini-history-head">
          <label className="sr-only" htmlFor="local-chat-session-search">Search chats</label>
          <div data-mini-history-search className="hc-mini-history-search" onClick={() => searchInputRef.current?.focus()}>
            <SearchInput
              ref={searchInputRef}
              id="local-chat-session-search"
              value={searchQuery}
              onChange={onSearchQueryChange}
              debounceMs={0}
              placeholder="Search chats…"
              aria-label="Search local chats"
              data-testid="local-chat-session-search"
            />
          </div>
          <div className="hc-mini-history-filters" data-mini-history-toggle>
            <OverflowMenu
              label="Chat list filters"
              testId="local-chat-filters"
              items={[
                { key: "show-completed", label: "Show completed", checked: showCompleted, onSelect: () => { setShowCompleted(!showCompleted); }, testId: "local-chat-show-completed" },
                ...runLocationItems(locations, runLocation, setRunLocation),
              ]}
            />
          </div>
        </div>

        {runLocation && <RunLocationBar location={runLocation} onClear={() => { setRunLocation(null); }} />}

        <div data-testid="local-chat-history-drawer" className="hc-mini-history-body">
          {deleteError && <div role="alert" className="hc-mini-history-error">{deleteError}</div>}
          {projectWarning &&
            (onRetryProjects ? (
              <RetryAlert message={projectWarning} buttonLabel="Retry saved projects" disabled={isLoadingProjects} onRetry={onRetryProjects} />
            ) : (
              <div role="alert" className="hc-mini-history-error">{projectWarning}</div>
            ))}
          {historyLoad?.isError && <RetryAlert message="Could not refresh chat history." buttonLabel="Retry chat history" disabled={historyLoad.isFetching} onRetry={historyLoad.retry} />}
          {isLoadingChats && !isEmpty && <div role="status" className="hc-mini-history-empty">Loading chat history…</div>}
          {isLoading && !isLoadingChats && (!allProjects || !sessionItems.length) && <div role="status" className="hc-mini-history-empty">Loading run history…</div>}

          {isEmpty && (
            <div className="hc-mini-history-empty" data-testid={hasSearchQuery && hasSessions ? "local-chat-history-no-results" : "local-chat-history-empty"} role="status" aria-live="polite">
              {totalHiddenCompleted > 0 ? (
                <>
                  No active chats{hasSearchQuery ? " match your search" : ""}.
                  <button type="button" data-mini-history-toggle onClick={() => { setShowCompleted(true); }}>Show completed</button>
                </>
              ) : hasSearchQuery && hasSessions ? (
                `No local chats match “${searchQuery.trim()}”.`
              ) : (
                "No local chats yet."
              )}
            </div>
          )}

          {lacksLocatedRuns && (
            <NoRunsAtLocation
              location={runLocation}
              hasMore={hasMoreRuns}
              onShowCompleted={showCompleted ? undefined : () => { setShowCompleted(true); }}
            />
          )}

          <div ref={listRef} className="hc-mini-history-list" data-testid="local-chat-history-scroll-region" hidden={isEmpty || (lacksLocatedRuns && !hasMoreRuns)}>
            {sections.map(({ project, scope, sessions }) => (
              <ProjectHistorySection
                key={project.id}
                project={project}
                sessions={sessions}
                scope={scope}
                projectLabel={allProjects ? project.label : null}
                activeSessionId={activeSessionId}
                activeRunId={activeRunId}
                activeProviderThreadId={activeProviderThreadId}
                searchQuery={searchQuery}
                showCompleted={showCompleted}
                runLocation={runLocation}
                completedSessionIds={completedSessionIds}
                revealSession={revealSession}
                expandedTickets={expandedTickets}
                spawnOutlineBySessionId={spawnOutlineBySessionId}
                activityBySessionId={activityBySessionId}
                thinkingIndicatorStyle={thinkingIndicatorStyle}
                onToggleTicket={toggleTicket}
                onExpandTickets={expandTickets}
                onStatusChange={reportStatus}
                onFocusSession={setKeyboardSessionId}
                onSelect={onSelect}
                onSelectAgent={onSelectAgent}
                onDelete={onDelete}
                onSelectRun={onSelectRun}
              />
            ))}
          </div>
        </div>
      </section>
    </aside>
  );
});
