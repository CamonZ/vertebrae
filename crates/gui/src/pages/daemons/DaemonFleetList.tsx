import type { Daemon, ProjectLocations } from "../../bindings";
import { Badge } from "../../components/atoms/Badge";
import { Button } from "../../components/atoms/Button";
import { EmptyState } from "../../components/molecules/EmptyState";
import { Spinner } from "../../components/Spinner";
import {
  daemonFieldValue,
  daemonStatusIntent,
  daemonStatusLabel,
  formatDaemonCapabilityReadiness,
  formatDaemonHeartbeatAge,
  normalizedDaemonStatus,
} from "../../daemons/filters";
import { formatProjectReadiness } from "../../daemons/projectLocations";
import { openingRow } from "../../panes/rows";

function daemonLabel(daemon: Daemon): string {
  return daemon.display_name || daemon.name || daemon.id;
}

function humanizeToken(token: string): string {
  const spaced = token.replace(/[_-]+/g, " ").trim();
  return spaced.charAt(0).toUpperCase() + spaced.slice(1);
}

function DaemonCell({
  value,
  emptyWhen,
  emptyTitle,
}: {
  value: string | null;
  emptyWhen?: string;
  emptyTitle: string;
}) {
  if (value === null || value === emptyWhen) {
    return <span className="daemon-col-empty" title={emptyTitle}>—</span>;
  }
  return <>{value}</>;
}

function ProjectsCell({ known, daemonId }: { known: ProjectLocations | null; daemonId: string }) {
  return known ? (
    <DaemonCell value={formatProjectReadiness(known, daemonId)} emptyTitle="No projects enabled" />
  ) : (
    <DaemonCell value={null} emptyTitle="Projects unknown" />
  );
}

function DaemonRow({
  daemon,
  projectLocations,
  rowIndex,
  selected,
  onSelect,
}: {
  daemon: Daemon;
  projectLocations: ProjectLocations | null;
  rowIndex: number;
  selected: boolean;
  onSelect: (id: string) => void;
}) {
  const label = daemonLabel(daemon);
  const host = daemonFieldValue(daemon, "host");
  const osArch = [daemon.os, daemon.architecture].filter(Boolean).join(" · ") || null;
  const metaParts = [host, osArch, daemon.daemon_version ? `v${daemon.daemon_version}` : null].filter(
    (part): part is string => Boolean(part)
  );
  const showHealth =
    Boolean(daemon.health_reason) &&
    daemon.health !== "healthy" &&
    normalizedDaemonStatus(daemon.status) !== "pending";

  return (
    <div data-testid={`daemon-row-container-${daemon.id}`}>
      <button
        type="button"
        {...openingRow(daemon.id)}
        className="daemon-row"
        data-status={normalizedDaemonStatus(daemon.status)}
        data-connection={daemon.connection_status ?? undefined}
        aria-label={`${label}, ${daemonStatusLabel(daemon.status)}`}
        aria-pressed={selected}
        data-testid={`daemon-row-${daemon.id}`}
        onClick={() => { onSelect(daemon.id); }}
      >
        <span className="daemon-row-body">
          <span className="daemon-row-name">{label}</span>
          <span className="daemon-row-meta">
            <span className="daemon-row-id" title={daemon.id} data-row-index={rowIndex + 1}>
              {daemon.id.slice(0, 8)}
            </span>
            {metaParts.map((part) => <span key={part}>{part}</span>)}
            {showHealth && daemon.health_reason && (
              <span className="daemon-row-health">{humanizeToken(daemon.health_reason)}</span>
            )}
          </span>
        </span>
        <span className="daemon-col-status">
          <Badge intent={daemonStatusIntent(daemon.status)} dot testId={`daemon-row-status-${daemon.id}`}>
            {daemonStatusLabel(daemon.status)}
          </Badge>
        </span>
        <span className="daemon-col" data-testid={`daemon-row-projects-${daemon.id}`}>
          <ProjectsCell known={projectLocations} daemonId={daemon.id} />
        </span>
        <span className="daemon-col daemon-col-wide">
          <DaemonCell value={formatDaemonCapabilityReadiness(daemon.capabilities)} emptyWhen="Unknown" emptyTitle="Capabilities unknown" />
        </span>
        <span className="daemon-col daemon-col-wide">
          <DaemonCell
            value={daemon.max_concurrency == null ? null : `${String(daemon.max_concurrency)} at once`}
            emptyTitle="No concurrency limit"
          />
        </span>
        <span className="daemon-col daemon-col-seen">
          <DaemonCell
            value={daemon.last_seen_at ? formatDaemonHeartbeatAge(daemon.last_seen_at) : null}
            emptyTitle="Never seen"
          />
        </span>
      </button>
    </div>
  );
}

