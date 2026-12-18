import { describe, expect, it, vi } from "vitest";
import { listPersistedLocalChatSessions } from "../query/localChatPersistence";
import { useUIStore } from "../stores/uiStore";
import { commands } from "../bindings";
import { routeLocalChatTextEvent } from "../hooks/useLocalChatEventRouter";
import * as persistence from "../query/localChatPersistence";
import {
  isLocalChatSessionCleared,
  persistLocalChatSession,
  loadPersistedLocalChatSession as saved,
} from "../query/localChatPersistence";
import { useChatStore } from "../stores/chatStore";
import { actions, at, current, delayReplay, open, resetRuntime, seed, session, user } from "./chatFixture";
describe("local session management", () => {
  it("lists only durable sessions for the requested project", () => {
    for (const projectPath of ["/a", "/b"]) {
      const id = actions.openSession("New Chat", projectPath);
      expect(listPersistedLocalChatSessions(projectPath)).toEqual([]);
      actions.addMessage(id, user("hello"));
      expect(session(id).hasUserMessage).toBe(true);
      expect(listPersistedLocalChatSessions(projectPath)).toMatchObject([{ id, projectPath }]);
    }
  });

  it.each(["claude", "codex"] as const)("restores %s once and keeps live state", async (harness) => {
    const id = seed();
    await persistLocalChatSession({ ...session(id), harness, backendSessionId: "stale", permissionMode: "plan" });
    resetRuntime();
    expect(await actions.selectPersistedSession(id)).toBe(true);
    expect(current().activeSessionId).toBe(id);
    expect(session(id)).toMatchObject({
      backendSessionId: null,
      providerResumeId: "conv",
      lifecycleError: null,
      streamingAssistant: null,
    });
    if (harness === "codex") for (const row of [session(id), saved(id)]) expect(row?.permissionMode).toBe("default");

    actions.setBackendSessionId(id, "live");
    actions.setSessionLifecycle(id, "streaming");
    expect(await actions.selectPersistedSession(id)).toBe(true);
    expect(Object.keys(current().sessions)).toEqual([id]);
    expect(session(id)).toMatchObject({ backendSessionId: "live", lifecycle: "streaming" });
  });

  it("deletes one local session without removing unrelated persisted sessions", async () => {
    const keep = actions.openSession("Keep", "/repo");
    const remove = actions.startFreshSession("Remove", "/repo");
    actions.setProviderResumeId(remove, "conv-remove");
    const staged = (id: string) => ({
      kind: "text" as const,
      id,
      responseId: "r",
      itemId: null,
      quote: "q",
      contextBefore: "",
      contextAfter: "",
      body: "b",
    });
    const pending = useUIStore.getState();
    pending.update(`${remove}:/repo`, () => [staged("gone")]);
    pending.update(`${remove}:/moved`, () => [staged("gone too")]);
    pending.update(`${keep}:/repo`, () => [staged("kept")]);

    await actions.deleteLocalSession(remove);

    // Deleting a conversation clears its staged comments in every worktree.
    expect(useUIStore.getState().chatViews.byScope).toEqual({ [`${keep}:/repo`]: [staged("kept")] });

    expect(saved(remove)).toBeNull();
    expect(saved(keep)?.id).toBe(keep);
    expect(current().sessions[remove]).toBeUndefined();
    expect(session(keep)).toBeDefined();
    expect(isLocalChatSessionCleared(remove)).toBe(true);
  });

  const thread = (ownerSessionId: string, providerResumeId: string) =>
    actions.ensureProviderThreadSession({ harness: "claude", providerResumeId, ownerSessionId });

  function family() {
    const root = actions.openSession("Root", "/repo");
    actions.setProviderResumeId(root, "root-thread");
    const child = thread(root, "child");
    return { root, child, grandchild: thread(child, "grandchild"), sibling: thread(root, "sibling") };
  }

  it("deletes a full tree including unloaded history and annotations, without closing a shared runtime twice", async () => {
    const { root, child, grandchild, sibling } = family();
    for (const id of [root, child, grandchild, sibling]) {
      actions.setBackendSessionId(id, id === sibling ? "shared" : "runtime-" + id);
      await persistLocalChatSession(session(id));
    }
    actions.setBackendSessionId(child, "shared");
    const keep = actions.startFreshSession("Unrelated", "/repo");
    const unloaded = {
      ...session(grandchild),
      id: "unloaded",
      providerResumeId: "unloaded-thread",
      providerParentResumeId: "grandchild",
    };
    await persistLocalChatSession(unloaded);
    const close = vi.fn().mockResolvedValue(undefined);
    const deleted = vi.spyOn(commands, "deleteLocalChatAnnotations");
    const deleting = actions.deleteLocalSession(root, close);
    expect(Object.keys(current().sessions)).toEqual([keep]);
    await deleting;
    expect(close).toHaveBeenCalledTimes(3);
    for (const id of [root, child, grandchild, sibling, "unloaded"]) {
      expect(saved(id)).toBeNull();
      expect(deleted).toHaveBeenCalledWith(id);
      expect(isLocalChatSessionCleared(id)).toBe(true);
    }
    await persistence.hydrateLocalChatSessionIndex();
    expect(Object.keys(current().sessions)).toEqual([keep]);
    await actions.deleteLocalSession(root, close);
    expect(close).toHaveBeenCalledTimes(3);
  });

  it("deletes a child subtree, preserves its parent and sibling, and rejects late child creation", async () => {
    const { root, child, grandchild, sibling } = family();
    useChatStore.setState({
      panelOpen: true,
      activeSessionId: grandchild,
      paneLayout: {
        activeId: "child-pane",
        order: [
          { id: "root-pane", sessionId: root },
          { id: "child-pane", sessionId: grandchild },
        ],
      },
    });
    await actions.deleteLocalSession(child);
    expect(Object.keys(current().sessions).sort()).toEqual([root, sibling].sort());
    expect(current().activeSessionId).toBe(root);
    expect(current().panelOpen).toBe(true);
    expect(current().paneLayout.order.every((p) => p.sessionId !== grandchild)).toBe(true);
    thread(root, "child");
    thread(child, "late");
    expect(Object.keys(current().sessions).sort()).toEqual([root, sibling].sort());
    await actions.deleteLocalSession(root);
    expect(current().panelOpen).toBe(false);
    expect(current().activeSessionId).toBeNull();
    expect(current().paneLayout.order).toEqual([]);
  });

  it("drops a late replay response and streamed child text after subtree deletion", async () => {
    const root = actions.openSession("Root", "/repo");
    actions.setBackendSessionId(root, "root-backend");
    const release = delayReplay();
    vi.spyOn(commands, "loadLocalChatAnnotations").mockResolvedValue({ status: "ok", data: [] });
    const child = await actions.selectProviderThreadSession({
      harness: "claude",
      providerResumeId: "child",
      projectPath: "/repo",
    });
    if (!child) throw new Error("Missing child session");
    await actions.deleteLocalSession(child);
    await release();
    expect(
      routeLocalChatTextEvent({
        backend_session_id: "root-backend",
        harness: "claude",
        thread_id: "child",
        turn_id: "old-turn",
        is_root: false,
        parent_tool_use_id: null,
        text: "late",
        is_partial: false,
      })
    ).toBe(false);
    expect(current().sessions[child]).toBeUndefined();
    expect(session(root).messages).toEqual([]);
    expect(saved(child)).toBeNull();
  });

  it("discovers never-opened descendants and clears their annotations even when runtime cleanup fails", async () => {
    const root = actions.openSession("Root", "/repo");
    actions.setProviderResumeId(root, "root-thread");
    actions.setBackendSessionId(root, "backend");
    const annotations = new Set([root, "local-chat-claude-unopened", "local-chat-claude-deeper", "unrelated"]);
    vi.spyOn(commands, "deleteLocalChatAnnotations").mockImplementation((id) => {
      annotations.delete(id);
      return Promise.resolve({ status: "ok" as const, data: null });
    });
    vi.spyOn(commands, "discoverLocalChatChildSessions").mockImplementation((input) =>
      Promise.resolve({
        status: "ok" as const,
        data: (input.provider_resume_id === "root-thread"
          ? ["unopened"]
          : input.provider_resume_id === "unopened"
            ? ["deeper"]
            : []
        ).map((id) => ({ provider_resume_id: id, spawn_tool_call_id: null, label: id, is_active: null })),
      })
    );
    await expect(actions.deleteLocalSession(root, () => Promise.reject(new Error("close failed")))).rejects.toThrow(
      "cleanup failed"
    );
    expect(annotations).toEqual(new Set(["unrelated"]));
    expect(current().sessions).toEqual({});
    expect(isLocalChatSessionCleared("local-chat-claude-deeper")).toBe(true);
    await persistence.hydrateLocalChatSessionIndex();
    expect(current().sessions).toEqual({});
  });

  it("returns to the newest saved chat after deleting a fresh one", async () => {
    const older = open();
    actions.addMessage(older, user("old", 1));
    const newer = actions.startFreshSession("Newer", "/repo/root");
    expect(newer).not.toBe(older);
    actions.addMessage(newer, user("new", 2));
    const fresh = actions.startFreshSession("Fresh", "/repo/root");
    expect(current().activeSessionId).toBe(fresh);
    expect(saved(fresh)).toMatchObject({ id: fresh, label: "Fresh", providerResumeId: null });
    await actions.deleteLocalSession(fresh);
    expect(current().activeSessionId).toBe(newer);
  });

  it.each(["empty", "message", "discussion", "side column"])("checks %s before reusing a default chat", (mode) => {
    const fresh = () => actions.startFreshSession("New Chat", "/repo");
    const first = fresh();
    if (mode === "message") {
      actions.addMessage(first, { kind: "user", text: "keep", timestamp: at(1) });
    } else if (mode === "discussion") {
      const discussion = actions.openDiscussionSession({
        harness: "claude",
        projectPath: "/repo",
        discussionBinding: { parentChatId: first, reviewThreadId: "thread", worktreePath: "/repo" },
      });
      actions.addMessage(discussion, { kind: "user", text: "Why?", timestamp: at(1) });
      void persistLocalChatSession(session(discussion));
    } else if (mode === "side column") {
      useUIStore.getState().show(first, "changes");
      useUIStore.getState().closeColumn(first);
    }

    const check = () => {
      const second = fresh();
      expect(first === second).toBe(mode === "empty");
      expect(current().activeSessionId).toBe(second);
      expect(useUIStore.getState().chatViews.bySession[second]).toBeUndefined();
      expect(session(second).messages).toEqual([]);
    };
    check();
    resetRuntime();
    check();
  });
});
