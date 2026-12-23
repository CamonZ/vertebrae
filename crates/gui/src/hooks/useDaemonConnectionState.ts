import { useCallback, useEffect, useState } from "react";
import { commands, events } from "../bindings";
import {
  canSendChatCommands,
  type DaemonConnectionState,
} from "../chat/daemonConnectionState";

const INITIAL_STATE: DaemonConnectionState = { kind: "reconnecting", attempt: 0 };

let latestDaemonConnectionState: DaemonConnectionState | null = null;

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

/** Test helper for setting or clearing the observed daemon connection state. */
export function setDaemonConnectionStateForTest(
  state: DaemonConnectionState | null,
): void {
  latestDaemonConnectionState = state;
}

export function useDaemonConnectionState() {
  const [state, setState] = useState<DaemonConnectionState>(INITIAL_STATE);

  const applyState = useCallback((next: DaemonConnectionState) => {
    latestDaemonConnectionState = next;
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
