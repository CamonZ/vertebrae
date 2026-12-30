import { createElement } from "react";
import { act, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { commands, type PersistedChatWorkspaceSnapshot } from "../bindings";
import { load } from "../chat/chatFixture";
import { ChatWindowManager } from "../components/ChatWindow/ChatWindowManager";
import { TitleBarChatTabs } from "../components/ChatWindow/TitleBarChatTabs";
import { chatWorkspacePersistence } from "../chat/chatWorkspacePersistence";
import { EMPTY_WORKSPACE } from "../chat/chatWorkspace";
import { replaceSessions } from "../query/localChatCatalog";
import { queryClient } from "../query/queryClient";
import { useChatStore } from "../stores/chatStore";
import { initializeProjectScope } from "../stores/projectSelection";
import { useUIStore } from "../stores/uiStore";
import {
  history,
  indexEntry,
  mockChatStorage,
  requestedChats,
  resetWorkspace,
  saveTranscriptTabs,
  scope,
} from "./restoredChatFixture";
import { openFreshChat } from "../utils/chatVisibility";
import { useChatWorkspacePersistence } from "./useChatWorkspacePersistence";

const scope2 = { connection_id: "acct-1", project_id: "ws-2" };

describe("useChatWorkspacePersistence integration", () => {
  beforeEach(() => {
    resetWorkspace();
    mockChatStorage();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    queryClient.clear();
  });

  it("hydrates restored local sessions into useChatStore.sessions so tabs survive pane actions", async () => {
    const saved: PersistedChatWorkspaceSnapshot = {
      order: [
        { kind: "local", id: "p1", session_id: "sess-1" },
        { kind: "local", id: "p2", session_id: "sess-2" },
      ],
      active_id: "p2",
      panel_open: true,
      revision: 2,
      updated_at: "2026-12-27T06:00:00Z",
    };

    vi.spyOn(commands, "loadLocalChatSessionIndex").mockResolvedValue({
      status: "ok",
      data: [indexEntry("sess-1", "First chat"), indexEntry("sess-2", "Second chat")],
    });
    vi.spyOn(commands, "loadChatWorkspace").mockResolvedValue({ status: "ok", data: saved });

    initializeProjectScope(scope);
    renderHook(() => {
      useChatWorkspacePersistence();
    });

    await waitFor(() => {
      expect(useChatStore.getState().paneLayout.order).toHaveLength(2);
    });

    const state = useChatStore.getState();
    expect(state.sessions["sess-1"]).toBeDefined();
    expect(state.sessions["sess-2"]).toBeDefined();
    expect(state.activeSessionId).toBe("sess-2");
    expect(state.panelOpen).toBe(true);

    // Tab operations must keep the hydrated sessions instead of pruning them.
    act(() => {
      useChatStore.getState().focusPane("p1");
    });
    expect(useChatStore.getState().paneLayout.order.map((p) => p.id)).toEqual(["p1", "p2"]);
    expect(useChatStore.getState().activeSessionId).toBe("sess-1");

    act(() => {
      useChatStore.getState().moveChat("p2", -1);
    });
    expect(useChatStore.getState().paneLayout.order.map((p) => p.id)).toEqual(["p2", "p1"]);

    act(() => {
      useChatStore.getState().closePane("p2");
    });
    expect(useChatStore.getState().paneLayout.order.map((p) => p.id)).toEqual(["p1"]);
  });

  it("keeps a chat being opened when the saved tabs arrive, and opens it beside them", async () => {
    const saved: PersistedChatWorkspaceSnapshot = {
      order: [{ kind: "local", id: "p1", session_id: "sess-1" }],
      active_id: "p1",
      panel_open: false,
      revision: 2,
      updated_at: "2026-12-27T06:00:00Z",
    };
    vi.spyOn(commands, "loadLocalChatSessionIndex").mockResolvedValue({ status: "ok", data: [indexEntry("sess-1", "First chat")] });
    vi.spyOn(commands, "loadChatWorkspace").mockResolvedValue({ status: "ok", data: saved });
    vi.spyOn(commands, "getMainChatWorktree").mockResolvedValue(null);
    let answer: (path: string) => void = () => undefined;
    vi.spyOn(commands, "getCurrentProjectPath").mockImplementation(
      () => new Promise((resolve) => { answer = (data) => { resolve({ status: "ok", data }); }; }),
    );

    initializeProjectScope(scope);
    const opened = openFreshChat();
    renderHook(() => { useChatWorkspacePersistence(); });
    await waitFor(() => { expect(useChatStore.getState().paneLayout.order).toHaveLength(2); });
    expect(useChatStore.getState().panelOpen).toBe(true);

    answer("/repo");
    await opened;
    const { paneLayout, sessions, activeSessionId } = useChatStore.getState();
    expect(paneLayout.order.map((pane) => sessions[pane.sessionId ?? ""])).toMatchObject([{ projectPath: "/repo" }, { projectPath: "/repo" }]);
    expect(paneLayout.order[0]?.sessionId).toBe("sess-1");
    expect(activeSessionId).toBe(paneLayout.order[1]?.sessionId);
  });

  it("reconciles missing local sessions once the catalog finishes loading", async () => {
    const saved: PersistedChatWorkspaceSnapshot = {
      order: [{ kind: "local", id: "p1", session_id: "sess-late" }],
      active_id: "p1",
      panel_open: true,
      revision: 1,
      updated_at: "2026-12-27T06:00:00Z",
    };

    vi.spyOn(commands, "loadLocalChatSessionIndex").mockResolvedValue({
      status: "error",
      error: { message: "catalog offline" },
    });
    vi.spyOn(commands, "loadChatWorkspace").mockResolvedValue({ status: "ok", data: saved });

    initializeProjectScope(scope);
    renderHook(() => {
      useChatWorkspacePersistence();
    });

    await waitFor(() => {
      expect(useChatStore.getState().paneLayout.order).toHaveLength(1);
    });
    expect(useChatStore.getState().sessions["sess-late"]).toBeUndefined();

    // Simulate catalog arriving later.
    act(() => {
      const hydrated = indexEntry("sess-late", "Late chat");
      replaceSessions(
        {
          "sess-late": {
            id: hydrated.id,
            label: "Late chat",
            title: null,
            titleStatus: "pending",
            titleConfidence: null,
            titleUserMessageCount: 0,
            messages: [],
            hasUserMessage: false,
            status: "open",
            harness: "claude",
            backendSessionId: null,
            providerResumeId: null,
            projectPath: "/repo",
            permissionMode: "default",
            lifecycle: "idle",
            lifecycleError: null,
            activeTurn: null,
            streamingAssistant: null,
            createdAt: "2026-12-27T05:00:00Z",
            updatedAt: "2026-12-27T05:30:00Z",
            messageCount: 0,
          },
        },
        true,
      );
    });

    await waitFor(() => {
      expect(useChatStore.getState().sessions["sess-late"]).toBeDefined();
    });
    expect(useChatStore.getState().paneLayout.order.map((p) => p.id)).toEqual(["p1"]);
  });

  it("preserves live workspace and panelOpen across same-account project switches without writing the old layout to the new scope", async () => {
    const savedWs1: PersistedChatWorkspaceSnapshot = {
      order: [{ kind: "local", id: "p1", session_id: "sess-1" }],
      active_id: "p1",
      panel_open: false,
      revision: 1,
      updated_at: "2026-12-27T06:00:00Z",
    };

    vi.spyOn(commands, "loadLocalChatSessionIndex").mockResolvedValue({
      status: "ok",
      data: [indexEntry("sess-1", "Workspace 1 chat")],
    });
    vi.spyOn(commands, "loadChatWorkspace").mockImplementation((requested) => {
      if (requested.workspace_id === "ws-1") {
        return Promise.resolve({ status: "ok", data: savedWs1 });
      }
      return Promise.resolve({ status: "ok", data: null });
    });
    const saveWorkspace = vi.spyOn(commands, "saveChatWorkspace");

    initializeProjectScope(scope);
    renderHook(() => {
      useChatWorkspacePersistence();
    });

    await waitFor(() => {
      expect(useChatStore.getState().paneLayout.order).toHaveLength(1);
    });
    expect(useChatStore.getState().panelOpen).toBe(false);

    // User opens the chat panel in-session, then switches to a fresh project under the same account.
    act(() => {
      useChatStore.setState({ panelOpen: true });
      initializeProjectScope(scope2);
    });

    await waitFor(() => {
      expect(chatWorkspacePersistence.isHydratedFor({ account_id: "acct-1", workspace_id: "ws-2" })).toBe(true);
    });
    // Live streaming workspace and panelOpen remain open and intact.
    expect(useChatStore.getState().paneLayout.order.map((p) => p.id)).toEqual(["p1"]);
    expect(useChatStore.getState().activeSessionId).toBe("sess-1");
    expect(useChatStore.getState().panelOpen).toBe(true);
    expect(saveWorkspace).not.toHaveBeenCalledWith(
      expect.objectContaining({ workspace_id: "ws-2" }),
    );

    // Returning to ws-1 (which had panel_open: false persisted) must NOT force the panel closed.
    act(() => {
      initializeProjectScope(scope);
    });
    await waitFor(() => {
      expect(chatWorkspacePersistence.isHydratedFor({ account_id: "acct-1", workspace_id: "ws-1" })).toBe(true);
    });
    expect(useChatStore.getState().panelOpen).toBe(true);
    expect(useChatStore.getState().paneLayout.order.map((p) => p.id)).toEqual(["p1"]);
  });

  it("clears previous account tabs when switching to a fresh workspace under a different account", async () => {
    const savedWs1: PersistedChatWorkspaceSnapshot = {
      order: [{ kind: "local", id: "p1", session_id: "sess-1" }],
      active_id: "p1",
      panel_open: true,
      revision: 1,
      updated_at: "2026-12-27T06:00:00Z",
    };

    vi.spyOn(commands, "loadLocalChatSessionIndex").mockResolvedValue({
      status: "ok",
      data: [indexEntry("sess-1", "Account 1 chat")],
    });
    vi.spyOn(commands, "loadChatWorkspace").mockImplementation((requested) => {
      if (requested.account_id === "acct-1") {
        return Promise.resolve({ status: "ok", data: savedWs1 });
      }
      return Promise.resolve({ status: "ok", data: null });
    });
    const saveWorkspace = vi.spyOn(commands, "saveChatWorkspace");

    initializeProjectScope(scope);
    renderHook(() => {
      useChatWorkspacePersistence();
    });

    await waitFor(() => {
      expect(useChatStore.getState().paneLayout.order).toHaveLength(1);
    });

    act(() => {
      initializeProjectScope({ connection_id: "acct-2", project_id: "ws-2" });
    });

    await waitFor(() => {
      expect(useChatStore.getState().paneLayout).toEqual(EMPTY_WORKSPACE);
    });
    expect(useChatStore.getState().activeSessionId).toBeNull();
    expect(useChatStore.getState().panelOpen).toBe(false);
    expect(saveWorkspace).not.toHaveBeenCalledWith(
      expect.objectContaining({ account_id: "acct-2" }),
    );
  });

  it("shows each restored chat on first view and after mouse and keyboard selection", async () => {
    vi.stubGlobal("innerWidth", 1800);
    Element.prototype.scrollIntoView = vi.fn();
    const request = load().mockImplementation(({ session_id }) => Promise.resolve(history(session_id)));
    saveTranscriptTabs(["a", "b", "c"]);
    useUIStore.getState().setChatPanelPresentation("expanded");
    initializeProjectScope(scope);
    const Workspace = () => {
      useChatWorkspacePersistence();
      return createElement(MemoryRouter, null, createElement(TitleBarChatTabs), createElement(ChatWindowManager));
    };
    render(createElement(Workspace));

    const transcript = async (id: string) => {
      const pane = await screen.findByRole("region", { name: `Chat ${id}` });
      expect(await within(pane).findByText(`history of ${id}`)).toBeVisible();
      for (const other of ["a", "b", "c"].filter((name) => name !== id))
        expect(within(pane).queryByText(`history of ${other}`)).toBeNull();
    };

    await transcript("a");
    expect(requestedChats(request)).toEqual(["a"]);
    expect(request).toHaveBeenCalledWith(expect.objectContaining({ provider_resume_id: "provider-a", cursor: null }));

    await userEvent.click(screen.getByRole("tab", { name: /Chat b/ }));
    await transcript("b");
    expect(requestedChats(request)).toEqual(["a", "b"]);

    fireEvent.keyDown(window, { key: "3", code: "Digit3", metaKey: true, altKey: true });
    await transcript("c");
    expect(requestedChats(request)).toEqual(["a", "b", "c"]);

    fireEvent.keyDown(window, { key: "1", code: "Digit1", metaKey: true, altKey: true });
    await transcript("a");
    expect(request).toHaveBeenCalledTimes(3);
  });
});
