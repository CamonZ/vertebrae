import { useLayoutEffect, useMemo } from "react";
import type { ProjectScope } from "../../bindings";
import { useHistoryRuns, type HistoryRuns } from "../../hooks/useHistoryRuns";
import { uniqueLocations, useRunLocations, type RunLocation } from "../../hooks/useRunLocations";
import { useSelectedProjectScope } from "../../stores/projectSelection";
import type { LocalChatSessionSummary } from "../../utils/localChatPersistence";
import {
  flattenLocalChatTicketGroups,
  groupLocalChatSessionsByHierarchy,
  normalizeLocalChatSessionQuery,
  type LocalChatRunRow,
  type LocalChatSessionGroup,
} from "../../utils/localChatSessionGroups";
import { SessionGroupList } from "./SessionGroupList";
import { SessionHistoryRow, type SessionHistoryRowContext } from "./SessionHistoryRow";
import { HistoryTicketGroup } from "./HistoryTicketGroup";
import { ticketKey, useRevealedRow, useRevealedTickets, type RevealedSession } from "./historyReveal";
import { RetryAlert } from "./RetryAlert";
import { RunHistoryRow } from "./run/RunHistoryRow";

export interface ProjectHistoryStatus {
  runCount: number;
  hiddenCompletedCount: number;
  isLoading: boolean;
  isError: boolean;
  hasMore: boolean;
  /** Where the loaded runs execute, including runs the filter hides. */
  locations: readonly RunLocation[];
}

interface ProjectHistorySectionProps extends SessionHistoryRowContext {
  project: LocalChatSessionGroup;
  sessions: LocalChatSessionSummary[];
  scope: ProjectScope | null | undefined;
  projectLabel: string | null;
  activeSessionId: string;
  activeRunId?: string | null | undefined;
  searchQuery: string;
  showCompleted: boolean;
  runLocation: RunLocation | null;
  revealSession?: RevealedSession | null | undefined;
  expandedTickets: ReadonlySet<string>;
  onToggleTicket: (key: string) => void;
  onExpandTickets: (keys: readonly string[]) => void;
  onStatusChange: (projectId: string, status: ProjectHistoryStatus | null) => void;
  onSelectRun?: ((run: LocalChatRunRow) => void) | undefined;
}

function ProjectTitle({ label, path }: { label: string; path: string | null }) {
  return (
    <h2 className="hc-mini-history-project-title" title={path ?? label}>
      {label}
    </h2>
  );
}

function RunHistoryError({ projectLabel, runs }: { projectLabel: string | null; runs: HistoryRuns }) {
  return (
    <RetryAlert
      message={projectLabel ? `Could not load run history for ${projectLabel}.` : "Could not load run history."}
      buttonLabel="Retry run history"
      disabled={runs.isFetching}
      onRetry={runs.retry}
    />
  );
}

function LoadOlderRuns({ runs }: { runs: HistoryRuns }) {
  return (
    <div className="hc-mini-history-more">
      <button type="button" data-mini-history-toggle data-testid="local-chat-history-load-more" disabled={runs.loadingMore} onClick={runs.loadMore}>
        {runs.loadingMore ? "Loading…" : "Load older runs"}
      </button>
    </div>
  );
}

/** Locates the loaded runs and keeps those at the chosen location. */
function useLocatedRuns(options: Parameters<typeof useHistoryRuns>[0], chosen: RunLocation | null) {
  const selectedConnectionId = useSelectedProjectScope()?.connection_id;
  const locate = useRunLocations(options.scope?.connection_id ?? selectedConnectionId ?? null);
  const runs = useHistoryRuns(options);

  const located = useMemo(() => runs.rows.map((row) => ({ ...row, location: locate(row.run) })), [runs.rows, locate]);
  const rows = useMemo(
    () => (chosen ? located.filter((row) => row.location?.id === chosen.id) : located),
    [located, chosen]
  );

  return { ...runs, rows, locations: uniqueLocations(located.map((row) => row.location)) };
}

