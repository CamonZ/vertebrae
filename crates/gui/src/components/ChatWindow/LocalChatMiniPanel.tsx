import { useChatAttention } from "../../hooks/useChatAttention";
import { ChatAttentionDot } from "./ChatAttentionDot";
import { CatalogSaveWarning } from "./CatalogSaveWarning";
import type { PanelMotionProps } from "../../hooks/usePanelExitTransition";
import {
  memo,
  type CSSProperties,
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from "react";
import type { KeyboardEvent as ReactKeyboardEvent } from "react";
import type { LocalChatSessionSummary } from "../../utils/localChatPersistence";
import type { LocalChatHarnessKind } from "../../bindings";
import type { ThinkingIndicatorStyle } from "../../stores/uiStore";
import {
  filterLocalChatSessionGroups,
  groupLocalChatSessionsByHierarchy,
  flattenLocalChatTicketGroups,
  type LocalChatTicketGroup,
  type LocalChatRunRow,
  localChatSessionDisplayTitle,
  normalizeLocalChatSessionQuery,
  type LocalChatSessionGroup,
} from "../../utils/localChatSessionGroups";
import { formatRelative } from "../../utils/formatRelative";
import { harnessDisplayName } from "./chatHelpers";
import { OverflowMenu } from "../molecules/OverflowMenu";
import { SearchInput } from "../molecules/SearchInput";
import { scrollToSpawn, type SpawnOutlineItem } from "./sessionListUtils";
import { SessionGroupList } from "./SessionGroupList";
import { SessionDeleteButton } from "./SessionDeleteButton";
import { ConversationAssociations } from "./ConversationAssociations";
import { ThinkingIndicator } from "./ThinkingIndicator";
import { RunHistoryRow } from "./run/RunHistoryRow";
import type { HistoryLoadState } from "./useHistorySidebarModel";
import { useHistoryRuns } from "../../hooks/useHistoryRuns";

export type LocalChatSessionActivity = "thinking" | "compacting" | "stopping";

interface LocalChatMiniPanelProps {
  width: number;
  motion?: PanelMotionProps;
  activeSessionId: string;
  /** Run shown in the active pane, highlighted among run rows. */
  activeRunId?: string | null;
  activeProviderThreadId?: string | null;
  searchQuery: string;
  onSearchQueryChange: (query: string) => void;
  selectedProjectId: string | null;
  onSelectProject: (projectId: string) => void;
  revealSession?: { sessionId: string; revision: number } | null;
  deleteError: string | null;
  projectWarning: string | null;
  sessionGroups: LocalChatSessionGroup[];
  excludedProviderThreadIds?: ReadonlySet<string>;
  nestedSessionIds?: ReadonlySet<string>;
  /** Shown rows linked to completed tasks. */
  completedSessionIds?: ReadonlySet<string>;
  /** Matching chats hidden because their task is completed. */
  hiddenCompletedCount?: number;
  /** Whether completed chats and runs are shown. */
  showCompleted: boolean;
  onShowCompletedChange: (show: boolean) => void;
  /** Selected project's chat history read. */
  historyLoad?: HistoryLoadState;
  spawnOutlineBySessionId: Map<string, SpawnOutlineItem[]>;
  /** Runtime-only activity keyed by session; absent rows show their harness. */
  activityBySessionId?: ReadonlyMap<string, LocalChatSessionActivity>;
  /** Current user-selected waiting indicator style. */
  thinkingIndicatorStyle?: ThinkingIndicatorStyle;
  onSelect: (sessionId: string) => void | Promise<void>;
  /** ⌘-click or ⌥↵: open the session as a new tab after the active one. */
  onOpenInNewTab?: (sessionId: string) => void | Promise<void>;
  onSelectAgent?: (
    parentSessionId: string,
    agent: SpawnOutlineItem
  ) => void | Promise<void>;
  onStartProjectChat?: (group: LocalChatSessionGroup) => void | Promise<void>;
  onDelete: (sessionId: string) => void | Promise<void>;
  /** Open a TaskRun row in the active pane; enables run rows. */
  onSelectRun?: (run: LocalChatRunRow) => void;
  /** Open a run scrolled to one of its step executions. */
  onSelectRunStep?: (run: LocalChatRunRow, executionId: string) => void;
}

/**
 * Compact session-list column shown beside the chat in maximized mode.
 * Owns its own keyboard navigation (up/down/home/end/enter) over the flattened
 * session list.
 */
export const LocalChatMiniPanel = memo(function LocalChatMiniPanel({
  width,
  motion,
  activeSessionId,
  activeRunId,
  activeProviderThreadId,
  searchQuery,
  onSearchQueryChange,
  selectedProjectId,
  onSelectProject,
  revealSession,
  deleteError,
  projectWarning,
  sessionGroups,
  excludedProviderThreadIds,
  nestedSessionIds,
  completedSessionIds,
  hiddenCompletedCount = 0,
  showCompleted,
  onShowCompletedChange: setShowCompleted,
  historyLoad,
  spawnOutlineBySessionId,
  activityBySessionId,
  thinkingIndicatorStyle = "shimmer",
  onSelect,
  onOpenInNewTab,
  onSelectAgent,
  onStartProjectChat,
  onDelete,
  onSelectRun,
  onSelectRunStep,
}: LocalChatMiniPanelProps) {
  const [projectsExpanded, setProjectsExpanded] = useState(true);
  const projectListId = useId();
  const selectedProjectButtonRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    selectedProjectButtonRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [selectedProjectId, projectsExpanded]);

  const searchInputRef = useRef<HTMLInputElement>(null);
  const selectedProject = sessionGroups.find(
    (group) => group.id === selectedProjectId
  );

  // An explicit reveal opts back into completed history.
  const revealPreference = useRef(revealSession);
  useEffect(() => {
    if (!revealSession || revealPreference.current === revealSession) return;
    revealPreference.current = revealSession;
    setShowCompleted(true);
  }, [revealSession, setShowCompleted]);

  const matchingGroups = useMemo(
    () =>
      filterLocalChatSessionGroups(
        selectedProject ? [selectedProject] : [],
        searchQuery,
        excludedProviderThreadIds,
        nestedSessionIds
      ),
    [selectedProject, searchQuery, excludedProviderThreadIds, nestedSessionIds]
  );

  const sessionItems = useMemo(
    () =>
      matchingGroups.flatMap((group) => group.allSessions ?? group.sessions),
    [matchingGroups]
  );

  const historyRuns = useHistoryRuns({
    enabled: !!onSelectRun && !!(selectedProject?.isCurrentProject || selectedProject?.projectId),
    backgroundProjectId: selectedProject?.isCurrentProject ? null : selectedProject?.projectId,
    showCompleted,
    searchQuery,
  });

  const ticketGroups = useMemo(
    () =>
      groupLocalChatSessionsByHierarchy(
        sessionItems,
        historyRuns.tasksById,
        historyRuns.rows
      ),
    [sessionItems, historyRuns.rows, historyRuns.tasksById]
  );

  const groupedSessionIds = useMemo(() => {
    const flattenedGroups = flattenLocalChatTicketGroups(ticketGroups);
    const entityGroups = flattenedGroups.filter((group) => group.ticketId);
    const groupedSessions = entityGroups.flatMap((group) => group.sessions);
    const sessionIds = groupedSessions.map((session) => session.id);

    return new Set(sessionIds);
  }, [ticketGroups]);

  // Accordion preferences live only for this mounted sidebar, keyed by project + ticket.
  const [expandedTickets, setExpandedTickets] = useState<Set<string>>(
    () => new Set()
  );

  const ticketKey = useCallback(
    (id: string) => `${selectedProjectId}:${id}`,
    [selectedProjectId]
  );

  const toggleTicket = useCallback(
    (id: string) => {
      setExpandedTickets((current) => {
        const next = new Set(current);
        const key = ticketKey(id);

        if (next.has(key)) next.delete(key);
        else next.add(key);

        return next;
      });
    },
    [ticketKey]
  );

  const sessionButtonRefs = useRef(new Map<string, HTMLButtonElement>());
  const [keyboardSessionId, setKeyboardSessionId] = useState<string | null>(
    activeSessionId
  );
  const hasSearchQuery = normalizeLocalChatSessionQuery(searchQuery) !== "";
  const [startingProjectId, setStartingProjectId] = useState<string | null>(
    null
  );

  // A previous reveal must not reopen a group when the sidebar mounts again.
  const handledReveal = useRef(revealSession);
  const revealedGroupPath = useRef<string | null>(null);

  useEffect(() => {
    if (
      !revealSession ||
      (handledReveal.current === revealSession &&
        revealedGroupPath.current === null)
    )
      return;

    const pathToSession = (
      groups: LocalChatTicketGroup[]
    ): LocalChatTicketGroup[] => {
      for (const group of groups) {
        if (
          group.sessions.some(
            (session) => session.id === revealSession.sessionId
          )
        )
          return [group];

        const children = pathToSession(group.children ?? []);

        if (children.length) return [group, ...children];
      }

      return [];
    };
    const path = pathToSession(ticketGroups);

    if (!path.length) return;

    const pathIds = path.map((group) => group.id);
    const signature = JSON.stringify(pathIds);
    if (
      handledReveal.current === revealSession &&
      revealedGroupPath.current === signature
    )
      return;

    handledReveal.current = revealSession;
    revealedGroupPath.current = signature;
    const pathKeys = pathIds.map(ticketKey);

    setExpandedTickets((current) => new Set([...current, ...pathKeys]));
  }, [revealSession, ticketGroups, ticketKey]);

  // Expand the ticket path to the run shown in the active pane.
  useEffect(() => {
    if (!activeRunId) return;

    const pathToRun = (
      groups: LocalChatTicketGroup[]
    ): LocalChatTicketGroup[] => {
      for (const group of groups) {
        if (group.runs?.some((run) => run.id === activeRunId)) return [group];
        const children = pathToRun(group.children ?? []);
        if (children.length) return [group, ...children];
      }
      return [];
    };
    const keys = pathToRun(ticketGroups).map((group) => ticketKey(group.id));
    if (!keys.length) return;

    setExpandedTickets((current) =>
      keys.every((key) => current.has(key))
        ? current
        : new Set([...current, ...keys])
    );
  }, [activeRunId, ticketGroups, ticketKey]);

  // Group data can change while a shortcut waits for its row to mount.
  // Once scrolled, subsequent history updates leave the viewport alone.
  const scrolledReveal = useRef(revealSession);
  useEffect(() => {
    if (!revealSession || scrolledReveal.current === revealSession) return;

    const frame = requestAnimationFrame(() => {
      const button = sessionButtonRefs.current.get(revealSession.sessionId);
      if (!button) return;

      scrolledReveal.current = revealSession;
      button.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    });

    return () => cancelAnimationFrame(frame);
  }, [revealSession, ticketGroups, expandedTickets]);

  const focusSearchInput = useCallback(() => {
    searchInputRef.current?.focus();
  }, []);

  useEffect(() => {
    if (sessionItems.length === 0) {
      setKeyboardSessionId(null);

      return;
    }

    if (sessionItems.some((session) => session.id === keyboardSessionId)) {
      return;
    }

    const activeSession = sessionItems.find(
      (session) => session.id === activeSessionId
    );

    setKeyboardSessionId(activeSession?.id ?? sessionItems[0].id);
  }, [activeSessionId, keyboardSessionId, sessionItems]);

  const focusHistorySession = useCallback((sessionId: string) => {
    setKeyboardSessionId(sessionId);

    const button = sessionButtonRefs.current.get(sessionId);

    button?.focus();
    button?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, []);

  const handleHistoryKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLElement>) => {
      const target = event.target as HTMLElement;
      const isSearchTarget =
        target.closest("[data-mini-history-search]") !== null;

      if (
        target.closest(
          "[data-mini-projects-toggle], [data-mini-delete], [data-mini-history-toggle], [data-mini-project-chat], [data-mini-project-select], .hc-mini-history-agent, .conversation-associations"
        )
      ) {
        return;
      }

      if (
        isSearchTarget &&
        event.key !== "ArrowDown" &&
        event.key !== "ArrowUp"
      ) {
        return;
      }

      const visibleSessions = (
        groups: LocalChatTicketGroup[]
      ): LocalChatSessionSummary[] =>
        groups.flatMap((group) =>
          !hasSearchQuery &&
          group.ticketId &&
          !expandedTickets.has(ticketKey(group.id))
            ? []
            : [...visibleSessions(group.children ?? []), ...group.sessions]
        );
      const sessionItems = visibleSessions(ticketGroups);

      if (sessionItems.length === 0) return;

      const navigationSessionId = isSearchTarget
        ? activeSessionId
        : keyboardSessionId;
      const foundCurrentIndex = sessionItems.findIndex(
        (session) => session.id === navigationSessionId
      );
      const currentIndex = Math.max(0, foundCurrentIndex);
      let nextIndex: number | null = null;

      if (event.key === "ArrowDown") {
        nextIndex =
          isSearchTarget && foundCurrentIndex < 0
            ? 0
            : Math.min(sessionItems.length - 1, currentIndex + 1);
      } else if (event.key === "ArrowUp") {
        nextIndex =
          isSearchTarget && foundCurrentIndex < 0
            ? sessionItems.length - 1
            : Math.max(0, currentIndex - 1);
      } else if (!isSearchTarget && event.key === "Home") {
        nextIndex = 0;
      } else if (!isSearchTarget && event.key === "End") {
        nextIndex = sessionItems.length - 1;
      }

      if (nextIndex !== null) {
        event.preventDefault();
        const nextSessionId = sessionItems[nextIndex].id;

        if (isSearchTarget) {
          setKeyboardSessionId(nextSessionId);
          void onSelect(nextSessionId);
        } else {
          focusHistorySession(nextSessionId);
        }

        return;
      }

      if (event.key !== "Enter" && event.key !== " ") return;

      event.preventDefault();
      const selectedSessionId =
        keyboardSessionId ??
        sessionItems.find((session) => session.id === activeSessionId)?.id ??
        sessionItems[0].id;

      if (event.key === "Enter" && event.altKey && onOpenInNewTab) {
        void onOpenInNewTab(selectedSessionId);
        return;
      }
      onSelect(selectedSessionId);
    },
    [
      activeSessionId,
      focusHistorySession,
      keyboardSessionId,
      onOpenInNewTab,
      onSelect,
      ticketGroups,
      hasSearchQuery,
      expandedTickets,
      ticketKey,
    ]
  );

  return (
    <aside
      data-testid="local-chat-mini-panel"
      data-sidebar-width={width}
      aria-label="Local chat threads for active pane"
      className="hc-mini-history"
      {...motion}
      style={{ width: `${width}px`, "--panel-width": width } as CSSProperties}
      tabIndex={-1}
      onKeyDown={handleHistoryKeyDown}
    >
      <section
        className="hc-mini-history-projects"
        data-collapsed={!projectsExpanded || undefined}
        aria-label="Chat projects"
      >
        <h2 className="hc-mini-history-head">
          <button
            type="button"
            className="hc-mini-history-projects-toggle"
            data-mini-projects-toggle
            aria-label="Projects"
            aria-expanded={projectsExpanded}
            aria-controls={projectListId}
            aria-describedby={
              !projectsExpanded && selectedProject
                ? `${projectListId}-selection`
                : undefined
            }
            onClick={() => setProjectsExpanded((expanded) => !expanded)}
          >
            <span aria-hidden="true">{projectsExpanded ? "▾" : "▸"}</span>
            <span>Projects</span>
            {!projectsExpanded && selectedProject && (
              <span
                id={`${projectListId}-selection`}
                className="hc-mini-history-project-label"
                title={selectedProject.label}
              >
                {selectedProject.label}
              </span>
            )}
          </button>
        </h2>

        <div
          className="hc-mini-history-list"
          id={projectListId}
          hidden={!projectsExpanded}
          data-testid="local-chat-project-scroll-region"
        >
          {sessionGroups.map((group) => {
            const canStart =
              !!onStartProjectChat && !!group.projectId && !!group.projectPath;

            return (
              <div
                key={group.id}
                className="hc-mini-history-group-title"
                data-selected={group.id === selectedProjectId || undefined}
              >
                <button
                  type="button"
                  data-mini-project-select
                  className="hc-mini-history-project-title hc-mini-history-toggle"
                  aria-pressed={group.id === selectedProjectId}
                  title={group.label}
                  onClick={() => onSelectProject(group.id)}
                  ref={
                    group.id === selectedProjectId
                      ? selectedProjectButtonRef
                      : undefined
                  }
                >
                  <span className="hc-mini-history-project-label">
                    {group.label}
                  </span>
                </button>

                <button
                  type="button"
                  className="hc-mini-history-new"
                  data-mini-project-chat
                  data-testid={`new-project-chat-${group.id}`}
                  aria-label={`Start new chat in ${group.label}`}
                  aria-busy={
                    (!!startingProjectId &&
                      startingProjectId === group.projectId) ||
                    undefined
                  }
                  disabled={!canStart || startingProjectId !== null}
                  title={
                    canStart
                      ? `Start a new chat in ${group.label}`
                      : `Cannot start a chat in ${group.label}: project directory unavailable`
                  }
                  onClick={() => {
                    if (!canStart || !onStartProjectChat) return;

                    setStartingProjectId(group.projectId);

                    void Promise.resolve()
                      .then(() => onStartProjectChat(group))
                      .catch(() => undefined)
                      .finally(() => setStartingProjectId(null));
                  }}
                >
                  <span aria-hidden="true">+</span>
                </button>
              </div>
            );
          })}
        </div>
      </section>

      <section
        className="hc-mini-history-sessions"
        aria-label={
          selectedProject ? `${selectedProject.label} chats` : "Project chats"
        }
      >
        <div className="hc-mini-history-head">
          <label className="sr-only" htmlFor="local-chat-session-search">
            Search chats
          </label>

          <div
            data-mini-history-search
            className="hc-mini-history-search"
            onClick={focusSearchInput}
          >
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
          {/* Filters share the search row; "Show completed" is one of them. */}
          <div className="hc-mini-history-filters" data-mini-history-toggle>
            <OverflowMenu
              label="Chat list filters"
              testId="local-chat-filters"
              items={[
                {
                  key: "show-completed",
                  label: "Show completed",
                  checked: showCompleted,
                  onSelect: () => setShowCompleted(!showCompleted),
                  testId: "local-chat-show-completed",
                },
              ]}
            />
          </div>
        </div>

        <div
          data-testid="local-chat-history-drawer"
          className="hc-mini-history-body"
        >
          {deleteError && (
            <div role="alert" className="hc-mini-history-error">
              {deleteError}
            </div>
          )}

          {projectWarning && (
            <div role="alert" className="hc-mini-history-error">
              {projectWarning}
            </div>
          )}

          {historyLoad?.isError && (
            <div role="alert" className="hc-mini-history-error">
              Could not refresh chat history.
              <button
                type="button"
                disabled={historyLoad.isFetching}
                onClick={historyLoad.retry}
              >
                Retry chat history
              </button>
            </div>
          )}

          {historyRuns.isError && (
            <div role="alert" className="hc-mini-history-error">
              Could not load run history.
              <button
                type="button"
                disabled={historyRuns.isFetching}
                onClick={historyRuns.retry}
              >
                Retry run history
              </button>
            </div>
          )}

          {historyRuns.isLoading && (
            <div role="status" className="hc-mini-history-empty">
              Loading run history…
            </div>
          )}

          {sessionItems.length === 0 &&
          historyRuns.rows.length === 0 &&
          !historyRuns.isLoading &&
          !historyRuns.isError ? (
            <div
              className="hc-mini-history-empty"
              data-testid={
                hasSearchQuery && (selectedProject?.sessions.length ?? 0) > 0
                  ? "local-chat-history-no-results"
                  : "local-chat-history-empty"
              }
              role="status"
              aria-live="polite"
            >
              {hiddenCompletedCount + historyRuns.hiddenCompletedCount > 0 ? (
                <>
                  No active chats{hasSearchQuery ? " match your search" : ""}.
                  <button
                    type="button"
                    data-mini-history-toggle
                    onClick={() => setShowCompleted(true)}
                  >
                    Show completed
                  </button>
                </>
              ) : hasSearchQuery &&
                (selectedProject?.sessions.length ?? 0) > 0 ? (
                `No local chats match “${searchQuery.trim()}”.`
              ) : (
                "No local chats yet."
              )}
            </div>
          ) : (
            <div
              className="hc-mini-history-list"
              data-testid="local-chat-history-scroll-region"
            >
              <SessionGroupList
                sessionGroups={ticketGroups}
                getChildGroups={(group) => group.children ?? []}
                activeSessionId={activeSessionId}
                renderGroup={(group, rows) => {
                  if (!group.ticketId) {
                    return (
                      <section
                        className="hc-mini-history-group"
                        aria-label="Other chats"
                      >
                        <h3 className="hc-mini-history-group-title hc-mini-history-other-title">
                          Other chats
                        </h3>

                        {rows}
                      </section>
                    );
                  }

                  const expanded =
                    hasSearchQuery || expandedTickets.has(ticketKey(group.id));
                  const descendantGroups = flattenLocalChatTicketGroups([
                    group,
                  ]);
                  const conversationCount = descendantGroups.reduce(
                    (count, child) =>
                      count + child.sessions.length + (child.runs?.length ?? 0),
                    0
                  );
                  const rowsId = `local-chat-ticket-${encodeURIComponent(selectedProjectId ?? "")}-${encodeURIComponent(group.id)}`;

                  return (
                    <section
                      className="hc-mini-history-group"
                      aria-label={`${group.label} conversations`}
                    >
                      <h3 className="hc-mini-history-group-title">
                        <button
                          type="button"
                          className="hc-mini-history-ticket-toggle hc-mini-history-toggle"
                          data-mini-history-toggle
                          aria-label={group.label}
                          title={`${group.entityLevel ? `${group.entityLevel}: ` : ""}${group.label} · ${group.ticketId}`}
                          aria-expanded={expanded}
                          aria-controls={rowsId}
                          onClick={() => toggleTicket(group.id)}
                        >
                          <svg
                            className="hc-mini-history-chevron"
                            data-expanded={expanded || undefined}
                            aria-hidden="true"
                            viewBox="0 0 16 16"
                            fill="none"
                            stroke="currentColor"
                          >
                            <path
                              d="m6 4 4 4-4 4"
                              strokeWidth="1.5"
                              strokeLinecap="round"
                              strokeLinejoin="round"
                            />
                          </svg>

                          <span className="hc-mini-history-ticket-id">
                            {group.ticketId.slice(0, 8)}
                          </span>

                          <span className="hc-mini-history-ticket-label">
                            {group.label !== group.ticketId
                              ? group.label
                              : (group.entityLevel ?? "Ticket")}
                          </span>

                          <span
                            className="hc-mini-history-ticket-count"
                            aria-hidden="true"
                          >
                            {conversationCount}
                          </span>
                        </button>
                      </h3>

                      <div
                        id={rowsId}
                        className="hc-mini-history-ticket-rows"
                        hidden={!expanded}
                      >
                        {expanded ? rows : null}
                      </div>
                    </section>
                  );
                }}
                renderRunRow={
                  onSelectRun
                    ? (run) => (
                        <RunHistoryRow
                          row={run}
                          isActive={run.id === activeRunId}
                          onSelect={onSelectRun}
                          onSelectStep={(row, executionId) =>
                            onSelectRunStep?.(row, executionId)
                          }
                        />
                      )
                    : undefined
                }
                renderRow={(session, { isActive }) => {
                  const age = miniThreadAge(session.updatedAt);
                  const title = miniThreadTitle(session.title, session.label);
                  const spawnOutline =
                    spawnOutlineBySessionId.get(session.id) ?? [];

                  return (
                    <>
                      <div
                        className="hc-mini-history-row"
                        data-active={isActive || undefined}
                        data-completed={
                          completedSessionIds?.has(session.id) || undefined
                        }
                        data-activity={activityBySessionId?.get(session.id)}
                      >
                        <div className="hc-mini-history-entry">
                          <button
                            type="button"
                            className="hc-mini-history-open"
                            ref={(node) => {
                              if (node) {
                                sessionButtonRefs.current.set(session.id, node);
                              } else {
                                sessionButtonRefs.current.delete(session.id);
                              }
                            }}
                            onFocus={() => setKeyboardSessionId(session.id)}
                            onClick={(event) => {
                              if (event.metaKey && onOpenInNewTab) {
                                void onOpenInNewTab(session.id);
                                return;
                              }
                              void onSelect(session.id);
                            }}
                            title={`Open local chat ${title} (⌘-click: new tab)`}
                            aria-label={`Load local chat ${title} into active pane`}
                            aria-current={isActive ? "true" : undefined}
                          >
                            <span className="label">{title}</span>
                          </button>

                          <div className="hc-mini-history-secondary">
                            <SessionAttentionDot
                              sessionId={session.id}
                              title={title}
                            />
                            {activityBySessionId?.has(session.id) ? (
                              <SessionActivityBadge
                                activity={activityBySessionId.get(session.id)!}
                                style={thinkingIndicatorStyle}
                              />
                            ) : null}

                            <CatalogSaveWarning sessionId={session.id} />
                            <div className="hc-mini-history-row-actions">
                              {!activityBySessionId?.has(session.id) && (
                                <HarnessBadge harness={session.harness} />
                              )}

                              <ConversationAssociations
                                session={session}
                                completed={completedSessionIds?.has(session.id)}
                                hideTicket={groupedSessionIds.has(session.id)}
                              />

                              <SessionDeleteButton
                                label={title}
                                onClick={() => void onDelete(session.id)}
                                dataMiniDelete
                              />
                            </div>

                            {age && (
                              <time
                                className="meta"
                                dateTime={session.updatedAt}
                                title={session.updatedAt}
                              >
                                {age}
                              </time>
                            )}
                          </div>
                        </div>
                      </div>

                      <SessionAgents
                        sessionId={session.id}
                        title={title}
                        spawnOutline={spawnOutline}
                        activeProviderThreadId={activeProviderThreadId}
                        thinkingIndicatorStyle={thinkingIndicatorStyle}
                        onSelect={onSelect}
                        onSelectAgent={onSelectAgent}
                      />
                    </>
                  );
                }}
              />
              {historyRuns.hasMore && (
                <div className="hc-mini-history-more">
                  <button
                    type="button"
                    data-mini-history-toggle
                    data-testid="local-chat-history-load-more"
                    disabled={historyRuns.loadingMore}
                    onClick={historyRuns.loadMore}
                  >
                    {historyRuns.loadingMore ? "Loading…" : "Load older runs"}
                  </button>
                </div>
              )}
            </div>
          )}
        </div>
      </section>
    </aside>
  );
});

