import { useRetainedEventListener } from "./useRetainedEventListener";
import { isSelectedProject } from "../stores/projectSelection";
import { updateRetainedLogs } from "../stores/sessionLogStore";
import {
  type SessionLogCreatedEvent,
  type SessionLogUpdatedEvent,
} from "../bindings";
import { useSessionLogStore } from "../stores";

/** Options for the session log change listener hook */
interface UseSessionLogChangeListenerOptions {
  /** Whether the listener is enabled (default: true) */
  enabled?: boolean;
}

/**
 * Hook that listens to session log Tauri events and writes incoming logs
 * directly to the sessionLogStore. Created events append new rows; updated
 * events upsert rows by id or logical_key. Consumers read logs from the store
 * rather than via callbacks.
 *
 * @param options - Configuration options for the listener
 */
export function useSessionLogChangeListener(
  options: UseSessionLogChangeListenerOptions = {}
) {
  const { enabled = true } = options;
  const enqueue = (
    operation: "append" | "upsert",
    payload: SessionLogCreatedEvent | SessionLogUpdatedEvent
  ) => {
    const { step_execution_id, session_log } = payload;
    if (!session_log) return;
    const { scope } = payload;
    if (!isSelectedProject(scope)) {
      updateRetainedLogs(scope, {
        executionId: step_execution_id,
        operation,
        log: session_log,
      });
      return;
    }
    const store = useSessionLogStore.getState();
    if (operation === "append") {
      store.appendLog(step_execution_id, session_log);
    } else {
      store.upsertLog(step_execution_id, session_log);
    }
  };

  useRetainedEventListener(
    "sessionLogCreatedEvent",
    (payload) => enqueue("append", payload),
    enabled
  );
  useRetainedEventListener(
    "sessionLogUpdatedEvent",
    (payload) => enqueue("upsert", payload),
    enabled
  );
}
