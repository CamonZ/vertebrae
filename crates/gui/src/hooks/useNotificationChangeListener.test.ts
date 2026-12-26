import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Notification, NotificationChangedEvent, NotificationPage } from "../bindings";
import { queryClient, queryKeys } from "../query";
import { sessionLogs } from "../query/sessionLogs";
import { useNotificationStore } from "../stores";
import { resetProjectScopedStores, selectProjectScope } from "../stores/projectLifecycle";
import { createMockTaskRun, testProjectScope } from "../test/test-utils";
import { recoverAccountConnection, useAccountReconnect } from "./useAccountReconnect";
import { NOTIFICATION_BATCH_SIZE, markDurableNotificationsRead, useNotificationChangeListener } from "./useNotificationChangeListener";

const mocks = vi.hoisted(() => ({
  listen: vi.fn<(handler: (event: { payload: string }) => void) => Promise<() => void>>(),
  listProjectNotifications: vi.fn(),
  markNotificationsRead: vi.fn(),
  getExecutionLogs: vi.fn(),
  getTaskRuns: vi.fn(),
  handler: null as ((event: { payload: NotificationChangedEvent }) => void) | null,
}));

vi.mock("../localServerClient", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../localServerClient")>()),
  makeLocalServerEvent: () => ({ listen: mocks.listen }),
}));

vi.mock("../bindings", () => ({
  commands: {
    getWebsocketStatus: () => Promise.resolve({ status: "ok", data: "disconnected" }),
    getExecutionLogs: mocks.getExecutionLogs,
    getTaskRuns: mocks.getTaskRuns,
    listProjectNotifications: mocks.listProjectNotifications,
    markNotificationsRead: mocks.markNotificationsRead,
  },
  events: {
    notificationChangedEvent: {
      listen: (h: (e: { payload: NotificationChangedEvent }) => void) => { mocks.handler = h; return Promise.resolve(() => {}); },
    },
  },
}));

const notif = (n: number, overrides: Partial<Notification> = {}): Notification => ({
  id: `00000000-0000-4000-8000-${n.toString(16).padStart(12, "0")}`,
  project_id: "76267e24-a4e4-4230-88f1-33bd69cfd5ff",
  message: `Task [${String(n)}](vtb://task/${String(n)}) has completed.`,
  severity: "success",
  inserted_at: new Date(Date.UTC(2026, 9, 14, 20, 0, n)).toISOString().replace(".000Z", ".000001Z"),
  read_at: null,
  ...overrides,
});
const page = (notifications: Notification[], has_more = false): { status: "ok"; data: NotificationPage } => ({ status: "ok", data: { notifications, has_more } });
const durableIds = () => useNotificationStore.getState().notifications.filter((n) => n.durable).map((n) => n.id);
const emit = (payload: NotificationChangedEvent) => { act(() => { mocks.handler?.({ payload }); }); };