export interface DaemonGroup {
  status: string;
  daemons: Daemon[];
}

export function DaemonFleetList(p: {
  isLoading: boolean;
  error: string | null;
  errorKind: string | null;
  totalCount: number;
  filteredDaemons: Daemon[];
  groups: DaemonGroup[];
  projectLocations: ProjectLocations | null;
  selectedDaemonId: string | null;
  isGroupCollapsed: (status: string) => boolean;
  onToggleGroup: (status: string) => void;
  onSelectDaemon: (id: string) => void;
  onRefetch: () => void;
}) {
  if (p.isLoading && p.totalCount === 0) {
    return (
      <div className="flex justify-center py-12" role="status" aria-label="Loading daemon fleet" data-testid="daemon-fleet-loading">
        <Spinner />
      </div>
    );
  }
  if (p.error && p.totalCount === 0) {
    return (
      <div data-testid="daemon-fleet-error">
        <EmptyState
          title={p.errorKind === "no_backend" ? "Fleet unavailable" : "Could not load daemon fleet"}
          description={p.error}
          action={<Button variant="secondary" onClick={p.onRefetch} data-testid="daemon-fleet-retry">Retry</Button>}
        />
      </div>
    );
  }
  if (p.totalCount === 0) {
    return (
      <div data-testid="daemon-fleet-empty">
        <EmptyState title="No daemons enrolled" description="This account does not have any daemon records yet." />
      </div>
    );
  }

  return (
    <>
      {p.error && (
        <div
          className="mb-3 flex flex-wrap items-center justify-between gap-2 rounded-[var(--radius-md)] border border-[var(--color-warn)]/40 bg-[var(--color-warn-wash)] px-3 py-2 text-secondary text-[var(--color-warn)]"
          role="status"
          data-testid="daemon-fleet-stale"
        >
          <span>Showing the last known fleet data. {p.error}</span>
          <Button variant="ghost" size="sm" onClick={p.onRefetch} data-testid="daemon-fleet-retry">Retry</Button>
        </div>
      )}
      {p.filteredDaemons.length === 0 ? (
        <div data-testid="daemon-fleet-no-matches">
          <EmptyState title="No matching daemons" description="Try a different search or status filter." />
        </div>
      ) : (
        <>
          <div className="daemon-list-head" aria-hidden>
            <span>Daemon</span>
            <span>Status</span>
            <span>Projects</span>
            <span className="daemon-col-wide">Capabilities</span>
            <span className="daemon-col-wide">Concurrency</span>
            <span className="daemon-col-seen">Last seen</span>
          </div>
          {p.groups.map((group) => {
            const collapsed = p.isGroupCollapsed(group.status);
            return (
              <section key={group.status} className="mb-5 last:mb-0" aria-labelledby={`daemon-group-${group.status}`} data-testid={`daemon-group-${group.status}`}>
                <button
                  type="button"
                  className="daemon-group-head"
                  aria-expanded={!collapsed}
                  onClick={() => { p.onToggleGroup(group.status); }}
                  data-testid={`daemon-group-toggle-${group.status}`}
                >
                  <svg aria-hidden="true" viewBox="0 0 24 24" className="daemon-group-chev" fill="none" stroke="currentColor" strokeWidth={2.2} strokeLinecap="round" strokeLinejoin="round">
                    <path d="m9 6 6 6-6 6" />
                  </svg>
                  <h2 id={`daemon-group-${group.status}`}>{daemonStatusLabel(group.status)}</h2>
                  <span className="daemon-group-count" data-testid={`daemon-group-count-${group.status}`}>{group.daemons.length}</span>
                </button>
                {!collapsed && (
                  <div className="space-y-1">
                    {group.daemons.map((daemon) => (
                      <DaemonRow
                        key={daemon.id}
                        daemon={daemon}
                        projectLocations={p.projectLocations}
                        rowIndex={p.filteredDaemons.findIndex((item) => item.id === daemon.id)}
                        selected={p.selectedDaemonId === daemon.id}
                        onSelect={p.onSelectDaemon}
                      />
                    ))}
                  </div>
                )}
              </section>
            );
          })}
        </>
      )}
    </>
  );
}
