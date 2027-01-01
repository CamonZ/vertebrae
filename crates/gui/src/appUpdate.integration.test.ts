import { beforeEach, describe, expect, it, vi } from "vitest";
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
import { restartForUpdate } from "./appUpdate";

const sqliteState: {
  workspace: PersistedChatWorkspaceSnapshot | null;
  drafts: Map<string, PersistedChatDraft>;
  callLog: string[];
  daemonAlive: boolean;
  /** Why the daemon cannot install now. */
  refusal: string | null;
} = {
  workspace: null,
  drafts: new Map(),
  callLog: [],
  daemonAlive: true,
  refusal: null,
};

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
    closeAppForUpdate: () => {
      sqliteState.callLog.push("closeAppForUpdate");
      return Promise.resolve(
        sqliteState.refusal
          ? { status: "error", error: { message: sqliteState.refusal } }
          : { status: "ok", data: null }
      );
    },
    quitApplication: () => {
      sqliteState.callLog.push("quitApplication");
      return Promise.resolve({ status: "ok", data: null });
    },
  },
}));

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

describe("restarting the app for an update", () => {
  beforeEach(() => {
    chatWorkspacePersistence.resetForTests();
    sqliteState.workspace = null;
    sqliteState.drafts.clear();
    sqliteState.callLog = [];
    sqliteState.daemonAlive = true;
    sqliteState.refusal = null;

    const gen = chatWorkspacePersistence.activateScope(scope);
    chatWorkspacePersistence.markHydrated(scope, gen, EMPTY_WORKSPACE, false, {}, {});
    chatWorkspacePersistence.scheduleWorkspaceSave(activeLayout, true, 60_000);
    chatWorkspacePersistence.scheduleDraftSync(
      { "session-2": "Unsent reply before update" },
      {},
      60_000
    );
  });

  function expectSavedWork() {
    const workspace = restoreChatWorkspaceLayout(
      sqliteState.workspace,
      () => true,
      true
    );
    expect(workspace.layout.order.map((pane) => pane.id)).toEqual([
      "session-1",
      "session-2",
    ]);
    expect(workspace.layout.activeId).toBe("session-2");
    expect(workspace.panelOpen).toBe(true);

    const { drafts } = restoreChatDrafts([...sqliteState.drafts.values()]);
    expect(drafts["session-2"]).toBe("Unsent reply before update");
  }

  it("saves tabs and drafts before the app quits", async () => {
    await restartForUpdate();

    expect(sqliteState.callLog.slice(-2)).toEqual(["closeAppForUpdate", "quitApplication"]);
    expect(sqliteState.callLog).toHaveLength(5);
    expectSavedWork();
  });

  it("stays open while work cannot be saved, and saves it on the next try", async () => {
    sqliteState.daemonAlive = false;
    await expect(restartForUpdate()).rejects.toThrow(
      "Your open tabs and drafts could not be saved: Local server unavailable"
    );
    expect(sqliteState.callLog).not.toContain("closeAppForUpdate");
    expect(sqliteState.callLog).not.toContain("quitApplication");

    sqliteState.daemonAlive = true;
    await restartForUpdate();
    expect(sqliteState.callLog.at(-1)).toBe("quitApplication");
    expectSavedWork();
  });

  it("stays open when the daemon cannot install now", async () => {
    sqliteState.refusal = "The update cannot start while a chat is running";
    await expect(restartForUpdate()).rejects.toThrow("while a chat is running");
    expect(sqliteState.callLog).not.toContain("quitApplication");
    expectSavedWork();
  });
});