describe("useNotificationChangeListener", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.spyOn(console, "warn").mockImplementation(() => {});
    mocks.handler = null;
    resetProjectScopedStores();
    useNotificationStore.setState({ notifications: [] });
  });

  afterEach(() => { vi.restoreAllMocks(); });

  it("paginates unread history, recovers from rewound cursor, and keeps dismissed items hidden", async () => {
    mocks.listProjectNotifications.mockResolvedValueOnce(page([notif(1), notif(2)], true)).mockResolvedValueOnce(page([notif(10)]));
    renderHook(() => { useNotificationChangeListener(); });
    await waitFor(() => { expect(durableIds()).toHaveLength(3); });
    expect(mocks.listProjectNotifications.mock.calls).toEqual([
      [null, null, NOTIFICATION_BATCH_SIZE, true],
      [notif(2).inserted_at, notif(2).id, NOTIFICATION_BATCH_SIZE, true],
    ]);

    act(() => { useNotificationStore.getState().removeNotification(notif(2).id); });
    mocks.listProjectNotifications.mockResolvedValueOnce(page([notif(2), notif(10), notif(11)]));
    act(recoverAccountConnection);
    await waitFor(() => { expect(durableIds()).toContain(notif(11).id); });
    expect(mocks.listProjectNotifications).toHaveBeenLastCalledWith("2026-10-14T20:00:05.000Z", "00000000-0000-0000-0000-000000000000", NOTIFICATION_BATCH_SIZE, false);
    expect(durableIds()).not.toContain(notif(2).id);
  });

  it("recovers active & background projects on reconnect without touching other connections or retired sockets", async () => {
    const bg = { ...testProjectScope, project_id: "background" };
    const other = { ...testProjectScope, connection_id: "retired" };
    for (const s of [testProjectScope, bg, other]) queryClient.setQueryData(queryKeys.tasks.list(s, null), []);
    const run = createMockTaskRun({ project_id: bg.project_id });
    const runsKey = queryKeys.taskRuns.byTask(bg, run.task_id);
    queryClient.setQueryData(runsKey, [run]);
    const completed = { ...run, status: "completed" as const };
    mocks.getTaskRuns.mockResolvedValue({ status: "ok", data: [completed] });
    mocks.listProjectNotifications.mockResolvedValue(page([]));
    const row = { id: "missed", step_execution_id: "run", content: "finished", created_at: "2026-01-01T00:00:00Z" };
    mocks.getExecutionLogs.mockResolvedValue({ status: "ok", data: [row] });

    sessionLogs.setLogs("run", [], testProjectScope);
    selectProjectScope({ scope: bg, same_connection: true });
    sessionLogs.setLogs("run", [], bg);
    mocks.listen.mockResolvedValue(() => {});
    const { unmount } = renderHook(() => { useAccountReconnect(); });
    // Retain the original callback to simulate a late event after the scope changes.
    const socket = mocks.listen.mock.calls.at(-1)?.[0];
    if (!socket) throw new Error("Missing socket listener");
    const emitWs = (payload: string) => {
      act(() => { socket({ payload }); });
    };

    emitWs("connected");
    await waitFor(() => { expect(queryClient.getQueryData(runsKey)).toEqual([completed]); });
    expect(queryClient.getQueryState(queryKeys.tasks.list(testProjectScope, null))?.isInvalidated).toBe(true);
    expect(queryClient.getQueryState(queryKeys.tasks.list(other, null))?.isInvalidated).toBe(false);
    expect(Object.entries(sessionLogs.read(bg).logsByExecutionId).find(([k]) => k === "run")?.[1].logs).toEqual([row]);

    emitWs("connected");
    expect(mocks.getExecutionLogs).toHaveBeenCalledTimes(2);
    emitWs("reconnecting");
    emitWs("connected");
    await waitFor(() => { expect(mocks.getExecutionLogs).toHaveBeenCalledTimes(4); });

    act(() => { resetProjectScopedStores(false, { ...bg, connection_id: "new" }); });
    emitWs("connected");
    expect(mocks.listProjectNotifications).toHaveBeenCalledTimes(2);
    unmount();
  });

  it("applies realtime creates/reads/deletes, preserves ephemeral activity, and batches markDurableNotificationsRead", async () => {
    mocks.listProjectNotifications.mockResolvedValue(page([]));
    renderHook(() => { useNotificationChangeListener(); });
    await waitFor(() => { expect(mocks.handler).not.toBeNull(); });

    emit({ scope: { ...testProjectScope }, change_type: "Created", notification: notif(1) });
    emit({ scope: { ...testProjectScope }, change_type: "Created", notification: notif(1) });
    expect(durableIds()).toEqual([notif(1).id]);

    const readAt = "2026-10-14T21:00:00.000000Z";
    emit({ scope: { ...testProjectScope }, change_type: "Updated", notification: notif(1, { read_at: readAt }) });
    emit({ scope: { ...testProjectScope }, change_type: "Updated", notification: notif(2, { read_at: readAt }) });
    expect(useNotificationStore.getState().notifications).toMatchObject([{ id: notif(1).id, read: true }]);
    emit({ scope: { ...testProjectScope }, change_type: "Deleted", notification: notif(1) });
    expect(durableIds()).toEqual([]);

    const staleHandler = mocks.handler;
    act(() => {
      useNotificationStore.getState().addNotification({ message: "Task updated", type: "info", entity: "task", entityId: "task-1" });
      useNotificationStore.getState().upsertDurableNotifications([notif(1)]);
      resetProjectScopedStores();
      staleHandler?.({ scope: { ...testProjectScope }, change_type: "Created", notification: notif(2) } as never);
    });
    expect(durableIds()).toEqual([]);
    expect(useNotificationStore.getState().notifications).toMatchObject([{ message: "Task updated" }]);

    const held = Array.from({ length: 201 }, (_, n) => notif(n));
    useNotificationStore.setState({ notifications: [] });
    useNotificationStore.getState().upsertDurableNotifications(held);
    mocks.markNotificationsRead.mockImplementation((ids: string[]) => Promise.resolve({ status: "ok", data: ids.map((id) => ({ ...notif(0), id, read_at: readAt })) }));
    await expect(markDurableNotificationsRead(held.map((n) => n.id))).resolves.toBe(true);
    expect(mocks.markNotificationsRead.mock.calls.map(([b]) => (b as string[]).length)).toEqual([200, 1]);
    expect(useNotificationStore.getState().notifications.every((n) => n.read)).toBe(true);

    useNotificationStore.setState({ notifications: [] });
    useNotificationStore.getState().upsertDurableNotifications([notif(1)]);
    mocks.markNotificationsRead.mockResolvedValueOnce({ status: "error", error: { message: "offline" } });
    await expect(markDurableNotificationsRead([notif(1).id])).resolves.toBe(false);
    expect(useNotificationStore.getState().notifications.at(0)?.read).toBe(false);
  });
});
