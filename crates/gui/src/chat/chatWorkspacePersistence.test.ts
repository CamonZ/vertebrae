import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { commands, type JsonValue, type PersistedChatWorkspaceSnapshot } from "../bindings";
import type { PendingComment } from "../components/ChatWindow/assistantTextComments";
import {
  chatWorkspacePersistence,
  flushChatWorkspacePersistence,
  restoreChatDrafts,
  restoreChatWorkspaceLayout,
  toPersistedPane,
  workspaceScopeFromProjectScope,
} from "./chatWorkspacePersistence";
import { EMPTY_WORKSPACE, type ChatPane } from "./chatWorkspace";

const scope = { account_id: "acct-1", workspace_id: "ws-1" };

const sampleComment: PendingComment = {
  kind: "text",
  id: "c-1",
  body: "Check edge case",
  responseId: "resp-1",
  itemId: null,
  quote: "quoted text",
  contextBefore: "",
  contextAfter: "",
};

describe("chatWorkspacePersistence", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    chatWorkspacePersistence.resetForTests();
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("derives scope from project scope and rejects empty values", () => {
    expect(workspaceScopeFromProjectScope(null)).toBeNull();
    expect(workspaceScopeFromProjectScope({ connection_id: "", project_id: "ws" })).toBeNull();
    expect(workspaceScopeFromProjectScope({ connection_id: "acct", project_id: " " })).toBeNull();
    expect(workspaceScopeFromProjectScope({ connection_id: "acct", project_id: "ws" })).toEqual({
      account_id: "acct",
      workspace_id: "ws",
    });
  });

  it("strips ephemeral scrollRequest when persisting run panes", () => {
    const pane: ChatPane = {
      id: "run-pane-1",
      kind: "run",
      taskId: "task-1",
      runId: "run-1",
      focusThreadId: "sub-1",
      scrollRequest: { threadId: "exec-9", nonce: 7 },
      scope: { connection_id: "acct-1", project_id: "ws-1" },
    };
    expect(toPersistedPane(pane)).toEqual({
      kind: "run",
      id: "run-pane-1",
      task_id: "task-1",
      run_id: "run-1",
      focus_thread_id: "sub-1",
      scope: { connection_id: "acct-1", project_id: "ws-1" },
    });
  });

  it("distinguishes fresh launch from intentionally empty layouts", () => {
    const fresh = restoreChatWorkspaceLayout(null, () => true, true);
    expect(fresh).toEqual({
      layout: EMPTY_WORKSPACE,
      panelOpen: false,
      staleSessionIds: [],
      hadSavedLayout: false,
    });

    const emptySnapshot: PersistedChatWorkspaceSnapshot = {
      order: [],
      active_id: null,
      panel_open: true,
      revision: 4,
      updated_at: "2026-12-27T06:00:00Z",
    };
    const empty = restoreChatWorkspaceLayout(emptySnapshot, () => true, true);
    expect(empty).toEqual({
      layout: EMPTY_WORKSPACE,
      panelOpen: true,
      staleSessionIds: [],
      hadSavedLayout: true,
    });
  });

  it("prunes stale local panes with fallback selection when catalog is available and keeps them when unavailable", () => {
    const snapshot: PersistedChatWorkspaceSnapshot = {
      order: [
        { kind: "local", id: "p1", session_id: "s1" },
        { kind: "local", id: "p2", session_id: "stale" },
        { kind: "run", id: "p3", task_id: "t1", run_id: "r1", focus_thread_id: "ft1", scope: null },
      ],
      active_id: "p2",
      panel_open: true,
      revision: 5,
      updated_at: "2026-12-27T06:00:00Z",
    };

    const offline = restoreChatWorkspaceLayout(snapshot, () => false, false);
    expect(offline.layout.order).toHaveLength(3);
    expect(offline.layout.activeId).toBe("p2");
    expect(offline.staleSessionIds).toEqual([]);

    const online = restoreChatWorkspaceLayout(snapshot, (id) => id === "s1", true);
    expect(online.layout.order.map((p) => p.id)).toEqual(["p1", "p3"]);
    expect(online.layout.activeId).toBe("p1");
    expect(online.staleSessionIds).toEqual(["stale"]);
  });

  it("restores draft text and durable attachments while skipping malformed attachments", () => {
    const result = restoreChatDrafts([
      {
        account_id: scope.account_id,
        workspace_id: scope.workspace_id,
        conversation_id: "sess-1",
        text: "unsent reply",
        attachments: [
          {
            kind: "pending_comment",
            scopeId: "sess-1:/repo",
            comment: sampleComment,
          } as unknown as JsonValue,
          { kind: "pending_comment", scopeId: "sess-1:/repo", comment: { broken: true } },
          "not-an-object",
        ],
        revision: 2,
        updated_at: "2026-12-27T06:00:00Z",
      },
    ]);

    expect(result.drafts).toEqual({ "sess-1": "unsent reply" });
    expect(result.byScope).toEqual({ "sess-1:/repo": [sampleComment] });
    expect(result.droppedAttachmentCount).toBe(2);
  });

  it("does not overwrite saved work before hydration and flushes pending writes before restart", async () => {
    const saveWs = vi.spyOn(commands, "saveChatWorkspace").mockResolvedValue({
      status: "ok",
      data: { applied: true, revision: 1 },
    });
    const saveDraft = vi.spyOn(commands, "saveChatDraft").mockResolvedValue({
      status: "ok",
      data: { applied: true, revision: 1 },
    });
    const flush = vi.spyOn(commands, "flushChatPersistence").mockResolvedValue({
      status: "ok",
      data: null,
    });

    const gen = chatWorkspacePersistence.activateScope(scope);
    // Before hydration, initial empty state must NOT schedule a write.
    chatWorkspacePersistence.scheduleWorkspaceSave(EMPTY_WORKSPACE, false);
    chatWorkspacePersistence.scheduleDraftSync({}, {});
    await flushChatWorkspacePersistence();
    expect(saveWs).not.toHaveBeenCalled();
    expect(saveDraft).not.toHaveBeenCalled();
    expect(flush).toHaveBeenCalledTimes(1);

    // After hydration, edits are autosaved and flushed with monotonic revisions.
    chatWorkspacePersistence.markHydrated(scope, gen, EMPTY_WORKSPACE, false, {}, {});
    chatWorkspacePersistence.scheduleWorkspaceSave(
      { order: [{ id: "p1", sessionId: "s1" }], activeId: "p1" },
      true,
    );
    chatWorkspacePersistence.scheduleDraftSync({ s1: "hello" }, {});

    await flushChatWorkspacePersistence();
    expect(saveWs).toHaveBeenCalledTimes(1);
    expect(saveWs.mock.calls[0]?.[0].revision).toBe(1);
    expect(saveDraft).toHaveBeenCalledTimes(1);
    expect(saveDraft.mock.calls[0]?.[0].text).toBe("hello");
    expect(flush).toHaveBeenCalledTimes(2);
  });

  it("prevents stale scope hydration from marking a newer scope hydrated", () => {
    const gen1 = chatWorkspacePersistence.activateScope(scope);
    const gen2 = chatWorkspacePersistence.activateScope({ account_id: "acct-2", workspace_id: "ws-2" });
    expect(gen2).toBeGreaterThan(gen1);
    expect(chatWorkspacePersistence.markHydrated(scope, gen1, EMPTY_WORKSPACE, false, {}, {})).toBe(
      false,
    );
    expect(chatWorkspacePersistence.isHydratedFor(scope)).toBe(false);
  });

  it("increments draft revision synchronously on scope switch without polluting the next scope", async () => {
    const scopeB = { account_id: "acct-1", workspace_id: "ws-2" };
    vi.spyOn(commands, "loadChatWorkspace").mockResolvedValue({ status: "ok", data: null });
    vi.spyOn(commands, "loadChatDrafts").mockResolvedValue({
      status: "ok",
      data: [
        {
          account_id: scope.account_id,
          workspace_id: scope.workspace_id,
          conversation_id: "sess-1",
          text: "rev 3 text",
          attachments: [],
          revision: 3,
          updated_at: "2026-12-27T06:00:00Z",
        },
      ],
    });
    vi.spyOn(commands, "loadChatDraftRevisions").mockResolvedValue({
      status: "ok",
      data: { "sess-1": 3 },
    });
    const saveDraft = vi.spyOn(commands, "saveChatDraft").mockResolvedValue({
      status: "ok",
      data: { applied: true, revision: 4 },
    });
    vi.spyOn(commands, "flushChatPersistence").mockResolvedValue({ status: "ok", data: null });

    const genA = chatWorkspacePersistence.activateScope(scope);
    const loadedA = await chatWorkspacePersistence.loadForScope(scope, genA);
    chatWorkspacePersistence.markHydrated(
      scope,
      genA,
      EMPTY_WORKSPACE,
      false,
      { "sess-1": loadedA.drafts[0]?.text ?? "" },
      {},
    );

    // Schedule edit on scope A, then immediately switch to scope B before debounce fires.
    chatWorkspacePersistence.scheduleDraftSync({ "sess-1": "rev 4 edit" }, {});
    const genB = chatWorkspacePersistence.activateScope(scopeB);
    await flushChatWorkspacePersistence();

    expect(saveDraft).toHaveBeenCalledTimes(1);
    expect(saveDraft.mock.calls[0]?.[0]).toMatchObject({
      account_id: scope.account_id,
      workspace_id: scope.workspace_id,
      conversation_id: "sess-1",
      text: "rev 4 edit",
      revision: 4,
    });

    // Scope B's revision map must start clean at 0 so its first edit gets revision 1.
    saveDraft.mockResolvedValueOnce({ status: "ok", data: { applied: true, revision: 1 } });
    chatWorkspacePersistence.markHydrated(scopeB, genB, EMPTY_WORKSPACE, false, {}, {});
    chatWorkspacePersistence.scheduleDraftSync({ "sess-1": "scope B draft" }, {});
    await flushChatWorkspacePersistence();

    expect(saveDraft).toHaveBeenCalledTimes(2);
    expect(saveDraft.mock.calls[1]?.[0]).toMatchObject({
      account_id: scopeB.account_id,
      workspace_id: scopeB.workspace_id,
      conversation_id: "sess-1",
      text: "scope B draft",
      revision: 1,
    });
  });
});