type LocatedRuns = ReturnType<typeof useLocatedRuns>;

/** A filtered list stays reachable while older pages may still hold matches. */
function hasRunContent(runs: LocatedRuns, chosen: RunLocation | null) {
  return runs.rows.length > 0 || runs.isError || (chosen !== null && runs.hasMore);
}

function useStatusReport(projectId: string, runs: LocatedRuns, onStatusChange: ProjectHistorySectionProps["onStatusChange"]) {
  const runCount = runs.rows.length;
  const { hiddenCompletedCount, isLoading, isError, hasMore } = runs;
  const locationsKey = JSON.stringify(runs.locations);

  useLayoutEffect(() => {
    const locations = JSON.parse(locationsKey) as RunLocation[];
    onStatusChange(projectId, { runCount, hiddenCompletedCount, isLoading, isError, hasMore, locations });
  }, [hasMore, hiddenCompletedCount, isError, isLoading, locationsKey, onStatusChange, projectId, runCount]);

  useLayoutEffect(() => () => { onStatusChange(projectId, null); }, [onStatusChange, projectId]);
}

export function ProjectHistorySection({
  project,
  sessions,
  scope,
  projectLabel,
  activeSessionId,
  activeRunId,
  searchQuery,
  showCompleted,
  runLocation,
  revealSession,
  expandedTickets,
  onToggleTicket,
  onExpandTickets,
  onStatusChange,
  onSelectRun,
  ...rowContext
}: ProjectHistorySectionProps) {
  const runs = useLocatedRuns({ enabled: !!onSelectRun && scope !== null, showCompleted, searchQuery, scope }, runLocation);
  const ticketGroups = useMemo(
    () => groupLocalChatSessionsByHierarchy(sessions, runs.tasksById, runs.rows),
    [sessions, runs.rows, runs.tasksById]
  );
  const groupedSessionIds = useMemo(
    () => new Set(flattenLocalChatTicketGroups(ticketGroups).filter((g) => g.ticketId).flatMap((g) => g.sessions.map((s) => s.id))),
    [ticketGroups]
  );

  useRevealedTickets({ projectId: project.id, ticketGroups, revealSession, activeRunId, onExpandTickets });
  const sectionRef = useRevealedRow(revealSession, ticketGroups, expandedTickets);

  useStatusReport(project.id, runs, onStatusChange);

  if (!sessions.length && !hasRunContent(runs, runLocation)) return null;

  const searching = normalizeLocalChatSessionQuery(searchQuery) !== "";

  return (
    <section ref={sectionRef} className="hc-mini-history-project" aria-label={projectLabel ?? undefined} data-testid="local-chat-history-project">
      {projectLabel && <ProjectTitle label={projectLabel} path={project.projectPath} />}

      {runs.isError && <RunHistoryError projectLabel={projectLabel} runs={runs} />}

      <SessionGroupList
        sessionGroups={ticketGroups}
        getChildGroups={(group) => group.children ?? []}
        activeSessionId={activeSessionId}
        renderGroup={(group, rows) => (
          <HistoryTicketGroup
            projectId={project.id}
            group={group}
            rows={rows}
            expanded={searching || expandedTickets.has(ticketKey(project.id, group.id))}
            onToggle={onToggleTicket}
          />
        )}
        renderRunRow={
          onSelectRun
            ? (run) => <RunHistoryRow row={run} isActive={run.id === activeRunId} onSelect={onSelectRun} />
            : undefined
        }
        renderRow={(session, { isActive }) => (
          <SessionHistoryRow
            {...rowContext}
            session={session}
            isActive={isActive}
            ticketShown={groupedSessionIds.has(session.id)}
            projectLabel={projectLabel}
          />
        )}
      />

      {runs.hasMore && <LoadOlderRuns runs={runs} />}
    </section>
  );
}
