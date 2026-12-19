import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Daemon, DaemonBootstrap, DaemonNameUpdate } from "../bindings";
import { Badge } from "../components/atoms/Badge";
import { Input } from "../components/atoms/Input";
import { DaemonEnrollmentModal } from "../components/Daemons/DaemonEnrollmentModal";
import { DaemonInspector } from "../components/Daemons/DaemonInspector";
import type { DaemonLifecycleAction } from "../components/Daemons/DaemonLifecycleStatus";
import {
  daemonRequiresReenrollment,
  filterDaemons,
  groupDaemonsByStatus,
} from "../daemons/filters";
import {
  useDaemonDetail,
  useDaemonEnrollmentMetadata,
} from "../hooks/useDaemonDetail";
import { useDaemonFleet } from "../hooks/useDaemonFleet";
import { useDaemonMutations } from "../hooks/useDaemonMutations";
import { usePanelExitTransition } from "../hooks/usePanelExitTransition";
import { useShellHeader } from "../hooks/useShellHeader";
import { useWebSocketStatus } from "../hooks/useWebSocketStatus";
import { DaemonFleetList } from "./daemons/DaemonFleetList";

const INITIALLY_COLLAPSED = ["removed"];
const NOOP_RESET = () => undefined;

function mergeDetailDaemon(
  fleetLoading: boolean,
  connectionId: string | null,
  selectedDaemonId: string | null,
  selectedFleetDaemon: Daemon | null,
  detail: ReturnType<typeof useDaemonDetail>
): Daemon | null {
  if (detail.connectionId !== connectionId) return null;
  if (!fleetLoading && selectedDaemonId !== null && !selectedFleetDaemon) return null;
  if (detail.isLoading) return selectedFleetDaemon;
  if (detail.data && selectedFleetDaemon) {
    return {
      ...detail.data,
      status: selectedFleetDaemon.status,
      enrolled_at: selectedFleetDaemon.enrolled_at,
      removed_at: selectedFleetDaemon.removed_at,
      updated_at: selectedFleetDaemon.updated_at,
    };
  }
  return detail.data;
}

function useReconnectRefetch(connectionId: string | null, refetch: () => void) {
  const websocketStatus = useWebSocketStatus();
  const prevStatus = useRef<string | null>(null);
  useEffect(() => {
    const previous = prevStatus.current;
    prevStatus.current = websocketStatus;
    if (previous !== null && previous !== "connected" && websocketStatus === "connected" && connectionId) {
      refetch();
    }
  }, [connectionId, refetch, websocketStatus]);
}

function useDaemonActions(
  closeInspector: () => void,
  onBootstrap: (bootstrap: DaemonBootstrap) => void
) {
  const [daemonAction, setDaemonAction] = useState<"rename" | "max_concurrency" | "reissue" | "unregister" | null>(null);
  const [lastLifecycleAction, setLastLifecycleAction] = useState<DaemonLifecycleAction | null>(null);
  const mutations = useDaemonMutations();
  const reset = mutations.reset as (() => void) | undefined ?? NOOP_RESET;

  const handleRename = useCallback(async (daemonId: string, name: DaemonNameUpdate) => {
    setLastLifecycleAction("rename");
    setDaemonAction("rename");
    try { return Boolean(await mutations.renameDaemon(daemonId, name)); }
    finally { setDaemonAction(null); }
  }, [mutations]);

  const handleReissue = useCallback(async (daemonId: string) => {
    setLastLifecycleAction(null);
    setDaemonAction("reissue");
    try {
      const bootstrap = await mutations.rotateDaemonCredentials(daemonId);
      if (bootstrap) onBootstrap(bootstrap);
    } finally { setDaemonAction(null); }
  }, [mutations, onBootstrap]);

  const handleMaxConcurrencyChange = useCallback(async (daemonId: string, maxConcurrency: number | null) => {
    setDaemonAction("max_concurrency");
    try {
      const updated =
        maxConcurrency === null
          ? await mutations.clearDaemonMaxConcurrency(daemonId)
          : await mutations.setDaemonMaxConcurrency(daemonId, maxConcurrency);
      return Boolean(updated);
    } finally { setDaemonAction(null); }
  }, [mutations]);

  const handleUnregister = useCallback(async (daemonId: string) => {
    setLastLifecycleAction("unregister");
    setDaemonAction("unregister");
    try {
      const removed = await mutations.unregisterDaemon(daemonId);
      if (removed) closeInspector();
      return Boolean(removed);
    } finally { setDaemonAction(null); }
  }, [closeInspector, mutations]);

  return {
    daemonAction,
    lastLifecycleAction,
    setLastLifecycleAction,
    reset,
    isBusy: mutations.isBusy,
    error: mutations.error,
    errorKind: mutations.errorKind,
    handleRename,
    handleReissue,
    handleMaxConcurrencyChange,
    handleUnregister,
  };
}

