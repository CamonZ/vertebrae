import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, fireEvent, cleanup } from "@testing-library/react";
import {
  canSendChatCommands,
  daemonBannerInfo,
  isDaemonConnected,
  type DaemonConnectionState,
} from "./daemonConnectionState";
import { DaemonConnectionBanner } from "../components/DaemonConnectionBanner";
import { lookupChat, useChatStore } from "../stores/chatStore";
import { phaseOf } from "./sessionPhase";
import {
  canSendChatCommandsNow,
  setDaemonConnectionStateForTest,
} from "../hooks/useDaemonConnectionState";

interface PendingPermissionModal {
  requestId: string;
  sessionId: string;
}

interface FuzzContext {
  connection: DaemonConnectionState;
  epoch: number;
  pendingPermissions: PendingPermissionModal[];
}

type FuzzAction =
  | { kind: "switch_project"; projectPath: string }
  | { kind: "open_tab"; projectPath: string }
  | { kind: "close_active_tab" }
  | { kind: "send_message"; text: string }
  | { kind: "interrupt_turn" }
  | { kind: "enqueue_followup"; text: string }
  | { kind: "remove_queued" }
  | { kind: "permission_request"; requestId: string }
  | { kind: "permission_resolve" }
  | { kind: "daemon_disconnect" }
  | { kind: "daemon_reconnect" }
  | { kind: "daemon_version_mismatch" }
  | { kind: "daemon_unavailable" };

function pickAction(r: number, step: number, projectPath: string): FuzzAction {
  const s = String(step);
  const actions: FuzzAction[] = [
    { kind: "switch_project", projectPath },
    { kind: "open_tab", projectPath },
    { kind: "close_active_tab" },
    { kind: "send_message", text: `msg-${s}` },
    { kind: "interrupt_turn" },
    { kind: "enqueue_followup", text: `queued-${s}` },
    { kind: "remove_queued" },
    { kind: "permission_request", requestId: `perm-${s}` },
    { kind: "permission_resolve" },
    { kind: "daemon_disconnect" },
    { kind: "daemon_reconnect" },
    { kind: "daemon_version_mismatch" },
    { kind: "daemon_unavailable" },
  ];
  return actions[r % actions.length] ?? { kind: "daemon_unavailable" };
}

function applyTabAction(ctx: FuzzContext, action: FuzzAction, step: number): boolean {
  const store = useChatStore.getState();
  const activeId = store.activeSessionId;

  if (action.kind === "switch_project") {
    store.openSession(`Project ${action.projectPath}`, action.projectPath);
    return true;
  }
  if (action.kind === "open_tab") {
    store.openSession(`Chat ${String(step)}`, action.projectPath);
    return true;
  }
  if (action.kind === "close_active_tab") {
    if (activeId) {
      store.markSessionClosed(activeId);
      ctx.pendingPermissions = ctx.pendingPermissions.filter((p) => p.sessionId !== activeId);
    }
    return true;
  }
  return false;
}

function applyTurnAction(ctx: FuzzContext, action: FuzzAction, step: number, now: string): boolean {
  const store = useChatStore.getState();
  const activeId = store.activeSessionId;

  if (action.kind === "send_message") {
    if (canSendChatCommandsNow() && activeId) {
      const backend = `backend-${activeId}`;
      const localId = `cmd-${String(step)}`;
      store.dispatch(activeId, {
        domain: "session",
        kind: "sendStarted",
        backend,
        localId,
        mode: "sending",
        text: action.text,
        echo: true,
        timestamp: now,
      });
      store.dispatch(activeId, {
        domain: "session",
        kind: "sendAccepted",
        backend,
        localId,
        streaming: true,
      });
    }
    return true;
  }
  if (action.kind === "interrupt_turn") {
    const session = activeId ? lookupChat(activeId) : undefined;
    if (activeId && session && phaseOf(session).kind === "streaming") {
      store.dispatch(activeId, {
        domain: "session",
        kind: "turnEnded",
        turnId: null,
        itemId: null,
        result: "",
        failed: false,
        interrupted: true,
        cancelChildren: true,
        summary: { kind: "session_end", costUsd: 0, durationMs: 0, numTurns: 1, timestamp: now },
        timestamp: now,
      });
      ctx.pendingPermissions = ctx.pendingPermissions.filter((p) => p.sessionId !== activeId);
    }
    return true;
  }
  return false;
}

function applyQueueAction(action: FuzzAction): boolean {
  const store = useChatStore.getState();
  const activeId = store.activeSessionId;
  if (!activeId) return action.kind === "enqueue_followup" || action.kind === "remove_queued";
  const session = lookupChat(activeId);
  if (!session) return action.kind === "enqueue_followup" || action.kind === "remove_queued";

  if (action.kind === "enqueue_followup") {
    store.enqueueQueuedMessage(activeId, action.text);
    return true;
  }
  if (action.kind === "remove_queued") {
    if (session.queuedMessages && session.queuedMessages.length > 0) {
      store.clearQueuedMessages(activeId);
    }
    return true;
  }
  return false;
}

function applyPermissionAction(ctx: FuzzContext, action: FuzzAction): boolean {
  const activeId = useChatStore.getState().activeSessionId;
  const session = activeId ? lookupChat(activeId) : undefined;

  if (action.kind === "permission_request") {
    const duplicate = ctx.pendingPermissions.some((p) => p.requestId === action.requestId);
    if (canSendChatCommandsNow() && activeId && session && !duplicate) {
      ctx.pendingPermissions.push({ requestId: action.requestId, sessionId: activeId });
    }
    return true;
  }
  if (action.kind === "permission_resolve") {
    ctx.pendingPermissions = ctx.pendingPermissions.slice(1);
    return true;
  }
  return false;
}

