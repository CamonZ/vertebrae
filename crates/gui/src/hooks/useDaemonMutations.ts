import { useCallback, useRef, useState } from "react";
import { commands, type Daemon, type DaemonBootstrap, type DaemonErrorKind, type DaemonNameUpdate } from "../bindings";
import { NO_BACKEND_ERROR, assertCurrentDaemonSnapshot, daemonActionErrorMessage, daemonErrorKind, isAmbiguousDaemonError } from "../daemons/errors";
import {
  errorMessage,
  invalidateDaemonQueries,
  queryClient,
  queryKeys,
  removeDaemonFromQueryCache,
  updateDaemonInQueryCache,
  unwrapCommand,
  type DaemonInvalidationScope,
} from "../query";

interface DaemonMutationState {
  isBusy: boolean;
  error: string | null;
  errorKind: DaemonErrorKind | null;
}

const IDLE: DaemonMutationState = { isBusy: false, error: null, errorKind: null };
const REFRESH_ON_ERROR_KINDS = new Set<DaemonErrorKind>(["not_found", "terminal_state", "active_session", "ownership_unknown"]);

interface DaemonMutations extends DaemonMutationState {
  createDaemon: (name: string | null) => Promise<DaemonBootstrap | null>;
  renameDaemon: (daemonId: string, name: DaemonNameUpdate) => Promise<Daemon | null>;
  setDaemonMaxConcurrency: (daemonId: string, maxConcurrency: number) => Promise<Daemon | null>;
  clearDaemonMaxConcurrency: (daemonId: string) => Promise<Daemon | null>;
  unregisterDaemon: (daemonId: string) => Promise<Daemon | null>;
  rotateDaemonCredentials: (daemonId: string) => Promise<DaemonBootstrap | null>;
  reset: () => void;
}

export function useDaemonMutations(): DaemonMutations {
  const [state, setState] = useState<DaemonMutationState>(IDLE);
  const inFlight = useRef(0);

  const runMutation = useCallback(
    async <T extends { connection_id: string }>(
      invoke: (connectionId: string) => Promise<T>,
      scope: DaemonInvalidationScope,
      daemonId?: string,
      onSuccess?: (result: T) => void
    ): Promise<T | null> => {
      const connectionId = queryClient.getQueryData<string | null>(queryKeys.sacrumConnection()) ?? null;
      if (!connectionId) {
        setState({ isBusy: inFlight.current > 0, error: NO_BACKEND_ERROR, errorKind: "no_backend" });
        return null;
      }
      inFlight.current += 1;
      setState({ isBusy: true, error: null, errorKind: null });
      try {
        const result = await invoke(connectionId);
        assertCurrentDaemonSnapshot(connectionId, result.connection_id);
        onSuccess?.(result);
        invalidateDaemonQueries(connectionId, scope, daemonId);
        inFlight.current -= 1;
        setState({ isBusy: inFlight.current > 0, error: null, errorKind: null });
        return result;
      } catch (error) {
        const kind = daemonErrorKind(error);
        if (isAmbiguousDaemonError(kind) || (kind !== null && REFRESH_ON_ERROR_KINDS.has(kind))) {
          invalidateDaemonQueries(connectionId);
        }
        inFlight.current -= 1;
        setState({ isBusy: inFlight.current > 0, error: daemonActionErrorMessage(kind, errorMessage(error)), errorKind: kind });
        return null;
      }
    },
    []
  );

  const updateDaemon = useCallback(
    async (daemonId: string, invoke: (cid: string) => Promise<{ connection_id: string; daemon: Daemon }>) =>
      (
        await runMutation(invoke, "daemon", daemonId, (m) => {
          updateDaemonInQueryCache(m.connection_id, m.daemon);
        })
      )?.daemon ?? null,
    [runMutation]
  );

  const createDaemon = useCallback(
    async (name: string | null) =>
      (await runMutation((cid) => unwrapCommand(commands.createDaemon(cid, name)), "fleet"))?.bootstrap ?? null,
    [runMutation]
  );
  const renameDaemon = useCallback(
    (daemonId: string, name: DaemonNameUpdate) =>
      updateDaemon(daemonId, (cid) => unwrapCommand(commands.renameDaemon(cid, daemonId, name))),
    [updateDaemon]
  );
  const setDaemonMaxConcurrency = useCallback(
    (daemonId: string, maxConcurrency: number) =>
      updateDaemon(daemonId, (cid) => unwrapCommand(commands.setDaemonMaxConcurrency(cid, daemonId, maxConcurrency))),
    [updateDaemon]
  );
  const clearDaemonMaxConcurrency = useCallback(
    (daemonId: string) => updateDaemon(daemonId, (cid) => unwrapCommand(commands.clearDaemonMaxConcurrency(cid, daemonId))),
    [updateDaemon]
  );
  const unregisterDaemon = useCallback(
    async (daemonId: string) =>
      (
        await runMutation((cid) => unwrapCommand(commands.unregisterDaemon(cid, daemonId)), "daemonEnrollment", daemonId, (m) => {
          removeDaemonFromQueryCache(m.connection_id, daemonId);
        })
      )?.daemon ?? null,
    [runMutation]
  );
  const rotateDaemonCredentials = useCallback(
    async (daemonId: string) =>
      (await runMutation((cid) => unwrapCommand(commands.rotateDaemonCredentials(cid, daemonId)), "daemonEnrollment", daemonId))?.bootstrap ?? null,
    [runMutation]
  );
  const reset = useCallback(() => { setState(IDLE); }, []);

  return { ...state, createDaemon, renameDaemon, setDaemonMaxConcurrency, clearDaemonMaxConcurrency, unregisterDaemon, rotateDaemonCredentials, reset };
}
