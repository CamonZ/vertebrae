import { useRetainedEventListener } from "./useRetainedEventListener";
import { sessionLogs } from "../query/sessionLogs";
import { type SessionLogCreatedEvent, type SessionLogUpdatedEvent } from "../bindings";

/** Options for the session log change listener hook */
interface UseSessionLogChangeListenerOptions {
  /** Whether the listener is enabled (default: true) */
  enabled?: boolean;
}

/** Queue live rows in their project's query cache partition. */
export function useSessionLogChangeListener(options: UseSessionLogChangeListenerOptions = {}) {
  const { enabled = true } = options;
  const enqueue = (
    operation: "append" | "upsert",
    payload: SessionLogCreatedEvent | SessionLogUpdatedEvent
  ) => {
    const { step_execution_id, session_log } = payload;
    if (!session_log) return;
    const { scope } = payload;
    sessionLogs.enqueue(scope, { executionId: step_execution_id, operation, log: session_log });
  };

  useRetainedEventListener(
    "sessionLogCreatedEvent",
    (payload) => {
      enqueue("append", payload);
    },
    enabled
  );
  useRetainedEventListener(
    "sessionLogUpdatedEvent",
    (payload) => {
      enqueue("upsert", payload);
    },
    enabled
  );
}
