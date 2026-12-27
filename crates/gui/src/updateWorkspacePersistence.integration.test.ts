import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import type {
  ChatWorkspaceScope,
  PersistedChatDraft,
  PersistedChatWorkspaceSnapshot,
  SaveChatDraftInput,
  SaveChatWorkspaceInput,
} from "./bindings";
import { EMPTY_WORKSPACE, type ChatWorkspaceLayout } from "./chat/chatWorkspace";
import {
  chatWorkspacePersistence,
  restoreChatDrafts,
  restoreChatWorkspaceLayout,
} from "./chat/chatWorkspacePersistence";
import { resetGuiUpdateState } from "./stores/guiUpdateStore";
import { applyApprovedGuiUpdate } from "./update";

const sqliteState: {
  workspace: PersistedChatWorkspaceSnapshot | null;
  drafts: Map<string, PersistedChatDraft>;
  callLog: string[];
  daemonAlive: boolean;
} = {
  workspace: null,
  drafts: new Map(),
  callLog: [],
  daemonAlive: true,
};

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-updater", () => ({
  check: vi.fn(),
}));

vi.mock("./bindings", () => ({
  commands: {
    loadChatWorkspace: () =>
      Promise.resolve({ status: "ok", data: sqliteState.workspace }),
    loadChatDrafts: () =>
      Promise.resolve({
        status: "ok",
        data: Array.from(sqliteState.drafts.values()),
      }),
    loadChatDraftRevisions: () => Promise.resolve({ status: "ok", data: {} }),
    saveChatWorkspace: (input: SaveChatWorkspaceInput) => {
      sqliteState.callLog.push("saveChatWorkspace");
      if (!sqliteState.daemonAlive) {
        return Promise.resolve({
          status: "error",
          error: { message: "Local server unavailable" },
        });
      }
      sqliteState.workspace = {
        revision: input.revision,
        active_id: input.active_id,
        panel_open: input.panel_open,
        updated_at: input.updated_at,
        order: input.order,
      };
      return Promise.resolve({
        status: "ok",
        data: { applied: true, revision: input.revision },
      });
    },
    saveChatDraft: (input: SaveChatDraftInput) => {
      sqliteState.callLog.push("saveChatDraft");
      if (!sqliteState.daemonAlive) {
        return Promise.resolve({
          status: "error",
          error: { message: "Local server unavailable" },
        });
      }
      sqliteState.drafts.set(input.conversation_id, {
        account_id: input.account_id,
        workspace_id: input.workspace_id,
        conversation_id: input.conversation_id,
        text: input.text,
        attachments: input.attachments,
        revision: input.revision,
        updated_at: input.updated_at,
      });
      return Promise.resolve({
        status: "ok",
        data: { applied: true, revision: input.revision },
      });
    },
    clearChatDraft: () =>
      Promise.resolve({ status: "ok", data: { applied: true, revision: 1 } }),
    flushChatPersistence: () => {
      sqliteState.callLog.push("flushChatPersistence");
      if (!sqliteState.daemonAlive) {
        return Promise.resolve({
          status: "error",
          error: { message: "Local server unavailable" },
        });
      }
      return Promise.resolve({ status: "ok", data: null });
    },
  },
}));

const invokeMock = vi.mocked(invoke);

const scope: ChatWorkspaceScope = {
  account_id: "acct-1",
  workspace_id: "ws-1",
};

const activeLayout: ChatWorkspaceLayout = {
  activeId: "session-2",
  order: [
    { id: "session-1", kind: "local", sessionId: "session-1" },
    { id: "session-2", kind: "local", sessionId: "session-2" },
  ],
};

describe("updater + real chatWorkspacePersistence integration", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    resetGuiUpdateState();
    chatWorkspacePersistence.resetForTests();
    sqliteState.workspace = null;
    sqliteState.drafts.clear();
    sqliteState.callLog = [];
    sqliteState.daemonAlive = true;

    const gen = chatWorkspacePersistence.activateScope(scope);
    chatWorkspacePersistence.markHydrated(scope, gen, EMPTY_WORKSPACE, false, {}, {});
    chatWorkspacePersistence.scheduleWorkspaceSave(activeLayout, true, 60_000);
    chatWorkspacePersistence.scheduleDraftSync(
      { "session-2": "Unsent reply before update" },
      {},
      60_000
    );
  });

  it("flushes dirty tabs and drafts before daemon replacement and restores them afterwards", async () => {
    invokeMock.mockImplementation((cmd: string) => {
      sqliteState.callLog.push(cmd);
      if (cmd === "apply_approved_component_update") {
        // Simulate daemon replacement invalidating the old loopback port.
        sqliteState.daemonAlive = false;
        return Promise.resolve({
          transaction_id: "tx-int-1",
          state: "deferred_relaunch",
          channel: "release",
          version: "0.2.0",
          build: "abc1234",
          progress: [],
          compatibility: "compatible",
          signature: "verified",
          hash: "verified",
          disk: "sufficient",
          component_readiness: "ready",
          daemon_service: "healthy",
          recovery_action: null,
          restart_forced: false,
        });
      }
      return Promise.resolve(null);
    });

    await applyApprovedGuiUpdate({
      channel: "release",
      currentVersion: "0.1.0",
      version: "0.2.0",
      build: "abc1234",
    });

    const applyIdx = sqliteState.callLog.indexOf("apply_approved_component_update");
    expect(sqliteState.callLog.indexOf("saveChatWorkspace")).toBeLessThan(applyIdx);
    expect(sqliteState.callLog.indexOf("saveChatDraft")).toBeLessThan(applyIdx);
    expect(sqliteState.callLog.indexOf("flushChatPersistence")).toBeLessThan(applyIdx);

    expect(sqliteState.workspace).not.toBeNull();
    const restoredLayout = restoreChatWorkspaceLayout(
      sqliteState.workspace,
      () => true,
      true
    );
    expect(restoredLayout.layout.order.map((p) => p.id)).toEqual([
      "session-1",
      "session-2",
    ]);
    expect(restoredLayout.layout.activeId).toBe("session-2");
    expect(restoredLayout.panelOpen).toBe(true);

    const restoredDrafts = restoreChatDrafts(
      Array.from(sqliteState.drafts.values())
    );
    expect(restoredDrafts.drafts["session-2"]).toBe("Unsent reply before update");
  });

  it("preserves flushed tabs and drafts when update installation fails", async () => {
    invokeMock.mockImplementation((cmd: string) => {
      sqliteState.callLog.push(cmd);
      return Promise.resolve({
        transaction_id: "tx-fail-1",
        state: "retryable_failure",
        channel: "release",
        version: "0.2.0",
        build: "abc1234",
        progress: [],
        compatibility: "compatible",
        signature: "verified",
        hash: "verified",
        disk: "sufficient",
        component_readiness: "pending",
        daemon_service: "unchanged",
        recovery_action: "Previous components preserved",
        restart_forced: false,
      });
    });

    await applyApprovedGuiUpdate({
      channel: "release",
      currentVersion: "0.1.0",
      version: "0.2.0",
      build: "abc1234",
    });

    expect(sqliteState.workspace?.active_id).toBe("session-2");
    expect(sqliteState.drafts.get("session-2")?.text).toBe(
      "Unsent reply before update"
    );
    expect(invokeMock).not.toHaveBeenCalledWith(
      "relaunch_for_update",
      expect.anything()
    );
  });
});