function applyDaemonAction(ctx: FuzzContext, action: FuzzAction): void {
  if (action.kind === "daemon_disconnect") {
    const attempt: number = ctx.connection.kind === "reconnecting" ? ctx.connection.attempt + 1 : 1;
    ctx.connection = { kind: "reconnecting", attempt };
  } else if (action.kind === "daemon_reconnect") {
    ctx.epoch += 1;
    ctx.connection = { kind: "connected", epoch: ctx.epoch };
  } else if (action.kind === "daemon_version_mismatch") {
    ctx.connection = {
      kind: "version_mismatch",
      guiVersion: "0.1.0 (protocol 1)",
      daemonVersion: "protocol 2 (schema 2)",
    };
  } else if (action.kind === "daemon_unavailable") {
    ctx.connection = { kind: "unavailable", reason: "Socket not found" };
  }
  setDaemonConnectionStateForTest(ctx.connection);
}

function assertGuiInvariants(ctx: FuzzContext): void {
  const nextStore = useChatStore.getState();
  expect(canSendChatCommandsNow()).toBe(canSendChatCommands(ctx.connection));
  expect(daemonBannerInfo(ctx.connection) === null).toBe(isDaemonConnected(ctx.connection));
  if (nextStore.activeSessionId !== null) {
    expect(lookupChat(nextStore.activeSessionId)).toBeDefined();
  }
  for (const perm of ctx.pendingPermissions) {
    expect(lookupChat(perm.sessionId)).toBeDefined();
  }
  for (const session of Object.values(nextStore.sessions)) {
    for (const queued of session.queuedMessages ?? []) {
      expect(typeof queued).toBe("string");
      expect(queued.length).toBeGreaterThan(0);
    }
  }
}

describe("DaemonConnectionBanner", () => {
  it("renders nothing when connected and explicit degraded banners for all non-connected states", () => {
    const onRetry = vi.fn();
    const { rerender } = render(
      <DaemonConnectionBanner state={{ kind: "connected", epoch: 1 }} onRetry={onRetry} />,
    );
    expect(screen.queryByTestId("daemon-connection-banner")).toBeNull();

    rerender(<DaemonConnectionBanner state={{ kind: "reconnecting", attempt: 2 }} onRetry={onRetry} />);
    expect(screen.getByTestId("daemon-connection-banner")).toHaveAttribute("data-daemon-state", "reconnecting");

    rerender(
      <DaemonConnectionBanner
        state={{ kind: "version_mismatch", guiVersion: "0.1.0", daemonVersion: "0.2.0" }}
        onRetry={onRetry}
      />,
    );
    expect(screen.getByTestId("daemon-connection-banner")).toHaveAttribute("data-daemon-state", "version_mismatch");
    fireEvent.click(screen.getByTestId("daemon-connection-retry"));
    expect(onRetry).toHaveBeenCalledTimes(1);

    rerender(<DaemonConnectionBanner state={{ kind: "unavailable", reason: "Connection refused" }} onRetry={onRetry} />);
    expect(screen.getByTestId("daemon-connection-banner")).toHaveAttribute("data-daemon-state", "unavailable");
    cleanup();
  });
});

describe("Bombadil GUI fuzzing", () => {
  beforeEach(() => {
    useChatStore.getState().reset();
    setDaemonConnectionStateForTest(null);
  });

  it("drives real useChatStore tabs, sends, interrupts, queue edits, permission modals, and daemon connection transitions", () => {
    let seed = 0x5eed_b0ba;
    const nextRand = () => {
      seed = (seed * 1664525 + 1013904223) >>> 0;
      return seed;
    };

    const projects = ["/tmp/proj-a", "/tmp/proj-b", "/tmp/proj-c"];
    const ctx: FuzzContext = {
      connection: { kind: "connected", epoch: 1 },
      epoch: 1,
      pendingPermissions: [],
    };

    setDaemonConnectionStateForTest(ctx.connection);
    const initialId = useChatStore.getState().openSession("Chat 0", projects[0]);
    expect(initialId).toBeTruthy();

    const onRetry = vi.fn();
    const { rerender } = render(<DaemonConnectionBanner state={ctx.connection} onRetry={onRetry} />);

    for (let step = 0; step < 250; step += 1) {
      const projectPath = projects[nextRand() % projects.length] ?? "/tmp/proj-a";
      const action = pickAction(nextRand(), step, projectPath);
      const now = new Date(1_700_000_000_000 + step * 1000).toISOString();

      const handled =
        applyTabAction(ctx, action, step) ||
        applyTurnAction(ctx, action, step, now) ||
        applyQueueAction(action) ||
        applyPermissionAction(ctx, action);
      if (!handled) {
        applyDaemonAction(ctx, action);
      }

      assertGuiInvariants(ctx);
      rerender(<DaemonConnectionBanner state={ctx.connection} onRetry={onRetry} />);
      const banner = screen.queryByTestId("daemon-connection-banner");
      if (ctx.connection.kind === "connected") {
        expect(banner).toBeNull();
      } else {
        expect(banner).toHaveAttribute("data-daemon-state", ctx.connection.kind);
      }
    }

    cleanup();
    setDaemonConnectionStateForTest(null);
  });
});
