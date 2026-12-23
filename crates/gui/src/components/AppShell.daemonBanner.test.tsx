import { act, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DaemonConnectionState } from "../chat/daemonConnectionState";
import {
  canSendChatCommandsNow,
  setDaemonConnectionStateForTest,
} from "../hooks/useDaemonConnectionState";

type DaemonStateResult = { status: "ok"; data: DaemonConnectionState };
let daemonStateListener: ((event: { payload: DaemonConnectionState }) => void) | null = null;
const mockGetDaemonConnectionState = vi.fn<() => Promise<DaemonStateResult>>();
const mockReconnectDaemonChatRuntime = vi.fn<() => Promise<DaemonStateResult>>();

vi.mock("@tauri-apps/api/core", () => ({
  isTauri: () => false,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

vi.mock("../bindings", () => ({
  commands: {
    getDaemonConnectionState: (): Promise<DaemonStateResult> => mockGetDaemonConnectionState(),
    reconnectDaemonChatRuntime: (): Promise<DaemonStateResult> => mockReconnectDaemonChatRuntime(),
  },
  events: {
    daemonConnectionStateEvent: {
      listen: vi.fn((cb: (event: { payload: DaemonConnectionState }) => void) => {
        daemonStateListener = cb;
        return Promise.resolve(() => {
          daemonStateListener = null;
        });
      }),
    },
  },
}));

vi.mock("./Sidebar", () => ({ Sidebar: () => <aside data-testid="sidebar" /> }));
vi.mock("./Header", () => ({ Header: () => <header data-testid="header" /> }));
vi.mock("./ContentArea", () => ({
  ContentArea: ({ children }: { children: React.ReactNode }) => (
    <main data-testid="content">{children}</main>
  ),
}));
vi.mock("./ChatWindow", () => ({
  ChatWindowManager: () => null,
  FloatingChatLauncher: () => null,
}));
vi.mock("./Notifications", () => ({ NotificationsPanel: () => null }));
vi.mock("./GlobalEntityPanelHost", () => ({ GlobalEntityPanelHost: () => null }));
vi.mock("./CommandPalette", () => ({ CommandPalette: () => null }));
vi.mock("../panes/paneFocus", () => ({ startPaneFocus: () => () => {} }));

import { AppShell } from "./AppShell";

describe("AppShell daemon connection banner", () => {
  beforeEach(() => {
    daemonStateListener = null;
    setDaemonConnectionStateForTest(null);
    mockGetDaemonConnectionState.mockResolvedValue({
      status: "ok",
      data: { kind: "connected", epoch: 1 },
    });
    mockReconnectDaemonChatRuntime.mockResolvedValue({
      status: "ok",
      data: { kind: "connected", epoch: 2 },
    });
  });

  afterEach(() => {
    setDaemonConnectionStateForTest(null);
  });

  it("surfaces the banner on version_mismatch, unavailable, and reconnecting and hides it on connected", async () => {
    render(
      <AppShell>
        <div>workspace</div>
      </AppShell>,
    );

    await waitFor(() => {
      expect(screen.queryByTestId("daemon-connection-banner")).toBeNull();
    });
    expect(canSendChatCommandsNow()).toBe(true);
    expect(daemonStateListener).not.toBeNull();

    act(() => {
      daemonStateListener?.({
        payload: {
          kind: "version_mismatch",
          guiVersion: "0.9.0",
          daemonVersion: "0.8.0",
        },
      });
    });
    expect(screen.getByTestId("daemon-connection-banner")).toHaveAttribute(
      "data-daemon-state",
      "version_mismatch",
    );
    expect(canSendChatCommandsNow()).toBe(false);

    act(() => {
      daemonStateListener?.({
        payload: {
          kind: "unavailable",
          reason: "socket not found",
        },
      });
    });
    expect(screen.getByTestId("daemon-connection-banner")).toHaveAttribute(
      "data-daemon-state",
      "unavailable",
    );
    expect(canSendChatCommandsNow()).toBe(false);

    act(() => {
      daemonStateListener?.({
        payload: {
          kind: "reconnecting",
          attempt: 2,
        },
      });
    });
    expect(screen.getByTestId("daemon-connection-banner")).toHaveAttribute(
      "data-daemon-state",
      "reconnecting",
    );
    expect(canSendChatCommandsNow()).toBe(false);

    act(() => {
      daemonStateListener?.({
        payload: {
          kind: "connected",
          epoch: 2,
        },
      });
    });
    expect(screen.queryByTestId("daemon-connection-banner")).toBeNull();
    expect(canSendChatCommandsNow()).toBe(true);
  });
});
