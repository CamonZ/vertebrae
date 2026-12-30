import { useUIStore } from "../../stores/uiStore";
import { runtimePhase } from "../../chat/chatSession";
import { EMPTY_WORKSPACE } from "../../chat/chatWorkspace";
import { describe, it, expect, afterEach, beforeEach, vi } from "vitest";
import { render, screen, act, fireEvent, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import userEvent from "@testing-library/user-event";
import { ChatWindowManager } from "./ChatWindowManager";
import { routePermissionRequestEvent } from "../../hooks/useLocalChatEventRouter";
import { useChatStore, type ChatSession } from "../../stores/chatStore";
import { clearPersistedLocalChatSessions, loadPersistedLocalChatSession, persistLocalChatSession } from "../../query/localChatPersistence";
import { commands } from "../../bindings";
import { queryClient } from "../../query";
import { setConversationScope } from "../../stores/projectSelection";
import { useNotificationStore } from "../../stores/notificationStore";

vi.mock("../../hooks/useTasks", () => ({ useTasks: () => ({ tasks: [] }) }));
vi.mock("../../hooks/useWorkflows", () => ({ useWorkflows: () => ({ workflows: [] }) }));

const { savedProjects } = vi.hoisted(() => ({
  savedProjects: [
    { slug: "test-project", project_id: "project-test", path: "/test/project" },
    { slug: "other-project", project_id: "project-other", path: "/other/project" },
  ],
}));

Element.prototype.scrollIntoView = vi.fn();

vi.mock("../../bindings", async () => {
  const { withBuiltinProviders } = await import("../../test/localChatCatalog");
  const ok = (data: unknown) => vi.fn().mockResolvedValue({ status: "ok", data });
  const listener = () => ({ listen: vi.fn(() => Promise.resolve(() => {})) });
  return {
    commands: {
      prewarmLocalChatSession: ok(false),
      releaseLocalChatStandby: ok(null),
      loadLocalChatProjectHistory: ok({ sessions: [], excludedIds: [] }),
      loadCachedLocalChatProjectExclusions: ok([]),
      getTaskRunHistory: ok({ entries: [], has_more: false, hidden_completed_count: 0 }),
      discoverLocalChatChildSessions: ok([]),
      loadLocalChatSessionReplay: ok({ events: [], cache_key: null, next_cursor: null, has_more: false }),
      getCurrentProject: ok("/test/project"),
      getCurrentProjectPath: ok("/test/project"),
      getLocalFileRoots: ok(["/test/project"]),
      getProjects: ok(savedProjects),
      getSupportedLocalChatHarnesses: ok(
        withBuiltinProviders({
          default_harness: "claude",
          harnesses: [
            {
              harness: "claude", label: "Claude", available: true, unavailable_reason: null,
              default_model_id: "sonnet", supports_resume: true,
              models: [{ id: "sonnet", label: "Sonnet" }, { id: "opus", label: "Opus" }],
            },
          ],
        })
      ),
      createLocalChatSession: ok(null),
      inferLocalChatSessionTitle: ok({ title: "Inferred Title", confidence: 0.91, sufficient_signal: true }),
      sendLocalChatMessage: ok(null),
      closeLocalChatSession: ok(null),
    },
    events: {
      taskChangedEvent: listener(),
      localChatSessionInitEvent: listener(),
      localChatSessionUsageEvent: listener(),
      localChatTextEvent: listener(),
      localChatAnnotationEvent: listener(),
      localChatToolCallEvent: listener(),
      localChatToolResultEvent: listener(),
      permissionRequestEvent: listener(),
      localChatSessionEndEvent: listener(),
      localChatSessionErrorEvent: listener(),
      localChatSessionWarningEvent: listener(),
    },
  };
});

function createSession(overrides: Partial<ChatSession> = {}): ChatSession {
  return {
    id: "s1",
    label: "New Chat",
    messages: [],
    status: "open",
    harness: "claude",
    backendSessionId: null,
    providerResumeId: null,
    ...overrides,
  };
}

describe("ChatWindowManager", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  beforeEach(() => {
    localStorage.clear();
    setConversationScope("project");
    clearPersistedLocalChatSessions();
    useNotificationStore.getState().clearNotifications();
    vi.clearAllMocks();
    queryClient.removeQueries({ queryKey: ["local-chat-project-history"] });
    vi.mocked(commands.loadLocalChatProjectHistory).mockResolvedValue({ status: "ok", data: { sessions: [], excludedIds: [] } });
    vi.mocked(commands.closeLocalChatSession).mockResolvedValue({ status: "ok", data: null });
    useChatStore.setState({
      sessions: {},
      activeSessionId: null,
      paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
      panelOpen: false,
    });
    useUIStore.getState().resetPanelFocus();
    useUIStore.getState().resetPanelLayout();
    useUIStore.getState().setChatPanelPresentation("compact");
  });

  it("expands and collapses with Cmd+\\ and restores the prior normal width", () => {
    vi.stubGlobal("innerWidth", 1200);
    useChatStore.setState({
      sessions: { s1: createSession() },
      activeSessionId: "s1",
      paneLayout: { order: [{ id: "pane-s1", sessionId: "s1" }], activeId: "pane-s1" },
      panelOpen: true,
    });
    render(<ChatWindowManager />, { wrapper: MemoryRouter });

    const panel = screen.getByTestId("chat-window-manager");
    expect(screen.getByTestId("chat-resize-handle")).toHaveAttribute("aria-valuenow", "384");

    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    expect(panel).toHaveAttribute("data-maximized", "true");
    expect(screen.getByTestId("chat-resize-handle")).toHaveAttribute("aria-valuenow", "1146");
    expect(localStorage.getItem("chat-window-manager-width")).toBe("384");

    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    expect(panel).not.toHaveAttribute("data-maximized");
    expect(screen.getByTestId("chat-resize-handle")).toHaveAttribute("aria-valuenow", "384");
  });

  it("keeps the history usable under All projects with no conversation open, and starts one only once a project is chosen", async () => {
    vi.stubGlobal("innerWidth", 1800);
    useChatStore.setState({ panelOpen: true });
    act(() => { setConversationScope("all"); });
    render(<ChatWindowManager />, { wrapper: MemoryRouter });

    expect(screen.getByTestId("chat-empty-workspace")).toHaveTextContent("No conversation open");
    expect(screen.queryByTestId("local-chat-mini-panel")).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Show conversations" }));
    expect(screen.getByTestId("local-chat-mini-panel")).toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: /New conversation/ }));
    const { overlay } = useUIStore.getState();
    expect(Object.keys(useChatStore.getState().sessions)).toEqual([]);
    if (overlay.kind !== "chat_project") throw new Error("expected the project picker");

    act(() => { overlay.choose({ slug: "other-project", path: "/other/project" }); });

    expect(await screen.findByTestId("local-chat-project-context")).toHaveTextContent("other-project");
    expect(screen.queryByTestId("chat-empty-workspace")).not.toBeInTheDocument();
  });

  it("stops showing a chat as working in the sidebar while it waits for an answer", async () => {
    vi.stubGlobal("innerWidth", 1800);
    const questions = [{ question: "Which target?", header: "Deploy", options: [{ label: "Staging", description: "" }], multi_select: false }];
    const turn = { phase: "active" as const, localId: "local-1", turnId: "turn-1" };
    const working = createSession({
      projectPath: "/test/project",
      providerResumeId: "conversation-1",
      hasUserMessage: true,
      phase: runtimePhase({ turn, backend: "backend-1", compacting: false, summary: null }, "streaming"),
      messages: [{ kind: "user", text: "Ship it", timestamp: "2026-07-14T00:00:00Z" }],
    });
    void persistLocalChatSession(working);
    useChatStore.setState({
      sessions: { s1: working },
      activeSessionId: "s1",
      paneLayout: { ...EMPTY_WORKSPACE, order: [{ id: "pane-s1", sessionId: "s1" }], activeId: "pane-s1" },
      panelOpen: true,
    });
    render(<ChatWindowManager />, { wrapper: MemoryRouter });
    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    const rowActivity = () => screen.getByTestId("local-chat-mini-panel").querySelector(".hc-mini-history-row")?.getAttribute("data-activity");
    await waitFor(() => { expect(rowActivity()).toBe("thinking"); });

    act(() => {
      routePermissionRequestEvent({
        request_id: "request-1", session_id: "backend-1", tool_name: "AskUserQuestion", tool_use_id: "tool-1",
        input: { questions }, message: "", questions, input_error: null,
      });
    });
    expect(rowActivity()).toBeNull();

    act(() => { useChatStore.getState().resolveUserQuestion("s1", "request-1", { "Which target?": "Staging" }); });
    expect(rowActivity()).toBe("thinking");
  });

  it("uses keyboard shortcuts to switch, move and close chats", () => {
    vi.stubGlobal("innerWidth", 1800);
    const first = useChatStore.getState().openSession("Task One");
    const second = useChatStore.getState().startFreshSessionInNewTab("Task Two");
    const third = useChatStore.getState().startFreshSessionInNewTab("Task Three");

    render(<ChatWindowManager />, { wrapper: MemoryRouter });
    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    fireEvent.keyDown(window, { key: "¡", code: "Digit1", metaKey: true, altKey: true });
    expect(useChatStore.getState().activeSessionId).toBe(first);

    fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
    expect(useChatStore.getState().activeSessionId).toBe(second);

    fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
    expect(useChatStore.getState().activeSessionId).toBe(third);

    const sessionOrder = () => useChatStore.getState().paneLayout.order.map((pane) => pane.sessionId);
    fireEvent.keyDown(window, { key: "ArrowLeft", metaKey: true, altKey: true, shiftKey: true });
    expect(sessionOrder()).toEqual([first, third, second]);
    fireEvent.keyDown(window, { key: "ArrowRight", metaKey: true, altKey: true, shiftKey: true });
    expect(sessionOrder()).toEqual([first, second, third]);

    fireEvent.keyDown(window, { key: "|", code: "Backslash", metaKey: true, altKey: true, shiftKey: true });
    expect(sessionOrder()).toEqual([first, second]);
    expect(useChatStore.getState().sessions[third]).toBeDefined();
  });

  it("toggles chat keyboard shortcut hints with Cmd+Shift+Slash", () => {
    useChatStore.getState().openSession("Task One");
    render(<ChatWindowManager />, { wrapper: MemoryRouter });

    fireEvent.keyDown(window, { key: "/", metaKey: true, shiftKey: true });
    expect(screen.getByRole("dialog", { name: "Chat keyboard shortcuts" })).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "/", metaKey: true, shiftKey: true });
    expect(screen.queryByRole("dialog", { name: "Chat keyboard shortcuts" })).not.toBeInTheDocument();
  });

  it("deletes a live chat immediately while closing its backend, and notifies on cleanup failure", async () => {
    const user = userEvent.setup();
    vi.mocked(commands.closeLocalChatSession).mockResolvedValueOnce({
      status: "error",
      error: { SendFailed: "pipe closed" },
    } as never);
    const id = useChatStore.getState().openSession("Live Task", "/test/project");
    useChatStore.getState().addMessage(id, { kind: "user", text: "live question", timestamp: "2026-01-01T00:00:00Z" });
    useChatStore.getState().setBackendSessionId(id, "live-backend-session");

    render(<ChatWindowManager />, { wrapper: MemoryRouter });
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    await user.click(await screen.findByLabelText("Delete local chat Live Task"));

    expect(commands.closeLocalChatSession).toHaveBeenCalledWith("live-backend-session");
    expect(loadPersistedLocalChatSession(id)).toBeNull();
    expect(useChatStore.getState().sessions[id]).toBeUndefined();
    await waitFor(() => {
      expect(useNotificationStore.getState().notifications).toEqual(
        expect.arrayContaining([expect.objectContaining({ type: "error", entityId: `local-chat-close-${id}` })])
      );
    });
  });

  it("refocuses the same composer and preserves its draft when reopening during exit", () => {
    useChatStore.getState().openSession("Task A", "/test/project");
    render(
      <>
        <button type="button">Outside chat</button>
        <ChatWindowManager />
      </>,
      { wrapper: MemoryRouter }
    );
    const composer = screen.getByTestId("local-chat-composer");
    fireEvent.change(composer, { target: { value: "keep this draft" } });

    act(() => { useChatStore.getState().setPanelOpen(false); });
    expect(screen.getByTestId("chat-window-manager")).toHaveClass("is-closing");
    screen.getByRole("button", { name: "Outside chat" }).focus();
    act(() => { useChatStore.getState().setPanelOpen(true); });

    expect(screen.getByTestId("local-chat-composer")).toBe(composer);
    expect(composer).toHaveFocus();
    expect(composer).toHaveValue("keep this draft");
  });

  it("opens the active pane's find bar with Cmd+F and closes it with Escape", async () => {
    useChatStore.getState().openSession("Find chat", "/test/project");
    render(<ChatWindowManager />, { wrapper: MemoryRouter });

    fireEvent.keyDown(window, { key: "f", code: "KeyF", metaKey: true });
    const input = await screen.findByTestId("pane-find-input");
    await waitFor(() => { expect(input).toHaveFocus(); });

    fireEvent.keyDown(input, { key: "Escape" });
    expect(screen.queryByTestId("pane-find-input")).toBeNull();
    expect(useChatStore.getState().panelOpen).toBe(true);
  });
});
