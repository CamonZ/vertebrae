import { listen } from "@tauri-apps/api/event";
import { projectLogs, setProjectLogs } from "../stores/sessionLogStore";
import { selectProjectScope } from "../stores/projectScopedStores";
import { queryClient, queryKeys } from "../query";
import { createMockTaskRun, testProjectScope } from "../test/test-utils";
import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  Notification,
  NotificationChangedEvent,
  NotificationPage,
} from "../bindings";
import { useNotificationStore } from "../stores";
import { resetProjectScopedStores } from "../stores/projectScopedStores";

const mockListProjectNotifications = vi.fn();
const mockMarkNotificationsRead = vi.fn();
const mockGetExecutionLogs = vi.fn();
const mockGetTaskRuns = vi.fn();
let changeHandler:
  | ((event: { payload: NotificationChangedEvent }) => void)
  | null = null;
vi.mock("../bindings", () => ({
  commands: {
    getWebsocketStatus: async () => ({ status: "ok", data: "disconnected" }),
    getExecutionLogs: (...args: unknown[]) => mockGetExecutionLogs(...args),
    getTaskRuns: (...args: unknown[]) => mockGetTaskRuns(...args),
    listProjectNotifications: (...args: unknown[]) =>
      mockListProjectNotifications(...args),
    markNotificationsRead: (...args: unknown[]) =>
      mockMarkNotificationsRead(...args),
  },
  events: {
    notificationChangedEvent: {
      listen: (
        handler: (event: { payload: NotificationChangedEvent }) => void
      ) => {
        changeHandler = handler;
        return Promise.resolve(() => {});
      },
    },
  },
}));

import {
  recoverAccountConnection,
  useAccountReconnect,
} from "./useAccountReconnect";
import {
  NOTIFICATION_BATCH_SIZE,
  markDurableNotificationsRead,
  useNotificationChangeListener,
} from "./useNotificationChangeListener";

const PROJECT = "76267e24-a4e4-4230-88f1-33bd69cfd5ff";

function notification(
  n: number,
  overrides: Partial<Notification> = {}
): Notification {
  return {
    id: `00000000-0000-4000-8000-${n.toString(16).padStart(12, "0")}`,
    project_id: PROJECT,
    message: `Task [${n}](vtb://task/${n}) has completed.`,
    severity: "success",
    inserted_at: new Date(Date.UTC(2026, 9, 14, 20, 0, n))
      .toISOString()
      .replace(".000Z", ".000001Z"),
    read_at: null,
    ...overrides,
  };
}

function page(
  notifications: Notification[],
  has_more = false
): { status: "ok"; data: NotificationPage } {
  return { status: "ok", data: { notifications, has_more } };
}

function durableIds() {
  return useNotificationStore
    .getState()
    .notifications.filter((held) => held.durable)
    .map((held) => held.id);
}

function emit(payload: NotificationChangedEvent) {
  act(() => changeHandler!({ payload }));
}

