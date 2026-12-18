import { formatRelative } from "../../utils/formatRelative";
import { SessionAgents, SessionAttentionDot, HarnessBadge, SessionActivityBadge } from "./MiniSessionRow";
import type { SpawnOutlineItem } from "./sessionListUtils";
import { CatalogSaveWarning } from "./CatalogSaveWarning";
import type { PanelMotionProps } from "../../hooks/usePanelExitTransition";
import { memo, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { LocalChatSessionSummary } from "../../utils/localChatPersistence";
import type { ThinkingIndicatorStyle } from "../../stores/preferencesStore";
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
import { OverflowMenu } from "../molecules/OverflowMenu";
import { SearchInput } from "../molecules/SearchInput";
import { SessionGroupList } from "./SessionGroupList";
import { SessionDeleteButton } from "./SessionDeleteButton";
import { ConversationAssociations } from "./ConversationAssociations";
import { RunHistoryRow } from "./run/RunHistoryRow";
import type { HistoryLoadState } from "./useHistorySidebarModel";
import { useHistoryRuns } from "../../hooks/useHistoryRuns";

export type LocalChatSessionActivity = "thinking" | "compacting" | "stopping";

export interface LocalChatMiniPanelProps {
  width: number;
  motion?: PanelMotionProps;
  activeSessionId: string;
  activeRunId?: string | null;
  activeProviderThreadId?: string | null;
  searchQuery: string;
  onSearchQueryChange: (query: string) => void;
  project: LocalChatSessionGroup | undefined;
  revealSession?: { sessionId: string; revision: number } | null;
  deleteError: string | null;
  projectWarning: string | null;
  excludedProviderThreadIds?: ReadonlySet<string>;
  nestedSessionIds?: ReadonlySet<string>;
  completedSessionIds?: ReadonlySet<string>;
  hiddenCompletedCount?: number;
  showCompleted: boolean;
  onShowCompletedChange: (show: boolean) => void;
  historyLoad?: HistoryLoadState;
  spawnOutlineBySessionId: Map<string, SpawnOutlineItem[]>;
  activityBySessionId?: ReadonlyMap<string, LocalChatSessionActivity>;
  thinkingIndicatorStyle?: ThinkingIndicatorStyle;
  onSelect: (sessionId: string) => void | Promise<void>;
  onSelectAgent?: (parentSessionId: string, agent: SpawnOutlineItem) => void | Promise<void>;
  onDelete: (sessionId: string) => void | Promise<void>;
  onSelectRun?: (run: LocalChatRunRow) => void;
  onSelectRunStep?: (run: LocalChatRunRow, executionId: string) => void;
}

function findGroupPath(groups: LocalChatTicketGroup[], matches: (g: LocalChatTicketGroup) => boolean): LocalChatTicketGroup[] {
  for (const group of groups) {
    if (matches(group)) return [group];
    const children = findGroupPath(group.children ?? [], matches);
    if (children.length) return [group, ...children];
  }
  return [];
}

const miniThreadAge = (updatedAt: string) => {
  const rel = formatRelative(updatedAt);
  return rel === "Just now" ? "now" : rel.replace(/ ago$/, "");
};

function RetryAlert({ message, buttonLabel, disabled, onRetry }: { message: string; buttonLabel: string; disabled: boolean; onRetry: () => void }) {
  return (
    <div role="alert" className="hc-mini-history-error">
      {message}
      <button type="button" disabled={disabled} onClick={onRetry}>{buttonLabel}</button>
    </div>
  );
}

export const LocalChatMiniPanel = memo(function LocalChatMiniPanel({
  width,
  motion,
  activeSessionId,
  activeRunId,
  activeProviderThreadId,
  searchQuery,
  onSearchQueryChange,
  project,
  revealSession,
  deleteError,
  projectWarning,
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
  onSelectAgent,
  onDelete,
  onSelectRun,
  onSelectRunStep,
}: LocalChatMiniPanelProps) {
  const searchInputRef = useRef<HTMLInputElement>(null);

  const revealPreference = useRef(revealSession);
  useEffect(() => {
    if (!revealSession || revealPreference.current === revealSession) return;
    revealPreference.current = revealSession;
    setShowCompleted(true);
  }, [revealSession, setShowCompleted]);

  const matchingGroups = useMemo(
    () => filterLocalChatSessionGroups(project ? [project] : [], searchQuery, excludedProviderThreadIds, nestedSessionIds),
    [project, searchQuery, excludedProviderThreadIds, nestedSessionIds]
  );
  const sessionItems = useMemo(() => matchingGroups.flatMap((g) => g.allSessions ?? g.sessions), [matchingGroups]);
  const historyRuns = useHistoryRuns({ enabled: !!onSelectRun && !!project, showCompleted, searchQuery });
  const ticketGroups = useMemo(
    () => groupLocalChatSessionsByHierarchy(sessionItems, historyRuns.tasksById, historyRuns.rows),
    [sessionItems, historyRuns.rows, historyRuns.tasksById]
  );
  const groupedSessionIds = useMemo(
    () => new Set(flattenLocalChatTicketGroups(ticketGroups).filter((g) => g.ticketId).flatMap((g) => g.sessions.map((s) => s.id))),
    [ticketGroups]
  );

  const [expandedTickets, setExpandedTickets] = useState<Set<string>>(() => new Set());
  const ticketKey = useCallback((id: string) => `${project?.id ?? ""}:${id}`, [project?.id]);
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
  const [keyboardSessionId, setKeyboardSessionId] = useState<string | null>(activeSessionId);
  const hasSearchQuery = normalizeLocalChatSessionQuery(searchQuery) !== "";

  const handledReveal = useRef(revealSession);
  const revealedGroupPath = useRef<string | null>(null);
  useEffect(() => {
    if (!revealSession || (handledReveal.current === revealSession && revealedGroupPath.current === null)) return;
    const path = findGroupPath(ticketGroups, (g) => g.sessions.some((s) => s.id === revealSession.sessionId));
    if (!path.length) return;
    const pathIds = path.map((g) => g.id);
    const signature = JSON.stringify(pathIds);
    if (handledReveal.current === revealSession && revealedGroupPath.current === signature) return;
    handledReveal.current = revealSession;
    revealedGroupPath.current = signature;
    setExpandedTickets((cur) => new Set([...cur, ...pathIds.map(ticketKey)]));
  }, [revealSession, ticketGroups, ticketKey]);

  useEffect(() => {
    if (!activeRunId) return;
    const keys = findGroupPath(ticketGroups, (g) => !!g.runs?.some((r) => r.id === activeRunId)).map((g) => ticketKey(g.id));
    if (!keys.length) return;
    setExpandedTickets((cur) => (keys.every((k) => cur.has(k)) ? cur : new Set([...cur, ...keys])));
  }, [activeRunId, ticketGroups, ticketKey]);

  const scrolledReveal = useRef(revealSession);
  useEffect(() => {
    if (!revealSession || scrolledReveal.current === revealSession) return;
    const frame = requestAnimationFrame(() => {
      const button = sessionButtonRefs.current.get(revealSession.sessionId);
      if (!button) return;
      scrolledReveal.current = revealSession;
      button.focus();
      button.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    });
    return () => { cancelAnimationFrame(frame); };
  }, [revealSession, ticketGroups, expandedTickets]);

  useEffect(() => {
    if (sessionItems.length === 0) { setKeyboardSessionId(null); return; }
    if (sessionItems.some((s) => s.id === keyboardSessionId)) return;
    setKeyboardSessionId(sessionItems.find((s) => s.id === activeSessionId)?.id ?? sessionItems[0].id);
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
      const isSearch = target.closest("[data-mini-history-search]") !== null;
      if (target.closest("[data-mini-delete], [data-mini-history-toggle], .hc-mini-history-agent, .conversation-associations"))
        return;
      if (isSearch && event.key !== "ArrowDown" && event.key !== "ArrowUp") return;

      const visibleSessions = (groups: LocalChatTicketGroup[]): LocalChatSessionSummary[] =>
        groups.flatMap((g) =>
          !hasSearchQuery && g.ticketId && !expandedTickets.has(ticketKey(g.id))
            ? []
            : [...visibleSessions(g.children ?? []), ...g.sessions]
        );
      const visible = visibleSessions(ticketGroups);
      if (visible.length === 0) return;

      const foundIdx = visible.findIndex((s) => s.id === (isSearch ? activeSessionId : keyboardSessionId));
      const curIdx = Math.max(0, foundIdx);
      let nextIdx: number | null = null;
      if (event.key === "ArrowDown") nextIdx = isSearch && foundIdx < 0 ? 0 : Math.min(visible.length - 1, curIdx + 1);
      else if (event.key === "ArrowUp") nextIdx = isSearch && foundIdx < 0 ? visible.length - 1 : Math.max(0, curIdx - 1);
      else if (!isSearch && event.key === "Home") nextIdx = 0;
      else if (!isSearch && event.key === "End") nextIdx = visible.length - 1;

      if (nextIdx !== null) {
        event.preventDefault();
        const nextId = visible[nextIdx].id;
        if (isSearch) { setKeyboardSessionId(nextId); void onSelect(nextId); }
        else focusHistorySession(nextId);
        return;
      }
      if (event.key !== "Enter" && event.key !== " ") return;
      event.preventDefault();
      void onSelect(keyboardSessionId ?? visible.find((s) => s.id === activeSessionId)?.id ?? visible[0].id);
    },
    [activeSessionId, focusHistorySession, keyboardSessionId, onSelect, ticketGroups, hasSearchQuery, expandedTickets, ticketKey]
  );

  const isEmpty = sessionItems.length === 0 && historyRuns.rows.length === 0 && !historyRuns.isLoading && !historyRuns.isError;
  const hasProjectSessions = (project?.sessions.length ?? 0) > 0;
  const totalHiddenCompleted = hiddenCompletedCount + historyRuns.hiddenCompletedCount;

  return (
    <aside
      data-testid="local-chat-mini-panel"
      data-sidebar-width={width}
      aria-label="Local chat threads for active pane"
      className="hc-mini-history"
      {...motion}
      style={{ width: `${String(width)}px`, "--panel-width": width } as CSSProperties}
      tabIndex={-1}
      onKeyDown={handleHistoryKeyDown}
    >
      <section className="hc-mini-history-sessions" aria-label={project ? `${project.label} chats` : "Project chats"}>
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
              items={[{ key: "show-completed", label: "Show completed", checked: showCompleted, onSelect: () => { setShowCompleted(!showCompleted); }, testId: "local-chat-show-completed" }]}
            />
          </div>
        </div>

        <div data-testid="local-chat-history-drawer" className="hc-mini-history-body">
          {deleteError && <div role="alert" className="hc-mini-history-error">{deleteError}</div>}
          {projectWarning && <div role="alert" className="hc-mini-history-error">{projectWarning}</div>}
          {historyLoad?.isError && <RetryAlert message="Could not refresh chat history." buttonLabel="Retry chat history" disabled={historyLoad.isFetching} onRetry={historyLoad.retry} />}
          {historyRuns.isError && <RetryAlert message="Could not load run history." buttonLabel="Retry run history" disabled={historyRuns.isFetching} onRetry={historyRuns.retry} />}
          {historyRuns.isLoading && <div role="status" className="hc-mini-history-empty">Loading run history…</div>}

          {isEmpty ? (
            <div className="hc-mini-history-empty" data-testid={hasSearchQuery && hasProjectSessions ? "local-chat-history-no-results" : "local-chat-history-empty"} role="status" aria-live="polite">
              {totalHiddenCompleted > 0 ? (
                <>
                  No active chats{hasSearchQuery ? " match your search" : ""}.
                  <button type="button" data-mini-history-toggle onClick={() => { setShowCompleted(true); }}>Show completed</button>
                </>
              ) : hasSearchQuery && hasProjectSessions ? (
                `No local chats match “${searchQuery.trim()}”.`
              ) : (
                "No local chats yet."
              )}
            </div>
          ) : (
            <div className="hc-mini-history-list" data-testid="local-chat-history-scroll-region">
              <SessionGroupList
                sessionGroups={ticketGroups}
                getChildGroups={(g) => g.children ?? []}
                activeSessionId={activeSessionId}
                renderGroup={(group, rows) => {
                  if (!group.ticketId) {
                    return (
                      <section className="hc-mini-history-group" aria-label="Other chats">
                        <h3 className="hc-mini-history-group-title hc-mini-history-other-title">Other chats</h3>
                        {rows}
                      </section>
                    );
                  }
                  const expanded = hasSearchQuery || expandedTickets.has(ticketKey(group.id));
                  const count = flattenLocalChatTicketGroups([group]).reduce((n, c) => n + c.sessions.length + (c.runs?.length ?? 0), 0);
                  const rowsId = `local-chat-ticket-${encodeURIComponent(project?.id ?? "")}-${encodeURIComponent(group.id)}`;
                  return (
                    <section className="hc-mini-history-group" aria-label={`${group.label} conversations`}>
                      <h3 className="hc-mini-history-group-title">
                        <button
                          type="button"
                          className="hc-mini-history-ticket-toggle hc-mini-history-toggle"
                          data-mini-history-toggle
                          aria-label={group.label}
                          title={`${group.entityLevel ? `${group.entityLevel}: ` : ""}${group.label} · ${group.ticketId}`}
                          aria-expanded={expanded}
                          aria-controls={rowsId}
                          onClick={() => { toggleTicket(group.id); }}
                        >
                          <svg className="hc-mini-history-chevron" data-expanded={expanded || undefined} aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor">
                            <path d="m6 4 4 4-4 4" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
                          </svg>
                          <span className="hc-mini-history-ticket-id">{group.ticketId.slice(0, 8)}</span>
                          <span className="hc-mini-history-ticket-label">{group.label !== group.ticketId ? group.label : (group.entityLevel ?? "Ticket")}</span>
                          <span className="hc-mini-history-ticket-count" aria-hidden="true">{count}</span>
                        </button>
                      </h3>
                      <div id={rowsId} className="hc-mini-history-ticket-rows" hidden={!expanded}>{expanded ? rows : null}</div>
                    </section>
                  );
                }}
                renderRunRow={
                  onSelectRun
                    ? (run) => <RunHistoryRow row={run} isActive={run.id === activeRunId} onSelect={onSelectRun} onSelectStep={(r, eid) => onSelectRunStep?.(r, eid)} />
                    : undefined
                }
                renderRow={(session, { isActive }) => {
                  const age = miniThreadAge(session.updatedAt);
                  const title = localChatSessionDisplayTitle({ title: session.title ?? null, label: session.label });
                  const activity = activityBySessionId?.get(session.id);
                  return (
                    <>
                      <div className="hc-mini-history-row" data-active={isActive || undefined} data-completed={completedSessionIds?.has(session.id) || undefined} data-activity={activity}>
                        <div className="hc-mini-history-entry">
                          <button
                            type="button"
                            className="hc-mini-history-open"
                            ref={(node) => {
                              if (node) sessionButtonRefs.current.set(session.id, node);
                              else sessionButtonRefs.current.delete(session.id);
                            }}
                            onFocus={() => { setKeyboardSessionId(session.id); }}
                            onClick={() => void onSelect(session.id)}
                            title={`Open local chat ${title}`}
                            aria-label={`Open local chat ${title}`}
                            aria-current={isActive ? "true" : undefined}
                          >
                            <span className="label">{title}</span>
                          </button>
                          <div className="hc-mini-history-secondary">
                            <SessionAttentionDot sessionId={session.id} title={title} />
                            {activity ? <SessionActivityBadge activity={activity} style={thinkingIndicatorStyle} /> : null}
                            <CatalogSaveWarning sessionId={session.id} />
                            <div className="hc-mini-history-row-actions">
                              {!activity && <HarnessBadge harness={session.harness} />}
                              <ConversationAssociations session={session} completed={completedSessionIds?.has(session.id)} hideTicket={groupedSessionIds.has(session.id)} />
                              <SessionDeleteButton label={title} onClick={() => void onDelete(session.id)} dataMiniDelete />
                            </div>
                            {age && <time className="meta" dateTime={session.updatedAt} title={session.updatedAt}>{age}</time>}
                          </div>
                        </div>
                      </div>
                      <SessionAgents
                        sessionId={session.id}
                        title={title}
                        spawnOutline={spawnOutlineBySessionId.get(session.id) ?? []}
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
                  <button type="button" data-mini-history-toggle data-testid="local-chat-history-load-more" disabled={historyRuns.loadingMore} onClick={historyRuns.loadMore}>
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
