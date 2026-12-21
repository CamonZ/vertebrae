import { useLayoutEffect, useMemo } from "react";
import type { ProjectScope } from "../../bindings";
import { useHistoryRuns, type HistoryRuns } from "../../hooks/useHistoryRuns";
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
  revealSession?: RevealedSession | null | undefined;
  expandedTickets: ReadonlySet<string>;
  onToggleTicket: (key: string) => void;
  onExpandTickets: (keys: readonly string[]) => void;
  onStatusChange: (projectId: string, status: ProjectHistoryStatus | null) => void;
  onSelectRun?: ((run: LocalChatRunRow) => void) | undefined;
  onSelectRunStep?: ((run: LocalChatRunRow, executionId: string) => void) | undefined;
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

function useStatusReport(projectId: string, runs: HistoryRuns, onStatusChange: ProjectHistorySectionProps["onStatusChange"]) {
  const runCount = runs.rows.length;
  const { hiddenCompletedCount, isLoading, isError } = runs;

  useLayoutEffect(() => {
    onStatusChange(projectId, { runCount, hiddenCompletedCount, isLoading, isError });
  }, [hiddenCompletedCount, isError, isLoading, onStatusChange, projectId, runCount]);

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
  revealSession,
  expandedTickets,
  onToggleTicket,
  onExpandTickets,
  onStatusChange,
  onSelectRun,
  onSelectRunStep,
  ...rowContext
}: ProjectHistorySectionProps) {
  const runs = useHistoryRuns({ enabled: !!onSelectRun && scope !== null, showCompleted, searchQuery, scope });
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

  const runCount = runs.rows.length;
  const { isError } = runs;
  useStatusReport(project.id, runs, onStatusChange);

  if (!sessions.length && !runCount && !isError) return null;

  const searching = normalizeLocalChatSessionQuery(searchQuery) !== "";

  return (
    <section ref={sectionRef} className="hc-mini-history-project" aria-label={projectLabel ?? undefined} data-testid="local-chat-history-project">
      {projectLabel && <ProjectTitle label={projectLabel} path={project.projectPath} />}

      {isError && <RunHistoryError projectLabel={projectLabel} runs={runs} />}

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
            ? (run) => <RunHistoryRow row={run} isActive={run.id === activeRunId} onSelect={onSelectRun} onSelectStep={(row, executionId) => onSelectRunStep?.(row, executionId)} />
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