describe("useNotificationChangeListener", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.spyOn(console, "warn").mockImplementation(() => {});
    changeHandler = null;
    resetProjectScopedStores();
    useNotificationStore.setState({ notifications: [] });
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("loads every page of unread history when the project scope starts", async () => {
    mockListProjectNotifications
      .mockResolvedValueOnce(page([notification(1), notification(2)], true))
      .mockResolvedValueOnce(page([notification(3)]));

    renderHook(() => useNotificationChangeListener());

    await waitFor(() => expect(durableIds()).toHaveLength(3));
    expect(mockListProjectNotifications.mock.calls).toEqual([
      [null, null, NOTIFICATION_BATCH_SIZE, true],
      [
        notification(2).inserted_at,
        notification(2).id,
        NOTIFICATION_BATCH_SIZE,
        true,
      ],
    ]);
    const [first] = useNotificationStore.getState().notifications;
    expect(first).toMatchObject({
      id: notification(1).id,
      message: notification(1).message,
      type: "success",
      read: false,
      durable: { insertedAt: notification(1).inserted_at, readAt: null },
    });
  });

  it("recovers after a reconnect from a rewound cursor without duplicates", async () => {
    mockListProjectNotifications.mockResolvedValueOnce(
      page([notification(10)])
    );
    renderHook(() => useNotificationChangeListener());
    await waitFor(() => expect(durableIds()).toHaveLength(1));

    mockListProjectNotifications.mockResolvedValueOnce(
      page([notification(10), notification(11)])
    );
    act(recoverAccountConnection);

    await waitFor(() => expect(durableIds()).toHaveLength(2));
    expect(mockListProjectNotifications).toHaveBeenLastCalledWith(
      "2026-10-14T20:00:05.000Z",
      "00000000-0000-0000-0000-000000000000",
      NOTIFICATION_BATCH_SIZE,
      false
    );
    expect(durableIds()).toEqual([notification(10).id, notification(11).id]);
  });

  it("recovers both projects on rejoin and preserves another connection's cache", async () => {
    const background = { ...testProjectScope, project_id: "background" };
    const other = { ...testProjectScope, connection_id: "retired" };
    for (const scope of [testProjectScope, background, other]) {
      queryClient.setQueryData(queryKeys.tasks.list(scope, null), []);
    }
    selectProjectScope({ scope: background, same_connection: true });
    const dismissed = notification(1);
    const stale = notification(2);
    useNotificationStore
      .getState()
      .upsertDurableNotifications([dismissed, stale]);
    useNotificationStore.getState().removeNotification(dismissed.id);
    selectProjectScope({ scope: testProjectScope, same_connection: true });
    const run = createMockTaskRun({ project_id: background.project_id });
    const runsKey = queryKeys.taskRuns.byTask(background, run.task_id);
    queryClient.setQueryData(runsKey, [run]);
    const completed = { ...run, status: "completed" as const };
    mockGetTaskRuns.mockResolvedValue({ status: "ok", data: [completed] });
    mockListProjectNotifications.mockResolvedValue(page([]));
    act(recoverAccountConnection);
    for (const scope of [testProjectScope, background]) {
      expect(
        queryClient.getQueryState(queryKeys.tasks.list(scope, null))
          ?.isInvalidated
      ).toBe(true);
    }
    expect(
      queryClient.getQueryState(queryKeys.tasks.list(other, null))
        ?.isInvalidated
    ).toBe(false);
    expect(mockListProjectNotifications).toHaveBeenCalledOnce();
    expect(mockGetTaskRuns).toHaveBeenCalledWith(run.task_id, background);
    await waitFor(() =>
      expect(queryClient.getQueryData(runsKey)).toEqual([completed])
    );
    selectProjectScope({ scope: background, same_connection: true });
    expect(durableIds()).toEqual([]);
    useNotificationStore
      .getState()
      .upsertDurableNotifications([dismissed, stale]);
    expect(durableIds()).toEqual([stale.id]);
  });

  it("recovers execution logs once per reconnect and ignores a retired socket", async () => {
    const background = { ...testProjectScope, project_id: "background" };
    const row = {
      id: "missed",
      step_execution_id: "run",
      content: "finished",
      created_at: "2026-01-01T00:00:00Z",
    };
    mockGetExecutionLogs.mockResolvedValue({ status: "ok", data: [row] });
    mockListProjectNotifications.mockResolvedValue(page([]));
    setProjectLogs(testProjectScope, "run", []);
    selectProjectScope({ scope: background, same_connection: true });
    setProjectLogs(background, "run", []);
    const { unmount } = renderHook(() => useAccountReconnect());
    const socket = vi.mocked(listen).mock.calls.at(-1)![1];
    const emitStatus = (payload: string) =>
      act(async () => {
        socket({ event: "websocket-state-changed", id: 1, payload });
      });
    await emitStatus("connected");
    expect(projectLogs(background).logsByExecutionId.run.logs).toEqual([row]);
    expect(projectLogs(testProjectScope).logsByExecutionId.run.logs).toEqual([
      row,
    ]);
    await emitStatus("connected");
    expect(mockGetExecutionLogs).toHaveBeenCalledTimes(2);
    await emitStatus("reconnecting");
    await emitStatus("connected");
    expect(mockGetExecutionLogs).toHaveBeenCalledTimes(4);
    act(() =>
      resetProjectScopedStores(false, { ...background, connection_id: "new" })
    );
    await emitStatus("connected");
    expect(mockListProjectNotifications).toHaveBeenCalledTimes(2);
    unmount();
  });

  it("applies realtime creates, reads and deletes by notification ID", async () => {
    mockListProjectNotifications.mockResolvedValue(page([]));
    renderHook(() => useNotificationChangeListener());
    await waitFor(() => expect(changeHandler).not.toBeNull());

    emit({
      scope: { ...testProjectScope },
      change_type: "Created",
      notification: notification(1),
    });
    emit({
      scope: { ...testProjectScope },
      change_type: "Created",
      notification: notification(1),
    });
    expect(durableIds()).toEqual([notification(1).id]);

    const readAt = "2026-10-14T21:00:00.000000Z";
    emit({
      scope: { ...testProjectScope },
      change_type: "Updated",
      notification: notification(1, { read_at: readAt }),
    });
    // An update for a notification that is not held does not insert it.
    emit({
      scope: { ...testProjectScope },
      change_type: "Updated",
      notification: notification(2, { read_at: readAt }),
    });
    expect(useNotificationStore.getState().notifications).toEqual([
      expect.objectContaining({
        id: notification(1).id,
        read: true,
        durable: { insertedAt: notification(1).inserted_at, readAt },
      }),
    ]);

    emit({
      scope: { ...testProjectScope },
      change_type: "Deleted",
      notification: notification(1),
    });
    expect(durableIds()).toEqual([]);
  });

  it("keeps dismissed notifications hidden when history repeats them", async () => {
    mockListProjectNotifications.mockResolvedValueOnce(
      page([notification(1), notification(2)])
    );
    renderHook(() => useNotificationChangeListener());
    await waitFor(() => expect(durableIds()).toHaveLength(2));

    act(() =>
      useNotificationStore.getState().removeNotification(notification(2).id)
    );
    mockListProjectNotifications.mockResolvedValueOnce(
      page([notification(1), notification(2)])
    );
    act(recoverAccountConnection);

    await waitFor(() =>
      expect(mockListProjectNotifications).toHaveBeenCalledTimes(2)
    );
    expect(durableIds()).toEqual([notification(1).id]);
  });

  it("drops history and events that arrive after a project switch", async () => {
    let resolveHistory: (value: ReturnType<typeof page>) => void = () => {};
    mockListProjectNotifications.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveHistory = resolve;
      })
    );
    const { rerender } = renderHook(() => useNotificationChangeListener());
    await waitFor(() => expect(changeHandler).not.toBeNull());
    const staleHandler = changeHandler!;

    mockListProjectNotifications.mockResolvedValue(page([]));
    act(() => resetProjectScopedStores());
    rerender();
    await act(async () => resolveHistory(page([notification(1)])));
    act(() =>
      staleHandler({
        payload: {
          scope: { ...testProjectScope },
          change_type: "Created",
          notification: notification(2),
        },
      })
    );

    expect(durableIds()).toEqual([]);
  });

  it("keeps ephemeral activity across a project switch", () => {
    act(() => {
      useNotificationStore.getState().addNotification({
        message: "Task updated",
        type: "info",
        entity: "task",
        entityId: "task-1",
      });
      useNotificationStore
        .getState()
        .upsertDurableNotifications([notification(1)]);
      resetProjectScopedStores();
    });

    expect(useNotificationStore.getState().notifications).toEqual([
      expect.objectContaining({ message: "Task updated" }),
    ]);
  });
});