function SessionAgents({
  sessionId,
  title,
  spawnOutline,
  activeProviderThreadId,
  thinkingIndicatorStyle,
  onSelect,
  onSelectAgent,
}: Pick<
  LocalChatMiniPanelProps,
  | "activeProviderThreadId"
  | "thinkingIndicatorStyle"
  | "onSelect"
  | "onSelectAgent"
> & {
  sessionId: string;
  title: string;
  spawnOutline: SpawnOutlineItem[];
}) {
  const activeChild = spawnOutline.some(
    (spawn) => !!spawn.threadId && spawn.threadId === activeProviderThreadId
  );
  const [expanded, setExpanded] = useState(activeChild);

  useEffect(() => {
    if (activeChild) setExpanded(true);
  }, [activeChild, activeProviderThreadId]);

  if (spawnOutline.length === 0) return null;

  const rowsId = `local-chat-agents-${encodeURIComponent(sessionId)}`;
  const workingCount = spawnOutline.filter((spawn) => spawn.isWorking).length;

  return (
    <div className="hc-mini-history-agents">
      <button
        type="button"
        className="hc-mini-history-agents-toggle hc-mini-history-toggle"
        data-mini-history-toggle
        aria-label={`Subagents for ${title}`}
        aria-expanded={expanded}
        aria-controls={rowsId}
        onClick={() => setExpanded((current) => !current)}
      >
        <span aria-hidden="true">{expanded ? "▾" : "▸"}</span>

        <span>
          {spawnOutline.length}{" "}
          {spawnOutline.length === 1 ? "subagent" : "subagents"}
        </span>

        {workingCount > 0 && (
          <span className="meta">{workingCount} working</span>
        )}
      </button>

      <div id={rowsId} hidden={!expanded}>
        {expanded && (
          <>
            {spawnOutline.map((spawn) => {
              const isAgentActive =
                !!spawn.threadId && spawn.threadId === activeProviderThreadId;

              return (
                <button
                  key={spawn.id}
                  type="button"
                  className="hc-mini-history-agent"
                  style={{
                    paddingLeft: `${12 + (spawn.depth ?? 0) * 12}px`,
                  }}
                  data-working={spawn.isWorking || undefined}
                  data-active={isAgentActive || undefined}
                  aria-current={isAgentActive ? "true" : undefined}
                  onClick={() => {
                    if ((spawn.threadId || spawn.sessionId) && onSelectAgent) {
                      void onSelectAgent(sessionId, spawn);

                      return;
                    }

                    void onSelect(sessionId);
                    requestAnimationFrame(() =>
                      scrollToSpawn(sessionId, spawn.spawnId)
                    );
                  }}
                  title={
                    spawn.threadId || spawn.sessionId
                      ? `Open spawned agent ${spawn.label}`
                      : `Jump to spawned agent ${spawn.label}`
                  }
                  aria-label={
                    spawn.threadId || spawn.sessionId
                      ? `Open spawned agent ${spawn.label} from ${title}`
                      : `Jump to spawned agent ${spawn.label} in ${title}`
                  }
                >
                  {spawn.isWorking && (
                    <ThinkingIndicator
                      compact
                      label="Subagent working"
                      style={thinkingIndicatorStyle}
                    />
                  )}

                  <span className="label">{spawn.label}</span>

                  {spawn.detail && <span className="meta">{spawn.detail}</span>}
                </button>
              );
            })}
          </>
        )}
      </div>
    </div>
  );
}

