import { useNotificationStore } from "../stores/notificationStore";

const noticed = new Set<string>();

/** Add a notification about the app itself, at most once per session. */
export function noticeOnce(
  entityId: string,
  message: string,
  type: "info" | "warning"
): void {
  if (noticed.has(entityId)) return;
  noticed.add(entityId);

  const { notifications, addNotification } = useNotificationStore.getState();
  const shown = notifications.some(
    (each) => each.entity === "application" && each.entityId === entityId
  );
  if (!shown) {
    addNotification({ message, type, entity: "application", entityId });
  }
}

export function resetApplicationNoticesForTests(): void {
  noticed.clear();
}