describe("markDurableNotificationsRead", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.spyOn(console, "warn").mockImplementation(() => {});
    resetProjectScopedStores();
    useNotificationStore.setState({ notifications: [] });
  });

  it("marks read in batches and applies what Sacrum returns", async () => {
    const held = Array.from({ length: 201 }, (_, n) => notification(n));
    useNotificationStore.getState().upsertDurableNotifications(held);
    const readAt = "2026-10-14T21:00:00.000000Z";
    mockMarkNotificationsRead.mockImplementation(async (ids: string[]) => ({
      status: "ok",
      data: ids.map((id) => ({ ...notification(0), id, read_at: readAt })),
    }));

    const ids = held.map((n) => n.id);
    await expect(markDurableNotificationsRead(ids)).resolves.toBe(true);

    expect(
      mockMarkNotificationsRead.mock.calls.map(([batch]) => batch.length)
    ).toEqual([200, 1]);
    expect(
      useNotificationStore.getState().notifications.every((n) => n.read)
    ).toBe(true);
  });

  it("leaves notifications unread when Sacrum refuses", async () => {
    useNotificationStore
      .getState()
      .upsertDurableNotifications([notification(1)]);
    mockMarkNotificationsRead.mockResolvedValue({
      status: "error",
      error: { message: "offline" },
    });

    await expect(
      markDurableNotificationsRead([notification(1).id])
    ).resolves.toBe(false);

    expect(useNotificationStore.getState().notifications[0].read).toBe(false);
  });
});