function miniThreadAge(updatedAt: string): string {
  const relative = formatRelative(updatedAt);

  if (relative === "Just now") return "now";

  return relative.replace(/ ago$/, "");
}

function miniThreadTitle(
  inferredTitle: string | null | undefined,
  fallbackLabel: string
): string {
  return localChatSessionDisplayTitle({
    title: inferredTitle,
    label: fallbackLabel,
  });
}

/**
 * A loaded chat's attention dot in its history row. Running is left to the
 * activity badge beside it, and unloaded history shows nothing.
 */
function SessionAttentionDot({
  sessionId,
  title,
}: {
  sessionId: string;
  title: string;
}) {
  const attention = useChatAttention(sessionId);
  if (attention.state === "running") return null;
  return (
    <ChatAttentionDot
      attention={attention}
      subject={title}
      testId="local-chat-history-attention"
    />
  );
}

function HarnessBadge({ harness }: { harness: LocalChatHarnessKind }) {
  const label = harnessDisplayName(harness);
  const isCodex = harness === "codex";

  return (
    <span
      className="hc-mini-history-harness"
      data-harness={harness}
      role="img"
      aria-label={`${label} harness`}
      title={label}
    >
      {harness === "acp" ? (
        <svg aria-hidden="true" viewBox="0 0 24 24" focusable="false">
          <rect x="3" y="5" width="18" height="14" rx="3" fill="none" stroke="currentColor" strokeWidth="1.5" />
          <path d="m7 9 3 3-3 3m6 0h4" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ) : (
        <svg
          aria-hidden="true"
          viewBox={isCodex ? "0 0 24 24" : "0 0 100 100"}
          focusable="false"
        >
          {isCodex ? (
            <>
              <path
                className="codex-cloud-shadow"
                d="M7.84 19.13c-2.59 0-4.69-1.98-4.69-4.42 0-.84.25-1.63.68-2.3A4.23 4.23 0 0 1 5.7 5.58c.34 0 .66.04.97.12A5.34 5.34 0 0 1 11.58 2.5c2.04 0 3.82 1.13 4.72 2.8.34-.07.69-.11 1.05-.11 2.7 0 4.89 2.06 4.89 4.6 0 .76-.2 1.48-.55 2.11a3.87 3.87 0 0 1-2.57 6.76h-2.03a5.8 5.8 0 0 1-8.51.28c-.24.12-.49.19-.74.19Z"
              />
              <path
                className="codex-cloud"
                d="M7.84 18.23c-2.1 0-3.79-1.58-3.79-3.52 0-.84.31-1.61.83-2.21a3.3 3.3 0 0 1 .82-6.02c.5 0 .96.1 1.38.28A4.42 4.42 0 0 1 11.58 3.4c1.91 0 3.55 1.14 4.27 2.78.46-.13.96-.1 1.5-.1 2.2 0 3.99 1.66 3.99 3.71 0 .85-.31 1.63-.83 2.26a2.97 2.97 0 0 1-1.39 5.71h-2.6a4.85 4.85 0 0 1-7.55.2c-.35.17-.73.27-1.13.27Z"
              />
              <path
                className="codex-cloud-highlight"
                d="M7.2 7.58c.77-1.84 2.4-2.93 4.3-2.93 1.57 0 3.02.79 3.86 2.14.16.25.46.37.75.29.39-.11.8-.17 1.24-.17 1.57 0 2.91.99 3.32 2.32-.26-1.79-1.83-3.15-3.75-3.15-.43 0-.83.06-1.2.18A4.47 4.47 0 0 0 11.58 3.4 4.42 4.42 0 0 0 7.2 6.76c-.42-.18-.88-.28-1.38-.28a3.3 3.3 0 0 0-3.17 2.4A3.5 3.5 0 0 1 5.7 7.1c.56 0 1.05.13 1.5.48Z"
              />
              <path className="codex-glyph" d="m8.7 8.05 3 3.95-3 3.95" />
              <path className="codex-glyph" d="M14.05 15.55h4.45" />
            </>
          ) : (
            <path
              className="anthropic-mark"
              d="M25.7146 63.2153L41.4393 54.3917L41.7025 53.6226L41.4393 53.1976H40.6705L38.0394 53.0359L29.054 52.7929L21.2624 52.4691L13.7134 52.0644L11.8111 51.6594L10.0303 49.3118L10.2123 48.138L11.8111 47.0657L14.0981 47.2681L19.1574 47.6119L26.7467 48.138L32.2516 48.4618L40.4073 49.3118H41.7025L41.8846 48.7857L41.4393 48.4618L41.0955 48.138L33.243 42.8155L24.7432 37.1894L20.2909 33.9513L17.8824 32.3119L16.6684 30.774L16.1422 27.4147L18.328 25.0062L21.2624 25.2088L22.0112 25.4112L24.9861 27.6979L31.3407 32.616L39.6381 38.7273L40.8525 39.7391L41.3381 39.395L41.399 39.1523L40.8525 38.2415L36.3394 30.0858L31.5227 21.7883L29.3775 18.3478L28.811 16.2837C28.6087 15.4334 28.4669 14.7252 28.4669 13.8549L30.9563 10.4753L32.3321 10.0303L35.6515 10.4756L37.0479 11.6897L39.112 16.4052L42.4513 23.8327L47.6321 33.9313L49.15 36.9265L49.9594 39.6991L50.2632 40.5491H50.7894V40.0632L51.2141 34.3766L52.0035 27.3944L52.7726 18.4087L53.0358 15.8793L54.2905 12.8435L56.7795 11.2041L58.7224 12.135L60.3212 14.422L60.0986 15.899L59.1474 22.0718L57.2857 31.7458L56.0713 38.2218H56.7795L57.5892 37.4121L60.8677 33.061L66.3723 26.18L68.801 23.448L71.6342 20.4325L73.4556 18.9957H76.8962L79.4255 22.7601L78.2926 26.6456L74.7509 31.1384L71.8163 34.943L67.607 40.6097L64.9758 45.1431L65.2188 45.5072L65.8464 45.4466L75.358 43.4228L80.4984 42.4917L86.6304 41.4393L89.4033 42.7346L89.7065 44.0502L88.6135 46.7419L82.0566 48.3607L74.3662 49.8989L62.9118 52.6109L62.77 52.7121L62.9321 52.9144L68.0925 53.4L70.2987 53.5214H75.7021L85.7601 54.2702L88.3912 56.0108L89.9697 58.1358L89.7065 59.7545L85.6589 61.8189L80.1949 60.5236L67.4452 57.4881L63.0735 56.3952H62.4665V56.7596L66.1093 60.3213L72.7877 66.3523L81.1461 74.1236L81.5707 76.0462L80.4984 77.5638L79.3649 77.4021L72.0186 71.8772L69.1854 69.3879L62.77 63.9844H62.3453V64.5509L63.8223 66.7164L71.6342 78.4544L72.0389 82.0567L71.4725 83.2308L69.4487 83.939L67.2222 83.534L62.6485 77.1189L57.9333 69.8937L54.1284 63.4177L53.6631 63.6809L51.4167 87.8651L50.3644 89.0995L47.9356 90.0303L45.9121 88.4924L44.8392 86.0031L45.9118 81.0852L47.2071 74.6701L48.2594 69.5699L49.2106 63.2356L49.7773 61.131L49.7367 60.9892L49.2715 61.0498L44.4954 67.607L37.23 77.4224L31.4825 83.5746L30.1063 84.1211L27.7181 82.8864L27.9408 80.6805L29.2763 78.7177L37.2297 68.5988L42.026 62.3248L45.1227 58.7025L45.1024 58.176H44.9204L23.7917 71.8975L20.0274 72.3831L18.4083 70.8655L18.6106 68.3761L19.3798 67.5664L25.7343 63.195L25.7146 63.2153Z"
            />
          )}
        </svg>
      )}
    </span>
  );
}

function SessionActivityBadge({
  activity,
  style,
}: {
  activity: LocalChatSessionActivity;
  style: ThinkingIndicatorStyle;
}) {
  const label =
    activity === "compacting"
      ? "Compacting conversation…"
      : activity === "stopping"
        ? "Stopping…"
        : "Thinking…";

  return (
    <span
      className="hc-mini-history-harness hc-mini-history-activity"
      data-activity={activity}
      title={label}
    >
      <ThinkingIndicator compact label={label} style={style} />
    </span>
  );
}
