import { useCallback, useEffect, useState } from "react";
import { commands, events } from "../bindings";
import {
  canSendChatCommands,
  type DaemonConnectionState,
} from "../chat/daemonConnectionState";
import {
  getConnectionGeneration,
  useProjectScopeStore,
} from "../stores/projectSelection";

const INITIAL_STATE: DaemonConnectionState = { kind: "reconnecting", attempt: 0 };
const DEFAULT_RECONNECT_WAIT_MS = 5_000;

let latestDaemonConnectionState: DaemonConnectionState | null = null;
const daemonStateListeners = new Set<() => void>();

function setLatestDaemonConnectionState(
  next: DaemonConnectionState | null,
): void {
  latestDaemonConnectionState = next;
  for (const listener of [...daemonStateListeners]) {
    listener();
  }
}

/**
 * Returns whether local chat command submission is currently allowed.
 *
 * When the daemon connection state has been observed from Tauri (via initial
 * query or `daemon-connection-state-event`), commands are gated strictly on
 * `canSendChatCommands(state)`. When unobserved (e.g. isolated unit tests
 * without Tauri IPC mocks), defaults to `true`.
 */
export function canSendChatCommandsNow(): boolean {
  return latestDaemonConnectionState === null
    ? true
    : canSendChatCommands(latestDaemonConnectionState);
}

/**
 * Waits briefly for a transient `reconnecting` daemon state to become
 * `connected` before sending a chat command.
 *
 * Returns `true` immediately when commands can already be sent (including
 * when the connection state is unobserved in isolated tests). Returns `false`
 * immediately for terminal non-connected states (`version_mismatch`,
 * `unavailable`), when `connectionGeneration` changes, or on timeout.
 */
export function waitForChatCommandsReady(
  options: { timeoutMs?: number; generation?: number } = {},
): Promise<boolean> {
  const { timeoutMs = DEFAULT_RECONNECT_WAIT_MS, generation } = options;
  const isStale = () =>
    generation !== undefined && generation !== getConnectionGeneration();

  if (isStale()) return Promise.resolve(false);
  if (canSendChatCommandsNow()) return Promise.resolve(true);
  if (latestDaemonConnectionState?.kind !== "reconnecting") {
    return Promise.resolve(false);
  }

  return new Promise((resolve) => {
    let settled = false;
    let unsubscribeScope: (() => void) | undefined;
    const timer: { id?: ReturnType<typeof setTimeout> } = {};

    const finish = (ready: boolean) => {
      if (settled) return;
      settled = true;
      daemonStateListeners.delete(check);
      unsubscribeScope?.();
      if (timer.id !== undefined) clearTimeout(timer.id);
      resolve(ready);
    };

    const check = () => {
      if (isStale()) {
        finish(false);
      } else if (canSendChatCommandsNow()) {
        finish(true);
      } else if (latestDaemonConnectionState?.kind !== "reconnecting") {
        finish(false);
      }
    };

    daemonStateListeners.add(check);
    if (generation !== undefined) {
      unsubscribeScope = useProjectScopeStore.subscribe(() => {
        if (isStale()) finish(false);
      });
    }
    timer.id = setTimeout(() => { finish(false); }, timeoutMs);
    check();
  });
}

/** Test helper for setting or clearing the observed daemon connection state. */
export function setDaemonConnectionStateForTest(
  state: DaemonConnectionState | null,
): void {
  setLatestDaemonConnectionState(state);
}

export function useDaemonConnectionState() {
  const [state, setState] = useState<DaemonConnectionState>(INITIAL_STATE);

  const applyState = useCallback((next: DaemonConnectionState) => {
    setLatestDaemonConnectionState(next);
    setState(next);
  }, []);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;

    void commands
      .getDaemonConnectionState()
      .then((res) => {
        if (active && res.status === "ok") {
          applyState(res.data);
        }
      })
      .catch(() => {
        // Ignore in test environments without Tauri IPC mocks.
      });

    void events.daemonConnectionStateEvent
      .listen((event) => {
        if (active) {
          applyState(event.payload);
        }
      })
      .then((fn) => {
        if (active) {
          unlisten = fn;
        } else {
          fn();
        }
      })
      .catch(() => {
        // Ignore in test environments without Tauri event mocks.
      });

    return () => {
      active = false;
      unlisten?.();
    };
  }, [applyState]);

  const reconnect = useCallback(async () => {
    const res = await commands.reconnectDaemonChatRuntime();
    if (res.status === "ok") {
      applyState(res.data);
    }
  }, [applyState]);

  return { state, reconnect };
}
