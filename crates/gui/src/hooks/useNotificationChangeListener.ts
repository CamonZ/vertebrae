import {
  listenUntilDisposed,
  belongsToCurrentConnection,
  getConnectionGeneration,
  useConnectionGeneration,
  isSelectedProject,
  getProjectScopeGeneration,
  isCurrentProjectScopeGeneration,
  useProjectScopeGeneration,
} from "../stores/projectSelection";
import { useEffect } from "react";
import { commands, events } from "../bindings";
import {
  applySelectedNotification,
  updateRetainedNotifications,
  newestDurableNotification,
  useNotificationStore,
} from "../stores/notificationStore";

/** Sacrum's largest history page and mark-read batch. */
export const NOTIFICATION_BATCH_SIZE = 200;

/**
 * How far before the newest held notification recovery resumes. Sacrum
 * stamps `inserted_at` before commit, so a notification can become visible
 * slightly after a later-stamped one; overlap is deduplicated by ID.
 */
export const NOTIFICATION_RECOVERY_REWIND_MS = 5_000;

/** Sorts before every real ID at the same timestamp. */
const NIL_UUID = "00000000-0000-0000-0000-000000000000";

function initialHistoryCursor() {
  const newest = newestDurableNotification(
    useNotificationStore.getState().notifications
  );
  if (!newest) return null;
  return {
    insertedAt: new Date(
      Date.parse(newest.insertedAt) - NOTIFICATION_RECOVERY_REWIND_MS
    ).toISOString(),
    id: NIL_UUID,
  };
}

/**
 * Load durable notification history into the store for `generation`.
 *
 * With nothing held, this loads every unread notification. Otherwise it
 * loads everything after the newest held notification, rewound by
 * {@link NOTIFICATION_RECOVERY_REWIND_MS}. Pages that arrive after a project
 * switch are dropped.
 */
async function readNotificationHistory(generation: number) {
  let after = initialHistoryCursor();
  const unreadOnly = after === null;

  for (;;) {
    const result = await commands.listProjectNotifications(
      after?.insertedAt ?? null,
      after?.id ?? null,
      NOTIFICATION_BATCH_SIZE,
      unreadOnly
    );
    if (!isCurrentProjectScopeGeneration(generation)) return;
    if (result.status === "error") {
      console.warn(
        "[NotificationChangeListener] History request failed:",
        result.error.message
      );
      return;
    }

    const { notifications, has_more } = result.data;
    useNotificationStore.getState().upsertDurableNotifications(notifications);
    const last = notifications.at(-1);
    if (!has_more || !last) return;
    after = { insertedAt: last.inserted_at, id: last.id };
  }
}

// A reconnect during the initial read needs a fresh cursor after that read lands.
const historyReads = new Map<number, { again: boolean; done: Promise<void> }>();
export function loadNotificationHistory(generation: number): Promise<void> {
  const active = historyReads.get(generation);
  if (active) {
    active.again = true;
    return active.done;
  }
  const read = { again: false, done: Promise.resolve() };
  const shouldRepeat = () =>
    read.again && isCurrentProjectScopeGeneration(generation);
  historyReads.set(generation, read);
  read.done = (async () => {
    try {
      do {
        read.again = false;
        await readNotificationHistory(generation);
      } while (shouldRepeat());
    } catch (error) {
      console.warn("Could not load notification history", error);
    } finally {
      historyReads.delete(generation);
    }
  })();
  return read.done;
}

/**
 * Mark durable notifications read in Sacrum, in batches, and apply the read
 * state Sacrum returns. A failed batch leaves its notifications unread.
 */
export async function markDurableNotificationsRead(
  ids: readonly string[]
): Promise<boolean> {
  const generation = getProjectScopeGeneration();
  for (let start = 0; start < ids.length; start += NOTIFICATION_BATCH_SIZE) {
    const result = await commands.markNotificationsRead(
      ids.slice(start, start + NOTIFICATION_BATCH_SIZE)
    );
    if (!isCurrentProjectScopeGeneration(generation)) return false;
    if (result.status === "error") {
      console.warn(
        "[NotificationChangeListener] Mark read failed:",
        result.error.message
      );
      return false;
    }
    useNotificationStore.getState().updateDurableNotifications(result.data);
  }
  return true;
}

/**
 * Keep the active project's durable notifications in the Activity store:
 * load history when the project scope starts, apply realtime changes, and
 * recover what was missed whenever the WebSocket (re)connects.
 */
export function useNotificationChangeListener(
  options: { enabled?: boolean } = {}
) {
  const { enabled = true } = options;
  const generation = useProjectScopeGeneration();
  const connection = useConnectionGeneration();
  useEffect(() => {
    if (!enabled) return;
    return listenUntilDisposed(events.notificationChangedEvent, (event) => {
      if (connection !== getConnectionGeneration()) return;
      const scope = event.payload.scope;
      if (!belongsToCurrentConnection(scope)) return;
      if (isSelectedProject(scope)) applySelectedNotification(event.payload);
      else updateRetainedNotifications(scope, event.payload);
    });
  }, [enabled, connection]);

  useEffect(() => {
    if (!enabled) return;

    void loadNotificationHistory(generation);
  }, [enabled, generation]);
}