export function DaemonsPage() {
  useShellHeader("Daemons");
  const fleet = useDaemonFleet();
  const [search, setSearch] = useState("");
  const [collapsedGroups, setCollapsedGroups] = useState<ReadonlySet<string>>(() => new Set(INITIALLY_COLLAPSED));
  const [selectedDaemonId, setSelectedDaemonId] = useState<string | null>(null);
  const [enrollmentOpen, setEnrollmentOpen] = useState(false);
  const [enrollmentBootstrap, setEnrollmentBootstrap] = useState<DaemonBootstrap | null>(null);
  const previousConnectionId = useRef<string | null | undefined>(undefined);
  const rowRefs = useRef<Record<string, HTMLButtonElement | null>>({});

  useReconnectRefetch(fleet.connectionId, fleet.refetch);

  const filteredDaemons = useMemo(() => filterDaemons(fleet.daemons, search, "all"), [fleet.daemons, search]);
  const groups = useMemo(() => groupDaemonsByStatus(filteredDaemons), [filteredDaemons]);
  const isGroupCollapsed = useCallback(
    (status: string) => !search.trim() && collapsedGroups.has(status),
    [collapsedGroups, search]
  );
  const visibleDaemons = useMemo(
    () => groups.flatMap((g) => (isGroupCollapsed(g.status) ? [] : g.daemons)),
    [groups, isGroupCollapsed]
  );
  const toggleGroup = (status: string) => {
    setCollapsedGroups((cur) => {
      const next = new Set(cur);
      if (next.has(status)) next.delete(status);
      else next.add(status);
      return next;
    });
  };

  const selectedFleetDaemon = useMemo(
    () => fleet.daemons.find((d) => d.id === selectedDaemonId) ?? null,
    [fleet.daemons, selectedDaemonId]
  );
  const detail = useDaemonDetail(selectedDaemonId);
  const enrollment = useDaemonEnrollmentMetadata(selectedDaemonId);
  const selectedDetailDaemon = mergeDetailDaemon(
    fleet.isLoading, fleet.connectionId, selectedDaemonId, selectedFleetDaemon, detail
  );

  const onBootstrap = useCallback((bootstrap: DaemonBootstrap) => {
    setEnrollmentBootstrap(bootstrap);
    setEnrollmentOpen(true);
  }, []);
  const clearInspectorRef = useRef<() => void>(() => undefined);
  const actions = useDaemonActions(() => { clearInspectorRef.current(); }, onBootstrap);
  const closeInspector = useCallback(() => {
    setSelectedDaemonId(null);
    actions.setLastLifecycleAction(null);
    actions.reset();
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
  }, [actions]);
  clearInspectorRef.current = closeInspector;

  useEffect(() => {
    if (selectedDaemonId !== null && !fleet.isLoading && !selectedFleetDaemon) setSelectedDaemonId(null);
  }, [fleet.isLoading, selectedDaemonId, selectedFleetDaemon]);

  useEffect(() => {
    const prev = previousConnectionId.current;
    previousConnectionId.current = fleet.connectionId;
    if (prev !== undefined && prev !== fleet.connectionId) setSelectedDaemonId(null);
  }, [fleet.connectionId]);

  const { reset: resetActions, setLastLifecycleAction } = actions;

  useEffect(() => {
    setLastLifecycleAction(null);
    resetActions();
  }, [resetActions, setLastLifecycleAction, selectedDaemonId]);

  const inspector = usePanelExitTransition(selectedDaemonId !== null, 180);

  const handleRowKeyDown = useCallback((event: React.KeyboardEvent, daemonId: string) => {
    const idx = visibleDaemons.findIndex((d) => d.id === daemonId);
    const targetIdx =
      event.key === "ArrowDown" ? Math.min(visibleDaemons.length - 1, idx + 1)
      : event.key === "ArrowUp" ? Math.max(0, idx - 1)
      : event.key === "Home" ? 0
      : event.key === "End" ? visibleDaemons.length - 1
      : -1;
    if (targetIdx < 0) return;
    event.preventDefault();
    const target = visibleDaemons.at(targetIdx);
    if (!target || target.id === daemonId) return;
    setSelectedDaemonId(target.id);
    window.requestAnimationFrame(() => rowRefs.current[target.id]?.focus());
  }, [visibleDaemons]);

  return (
    <div className="daemons-page flex min-h-0 flex-1 bg-[var(--surface-content)]" data-testid="daemons-page">
      <main className="flex min-w-0 flex-1 flex-col" aria-label="Daemon fleet">
        <h1 className="sr-only">Daemons</h1>
        <div className="daemons-toolbar">
          <div className="flex flex-wrap items-center gap-3">
            <label className="daemons-search" htmlFor="daemon-search">
              <span className="sr-only">Search daemons</span>
              <Input
                id="daemon-search"
                type="search"
                value={search}
                onChange={(e) => { setSearch(e.target.value); }}
                placeholder="Search name, host, OS or ID"
                aria-label="Search daemons"
                data-testid="daemons-search"
              />
            </label>
            <button
              type="button"
              className="ctl ctl-outline daemon-register"
              onClick={() => { setEnrollmentBootstrap(null); setEnrollmentOpen(true); }}
              data-testid="daemon-register"
            >
              <svg aria-hidden="true" viewBox="0 0 24 24" className="h-3.5 w-3.5" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round">
                <path d="M12 5v14M5 12h14" />
              </svg>
              Register daemon
            </button>
          </div>
          {(fleet.isRefreshing || fleet.error) && (
            <div className="flex items-center gap-2 text-secondary text-[var(--color-fg-mute)]">
              {fleet.isRefreshing && <span role="status" data-testid="daemon-fleet-refreshing">Refreshing…</span>}
              <Badge intent={fleet.error ? "warning" : "neutral"} testId="daemon-fleet-sync-state">
                {fleet.error ? "Stale data" : "Fleet snapshot"}
              </Badge>
            </div>
          )}
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto p-3" role="group" aria-label="Daemons" data-testid="daemon-fleet-list">
          <DaemonFleetList
            isLoading={fleet.isLoading}
            error={fleet.error}
            errorKind={fleet.errorKind}
            totalCount={fleet.daemons.length}
            filteredDaemons={filteredDaemons}
            groups={groups}
            selectedDaemonId={selectedDaemonId}
            rowRefs={rowRefs}
            isGroupCollapsed={isGroupCollapsed}
            onToggleGroup={toggleGroup}
            onSelectDaemon={setSelectedDaemonId}
            onRowKeyDown={handleRowKeyDown}
            onRefetch={fleet.refetch}
          />
        </div>
      </main>
      {inspector.mounted && (
        <DaemonInspector
          daemon={selectedDetailDaemon}
          isLoading={detail.isLoading}
          error={detail.error}
          errorKind={detail.errorKind}
          actionError={actions.error}
          actionErrorKind={actions.errorKind}
          lifecycleAction={actions.lastLifecycleAction}
          isBusy={actions.isBusy}
          isRenaming={actions.daemonAction === "rename"}
          isUpdatingMaxConcurrency={actions.daemonAction === "max_concurrency"}
          isReissuing={actions.daemonAction === "reissue"}
          isUnregistering={actions.daemonAction === "unregister"}
          reenrollmentRequired={enrollment.connectionId === fleet.connectionId && daemonRequiresReenrollment(enrollment.data)}
          closing={inspector.closing}
          onClose={closeInspector}
          onRename={actions.handleRename}
          onMaxConcurrencyChange={actions.handleMaxConcurrencyChange}
          onReissue={(id) => { void actions.handleReissue(id); }}
          onUnregister={actions.handleUnregister}
          onExitAnimationEnd={inspector.onAnimationEnd}
        />
      )}
      <DaemonEnrollmentModal
        open={enrollmentOpen}
        initialBootstrap={enrollmentBootstrap}
        onClose={() => { setEnrollmentOpen(false); setEnrollmentBootstrap(null); }}
      />
    </div>
  );
}
