import {readSessions} from "../../query/localChatSessionQueries";
import { StrictMode } from "react";
import { EMPTY_WORKSPACE } from "../../stores/chatWorkspace";
import { describe, it, expect, afterEach, beforeEach, vi } from "vitest";
import { clickPaneControl } from "../../test/paneControls";
import { endPanelMotion } from "../../test/panelMotion";
import {
  render,
  screen,
  act,
  fireEvent,
  within,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { CommandPalette } from "../CommandPalette/CommandPalette";
import { FloatingChatLauncher } from "./FloatingChatLauncher";

vi.mock("../../hooks/useTasks", () => ({
  useTasks: () => ({ tasks: [] }),
}));

vi.mock("../../hooks/useWorkflows", () => ({
  useWorkflows: () => ({ workflows: [] }),
}));

const { savedProjects } = vi.hoisted(() => {
  const savedProjects = [
    { slug: "test-project", project_id: "project-test", path: "/test/project" },
    { slug: "old-project", project_id: "project-old", path: "/old/project" },
    { slug: "new-project", project_id: "project-new", path: "/new/project" },
  ];
  return { savedProjects };
});

import { ChatWindowManager } from "./ChatWindowManager";
import { useChatStore } from "../../stores/chatStore";
import { useProjectScopeStore } from "../../stores/projectSelection";
import {
  applyBackgroundUpdate,
  EMPTY_BACKGROUND_WORK,
} from "../../stores/backgroundWork";
import { usePanelFocusStore } from "../../stores/panelFocusStore";
import { usePanelLayoutStore } from "../../stores/panelLayoutStore";
import type { ChatSession } from "../../stores/chatStore";
import {
  clearPersistedLocalChatSessions,
  loadPersistedLocalChatSession,
  persistLocalChatSession,
} from "../../query/localChatPersistence";
import { HISTORY_WIDTH_STORAGE_KEY } from "../../hooks/useChatHistoryPanelLayout";
import { commands, events, type LocalChatProjectHistory } from "../../bindings";
import { queryClient } from "../../query";
import { useNotificationStore } from "../../stores/notificationStore";
import { useShellStore } from "../../stores/shellStore";

const DEFAULT_TURN_SETTINGS = {
  speed_tier: null,
  model_id: null,
  reasoning_effort: null,
  permission_mode: "default",
};

// Mock scrollIntoView
Element.prototype.scrollIntoView = vi.fn();

// Mock the bindings (needed by useLocalChat + useCurrentProject inside ChatWindow)
vi.mock("../../bindings", async () => {
  const { withBuiltinProviders } = await import("../../test/localChatCatalog");
  return {
    commands: {
      prewarmLocalChatSession: vi.fn().mockResolvedValue({ status: "ok", data: false }),
      releaseLocalChatStandby: vi.fn().mockResolvedValue({ status: "ok", data: null }),
      loadLocalChatProjectHistory: vi.fn(),
      loadCachedLocalChatProjectExclusions: vi.fn(),
      getTaskRunHistory: vi.fn().mockResolvedValue({
        status: "ok",
        data: { entries: [], has_more: false, hidden_completed_count: 0 },
      }),
      discoverLocalChatChildSessions: vi
        .fn()
        .mockResolvedValue({ status: "ok", data: [] }),
      loadLocalChatSessionReplay: vi.fn().mockResolvedValue({
        status: "ok",
        data: {
          events: [],
          cache_key: null,
          next_cursor: null,
          has_more: false,
        },
      }),
      getCurrentProject: vi.fn().mockResolvedValue({
        status: "ok",
        data: "/test/project",
      }),
      getCurrentProjectPath: vi.fn().mockResolvedValue({
        status: "ok",
        data: "/test/project",
      }),
      getLocalFileRoots: vi.fn().mockResolvedValue({
        status: "ok",
        data: ["/test/project"],
      }),
      getProjects: vi.fn().mockResolvedValue({
        status: "ok",
        data: savedProjects,
      }),
      getSupportedLocalChatHarnesses: vi.fn().mockResolvedValue({
        status: "ok",
        data: withBuiltinProviders({
          default_harness: "claude",
          harnesses: [
            {
              harness: "claude",
              label: "Claude",
              available: true,
              unavailable_reason: null,
              default_model_id: "sonnet",
              supports_resume: true,
              models: [
                { id: "sonnet", label: "Sonnet" },
                { id: "opus", label: "Opus" },
                { id: "haiku", label: "Haiku" },
                { id: "fable", label: "Fable" },
              ],
            },
            {
              harness: "codex",
              label: "Codex",
              available: true,
              unavailable_reason: null,
              default_model_id: "gpt-5.5",
              default_reasoning_effort: "medium",
              reasoning_efforts: [{ id: "medium", label: "Medium" }],
              supports_resume: true,
              models: [
                {
                  id: "gpt-5.5",
                  label: "GPT-5.5",
                  supported_reasoning_effort_ids: null,
                },
              ],
            },
          ],
        }),
      }),
      createLocalChatSession: vi.fn().mockResolvedValue({ status: "ok" }),
      inferLocalChatSessionTitle: vi.fn().mockResolvedValue({
        status: "ok",
        data: {
          title: "Inferred Title",
          confidence: 0.91,
          sufficient_signal: true,
        },
      }),
      sendLocalChatMessage: vi.fn().mockResolvedValue({ status: "ok" }),
      closeLocalChatSession: vi.fn().mockResolvedValue({ status: "ok" }),
    },
    events: {
      taskChangedEvent: { listen: vi.fn(() => Promise.resolve(() => {})) },
      localChatSessionInitEvent: {
        listen: vi.fn(() => Promise.resolve(() => {})),
      },
      localChatSessionUsageEvent: {
        listen: vi.fn(() => Promise.resolve(() => {})),
      },
      localChatTextEvent: { listen: vi.fn(() => Promise.resolve(() => {})) },
      localChatAnnotationEvent: {
        listen: vi.fn(() => Promise.resolve(() => {})),
      },
      localChatToolCallEvent: {
        listen: vi.fn(() => Promise.resolve(() => {})),
      },
      localChatToolResultEvent: {
        listen: vi.fn(() => Promise.resolve(() => {})),
      },
      permissionRequestEvent: {
        listen: vi.fn(() => Promise.resolve(() => {})),
      },
      localChatSessionEndEvent: {
        listen: vi.fn(() => Promise.resolve(() => {})),
      },
      localChatSessionErrorEvent: {
        listen: vi.fn(() => Promise.resolve(() => {})),
      },
      localChatSessionWarningEvent: {
        listen: vi.fn(() => Promise.resolve(() => {})),
      },
    },
  };
});

/** Seed store state with the active session shown in a tab, as the store keeps it. */
function seedChats(state: Partial<ReturnType<typeof useChatStore.getState>>) {
  const id = state.activeSessionId;
  useChatStore.setState({
    ...state,
    paneLayout: id
      ? { order: [{ id: `pane-${id}`, sessionId: id }], activeId: `pane-${id}` }
      : { order: [], activeId: null },
  });
}

function createSession(overrides: Partial<ChatSession> = {}): ChatSession {
  return {
    id: `session-${Date.now()}-${Math.random()}`,
    label: "Test Task",
    messages: [],
    status: "open",
    harness: "claude",
    backendSessionId: null,
    providerResumeId: null,
    ...overrides,
  };
}

function createPersistedHistorySession(
  id: string,
  title: string,
  projectPath: string | null,
  timestamp: string,
  overrides: Partial<ChatSession> = {}
): ChatSession {
  const session = createSession({
    id,
    label: title,
    title,
    projectPath,
    messages: [
      {
        kind: "user",
        text: `${title} message`,
        timestamp,
      },
    ],
    ...overrides,
  });
  persistLocalChatSession(session);
  return session;
}

function expectChatWidth(width: number) {
  expect(screen.getByTestId("chat-resize-handle")).toHaveAttribute(
    "aria-valuenow",
    String(width)
  );
}

/** The compact panel keeps its workspace controls in the header's ⋯ menu. */
function expandWorkspaceButton(): HTMLElement {
  fireEvent.click(screen.getByTestId("pane-overflow-menu"));
  return screen.getByRole("menuitem", { name: "Expand chat workspace" });
}

describe("ChatWindowManager", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  beforeEach(() => {
    localStorage.clear();
    clearPersistedLocalChatSessions();
    useNotificationStore.getState().clearNotifications();
    vi.clearAllMocks();
    queryClient.removeQueries({ queryKey: ["local-chat-project-history"] });
    vi.mocked(commands.loadLocalChatProjectHistory).mockResolvedValue({
      status: "ok",
      data: { sessions: [], excludedIds: [] },
    });
    vi.mocked(commands.loadCachedLocalChatProjectExclusions).mockResolvedValue({
      status: "ok",
      data: [],
    });
    vi.mocked(commands.discoverLocalChatChildSessions).mockResolvedValue({
      status: "ok",
      data: [],
    });
    vi.mocked(commands.loadLocalChatSessionReplay).mockResolvedValue({
      status: "ok",
      data: { events: [], cache_key: null, next_cursor: null, has_more: false },
    });
    vi.mocked(commands.getCurrentProject).mockResolvedValue({
      status: "ok",
      data: "/test/project",
    });
    vi.mocked(commands.getLocalFileRoots).mockResolvedValue({
      status: "ok",
      data: ["/test/project"],
    });
    vi.mocked(commands.getCurrentProjectPath).mockResolvedValue({
      status: "ok",
      data: "/test/project",
    });
    vi.mocked(commands.getProjects).mockResolvedValue({
      status: "ok",
      data: savedProjects,
    });
    vi.mocked(commands.createLocalChatSession).mockResolvedValue({
      status: "ok",
      data: null,
    });
    vi.mocked(commands.sendLocalChatMessage).mockResolvedValue({
      status: "ok",
      data: null,
    });
    vi.mocked(commands.closeLocalChatSession).mockResolvedValue({
      status: "ok",
      data: null,
    });
    useChatStore.setState({
      sessions: {},
      activeSessionId: null,
      paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
      panelOpen: false,
    });
    usePanelFocusStore.getState().reset();
    usePanelLayoutStore.getState().reset();
    useShellStore.setState({ chatPanelPresentation: "compact" });
  });

  it("does not render when panel is closed", () => {
    const session = createSession({ id: "s1" });
    seedChats({
      sessions: { s1: session },
      activeSessionId: "s1",
      panelOpen: false,
    });

    const { container } = render(<ChatWindowManager />);
    expect(container.innerHTML).toBe("");
  });

  it("shows cached rows while loading only the visible project's filtered history", async () => {
    const timestamp = "2026-01-01T00:00:00Z";
    createPersistedHistorySession(
      "cached-a",
      "Cached A",
      "/test/project",
      timestamp
    );
    createPersistedHistorySession(
      "completed-a",
      "Completed A",
      "/test/project",
      timestamp,
      { harness: "acp" }
    );
    createPersistedHistorySession(
      "cached-b",
      "Cached B",
      "/old/project",
      timestamp
    );
    // The last read's exclusions hide completed rows before the next read returns.
    vi.mocked(commands.loadCachedLocalChatProjectExclusions).mockResolvedValue({
      status: "ok",
      data: ["completed-a"],
    });
    const load = vi.mocked(commands.loadLocalChatProjectHistory);
    const pending: Array<(data: LocalChatProjectHistory) => void> = [];
    load.mockImplementation(
      () =>
        new Promise((resolve) => {
          pending.push((data) => resolve({ status: "ok", data }));
        })
    );
    useChatStore.getState().openSession("Active", "/test/project");

    render(
      <StrictMode>
        <ChatWindowManager />
      </StrictMode>
    );
    await waitFor(() => expect(commands.getProjects).toHaveBeenCalled());
    expect(load).not.toHaveBeenCalled();

    fireEvent.click(expandWorkspaceButton());
    let sidebar = within(screen.getByTestId("local-chat-mini-panel"));
    expect(
      await sidebar.findByRole("button", { name: /Load local chat Cached A/ })
    ).toBeVisible();
    await waitFor(() =>
      expect(
        sidebar.queryByRole("button", { name: /Load local chat Completed A/ })
      ).toBeNull()
    );
    await waitFor(() =>
      expect(load.mock.calls).toEqual([["project-test", false]])
    );

    fireEvent.keyDown(window, { key: "b", metaKey: true });
    endPanelMotion();
    expect(screen.queryByTestId("local-chat-mini-panel")).toBeNull();
    fireEvent.keyDown(window, { key: "b", metaKey: true });
    sidebar = within(screen.getByTestId("local-chat-mini-panel"));
    expect(load.mock.calls).toEqual([["project-test", false]]);

    await act(async () =>
      pending.shift()!({
        excludedIds: ["completed-a"],
        sessions: [
          {
            id: "child-a",
            label: "Child A",
            title: "Catalog child A",
            titleStatus: "manual",
            titleConfidence: null,
            titleUserMessageCount: 0,
            harness: "claude",
            model: null,
            selectedModelId: null,
            selectedReasoningEffort: null,
            selectedPersonality: null,
            permissionMode: null,
            createdAt: timestamp,
            updatedAt: timestamp,
            projectPath: "/test/project",
            providerResumeId: null,
            parentChatId: "cached-a",
            threadTotalTokens: null,
            hasUserMessage: true,
            messageCount: 1,
            lifecycle: "idle",
            status: "open",
          },
        ],
      })
    );
    expect(
      sidebar.queryByRole("button", { name: /Load local chat Completed A/ })
    ).toBeNull();
    expect(
      sidebar.getByRole("button", { name: /Load local chat Cached A/ })
    ).toBeVisible();

    expect(
      sidebar.queryByRole("button", { name: /Load local chat Catalog child A/ })
    ).toBeNull();
    fireEvent.click(
      await sidebar.findByRole("button", { name: "Subagents for Cached A" })
    );
    expect(
      sidebar.getByRole("button", {
        name: /Open spawned agent Catalog child A/,
      })
    ).toBeVisible();

    // Opting in reads completed chats on demand and marks them completed.
    fireEvent.click(sidebar.getByRole("button", { name: "Chat list filters" }));
    fireEvent.click(
      sidebar.getByRole("menuitemcheckbox", { name: "Show completed" })
    );
    await waitFor(() =>
      expect(load.mock.calls.at(-1)).toEqual(["project-test", true])
    );
    await act(async () => pending.shift()!({ excludedIds: [], sessions: [] }));
    const completedRow = await sidebar.findByRole("button", {
      name: /Load local chat Completed A/,
    });
    expect(
      within(
        completedRow.closest(".hc-mini-history-row") as HTMLElement
      ).getByRole("img", { name: "Completed conversation" })
    ).toBeInTheDocument();
    fireEvent.click(sidebar.getByRole("button", { name: "Chat list filters" }));
    fireEvent.click(
      sidebar.getByRole("menuitemcheckbox", { name: "Show completed" })
    );

    // A late read for the previous project cannot change the selected view.
    load.mockClear();
    fireEvent.keyDown(window, { key: "b", metaKey: true });
    fireEvent.keyDown(window, { key: "b", metaKey: true });
    sidebar = within(screen.getByTestId("local-chat-mini-panel"));
    await waitFor(() =>
      expect(load.mock.calls).toEqual([["project-test", false]])
    );
    fireEvent.click(sidebar.getByRole("button", { name: "old-project" }));
    expect(
      await sidebar.findByRole("button", { name: /Load local chat Cached B/ })
    ).toBeVisible();
    await waitFor(() =>
      expect(load.mock.calls).toEqual([
        ["project-test", false],
        ["project-old", false],
      ])
    );
    const [finishLateA, finishB] = pending.splice(0);
    await act(async () => finishB({ excludedIds: [], sessions: [] }));
    await act(async () =>
      finishLateA({ excludedIds: ["cached-b"], sessions: [] })
    );
    expect(
      sidebar.getByRole("button", { name: /Load local chat Cached B/ })
    ).toBeVisible();
  });

  it("refreshes again when a task completes while an earlier read is in flight", async () => {
    const timestamp = "2026-01-01T00:00:00Z";
    const association = (ticketId: string) => ({ association: { ticketId } });
    createPersistedHistorySession(
      "linked-a",
      "Linked A",
      "/test/project",
      timestamp,
      association("task-a") as Partial<ChatSession>
    );
    createPersistedHistorySession(
      "linked-b",
      "Linked B",
      "/test/project",
      timestamp,
      association("task-b") as Partial<ChatSession>
    );
    const taskListeners: Array<(event: { payload: unknown }) => void> = [];
    vi.mocked(events.taskChangedEvent.listen).mockImplementation((handler) => {
      taskListeners.push(handler as (event: { payload: unknown }) => void);
      return Promise.resolve(() => {});
    });
    const load = vi.mocked(commands.loadLocalChatProjectHistory);
    const pending: Array<(data: LocalChatProjectHistory) => void> = [];
    load.mockImplementation(
      () =>
        new Promise((resolve) => {
          pending.push((data) => resolve({ status: "ok", data }));
        })
    );
    useChatStore.getState().openSession("Active", "/test/project");

    render(<ChatWindowManager />);
    fireEvent.click(
      (await screen.findByTestId("pane-overflow-menu"), expandWorkspaceButton())
    );
    await waitFor(() => expect(load).toHaveBeenCalledTimes(1));
    await act(async () => pending.shift()!({ excludedIds: [], sessions: [] }));

    const completed = (taskId: string) => ({
      payload: { scope: { connection_id: "test-connection", project_id: "project-test" }, task_id: taskId, task: { completed_at: timestamp } },
    });
    act(() => taskListeners.forEach((listen) => listen(completed("task-a"))));
    await waitFor(() => expect(load).toHaveBeenCalledTimes(2));
    // Task B changes after the read for task A started.
    act(() => taskListeners.forEach((listen) => listen(completed("task-b"))));
    await act(async () =>
      pending.shift()!({ excludedIds: ["linked-a"], sessions: [] })
    );
    await waitFor(() => expect(load).toHaveBeenCalledTimes(3));
    await act(async () =>
      pending.shift()!({ excludedIds: ["linked-a", "linked-b"], sessions: [] })
    );

    const sidebar = within(screen.getByTestId("local-chat-mini-panel"));
    await waitFor(() =>
      expect(
        sidebar.queryByRole("button", { name: /Load local chat Linked B/ })
      ).toBeNull()
    );
  });

  it("renders the panel while a session lookup is pending", () => {
    useChatStore.setState({
      sessions: {},
      activeSessionId: null,
      panelOpen: true,
    });

    render(<ChatWindowManager />);

    expect(screen.getByTestId("chat-window-manager")).toBeInTheDocument();
    expect(screen.queryByTestId("chat-pane")).not.toBeInTheDocument();
  });

  it("does not show a resume notice for an empty pane with history available", () => {
    createPersistedHistorySession(
      "resume-session",
      "Task Chat",
      "/test/project",
      "2026-01-01T00:00:00Z"
    );
    const empty = createSession({
      id: "empty-session",
      label: "New Chat",
      projectPath: "/test/project",
      hasUserMessage: false,
    });
    useChatStore.setState({
      sessions: { [empty.id]: empty },
      activeSessionId: empty.id,
      paneLayout: {
        ...EMPTY_WORKSPACE,
        order: [{ id: "pane-empty", sessionId: empty.id }],
        activeId: "pane-empty",
      },
      panelOpen: true,
    });

    render(<ChatWindowManager />);

    expect(screen.queryByTestId("local-chat-resume-prompt")).toBeNull();
    expect(
      screen.getByText("Create, edit, and delete tasks, steps, and workflows")
    ).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "last session" })).toBeNull();
  });

  it("renders the active session as a single header band, with no tabs", () => {
    const s1 = createSession({
      id: "s1",
      label: "New Chat",
    });

    seedChats({
      sessions: { s1 },
      activeSessionId: "s1",
      panelOpen: true,
    });

    render(<ChatWindowManager />);

    // The session label is the header title; tabs were removed.
    expect(screen.getByText("New Chat")).toBeInTheDocument();
    expect(screen.queryAllByRole("tab")).toHaveLength(0);
    expect(usePanelLayoutStore.getState().chat).toEqual({
      isPresent: true,
      renderedWidth: 384,
      isMaximized: false,
    });
  });

  it("expands and collapses with Cmd+\\ and restores the prior normal width", () => {
    vi.stubGlobal("innerWidth", 1200);
    const s1 = createSession({
      id: "s1",
      label: "New Chat",
    });

    seedChats({
      sessions: { s1 },
      activeSessionId: "s1",
      panelOpen: true,
    });

    render(<ChatWindowManager />);

    const panel = screen.getByTestId("chat-window-manager");
    expectChatWidth(384);

    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    expect(panel).toHaveAttribute("data-maximized", "true");
    expectChatWidth(1146);
    expect(usePanelLayoutStore.getState().chat).toEqual({
      isPresent: true,
      renderedWidth: 1146,
      isMaximized: true,
    });
    expect(localStorage.getItem("chat-window-manager-width")).toBe("384");

    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    expect(panel).not.toHaveAttribute("data-maximized");
    expectChatWidth(384);
  });

  it("opens a closed panel straight into the maximized view", () => {
    const s1 = createSession({ id: "s1", label: "New Chat" });
    seedChats({
      sessions: { s1 },
      activeSessionId: "s1",
      panelOpen: false,
    });
    render(<ChatWindowManager />);

    // openRunInChat: expand, then open the panel, before the panel mounts.
    act(() => {
      useShellStore.getState().setChatPanelPresentation("expanded");
      useChatStore.setState({ panelOpen: true });
    });

    expect(screen.getByTestId("chat-window-manager")).toHaveAttribute(
      "data-maximized",
      "true"
    );
    expect(useShellStore.getState().chatPanelPresentation).toBe("expanded");
  });

  it("toggles the wide project chat view from the header control", async () => {
    const user = userEvent.setup();
    vi.stubGlobal("innerWidth", 1200);
    const s1 = createSession({
      id: "s1",
      label: "New Chat",
    });

    seedChats({
      sessions: { s1 },
      activeSessionId: "s1",
      panelOpen: true,
    });

    render(<ChatWindowManager />);

    const panel = screen.getByTestId("chat-window-manager");
    await user.click(expandWorkspaceButton());

    expect(panel).toHaveAttribute("data-maximized", "true");
    expect(screen.getByTestId("local-chat-mini-panel")).toBeInTheDocument();

    await user.click(
      screen.getByRole("button", { name: "Collapse chat workspace" })
    );

    expect(panel).not.toHaveAttribute("data-maximized");
  });

  it("shows mini thread rows with harness indicators and compact agent children in wide view", async () => {
    const user = userEvent.setup();
    vi.stubGlobal("innerWidth", 1200);
    const s1 = createSession({
      id: "s1",
      label: "Claude Chat",
      title: "Inspect Repo",
      titleStatus: "generated",
      projectPath: "/test/project",
      messages: [
        {
          kind: "user",
          text: "Inspect this repository",
          timestamp: "2024-01-01T11:59:59Z",
        },
        {
          kind: "assistant",
          text: "spawning",
          timestamp: "2024-01-01T12:00:00Z",
        },
        {
          kind: "tool_call",
          toolName: "Agent",
          toolId: "agent-1",
          input: JSON.stringify({
            description: "Inspect repo",
            subagent_type: "analysis",
            receiver_agents: [
              {
                thread_id: "agent-thread-1",
                agent_nickname: "Pasteur",
                agent_role: "reviewer",
              },
            ],
          }),
          timestamp: "2024-01-01T12:00:01Z",
        },
        {
          kind: "assistant",
          text: "child output",
          timestamp: "2024-01-01T12:00:02Z",
          parentToolUseId: "agent-1",
        },
      ],
    });
    const s2 = createSession({
      id: "s2",
      label: "Codex Chat",
      harness: "codex",
      projectPath: "/test/project",
      messages: [
        {
          kind: "user",
          text: "codex saved question",
          timestamp: "2024-01-01T12:00:03Z",
        },
      ],
    });
    persistLocalChatSession(s1);
    persistLocalChatSession(s2);

    seedChats({
      sessions: { s1, s2 },
      activeSessionId: "s1",
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    await user.click(expandWorkspaceButton());

    const miniPanel = within(screen.getByTestId("local-chat-mini-panel"));
    expect(miniPanel.getByText("Inspect Repo")).toBeInTheDocument();
    await user.click(
      miniPanel.getByRole("button", { name: "Subagents for Inspect Repo" })
    );
    expect(miniPanel.getByText("Pasteur")).toBeInTheDocument();
    expect(miniPanel.getByText("reviewer")).toBeInTheDocument();
    expect(miniPanel.getByText("Codex Chat")).toBeInTheDocument();
    expect(miniPanel.queryByText("child output")).not.toBeInTheDocument();
    expect(
      miniPanel.queryByText("codex saved question")
    ).not.toBeInTheDocument();
    expect(miniPanel.getByLabelText("Claude harness")).toBeInTheDocument();
    expect(miniPanel.getByLabelText("Codex harness")).toBeInTheDocument();
    expect(
      miniPanel.getByRole("button", {
        name: "Open spawned agent Pasteur from Inspect Repo",
      })
    ).toBeInTheDocument();
  });

  it("projects live thinking and compaction state onto the matching history rows", async () => {
    const user = userEvent.setup();
    vi.stubGlobal("innerWidth", 1200);
    const thinking = createSession({
      id: "thinking-session",
      label: "Thinking Chat",
      title: "Thinking Chat",
      projectPath: "/test/project",
      hasUserMessage: true,
      activeTurn: {
        localId: "local-thinking",
        turnId: "turn-thinking",
        phase: "active",
      },
    });
    const compacting = createSession({
      id: "compacting-session",
      label: "Compacting Chat",
      title: "Compacting Chat",
      harness: "codex",
      projectPath: "/test/project",
      hasUserMessage: true,
      compactionActive: true,
    });
    const idle = createSession({
      id: "idle-session",
      label: "Idle Chat",
      title: "Idle Chat",
      projectPath: "/test/project",
      hasUserMessage: true,
    });
    persistLocalChatSession(thinking);
    persistLocalChatSession(compacting);
    persistLocalChatSession(idle);
    useChatStore.setState({
      sessions: {
        [thinking.id]: thinking,
        [compacting.id]: compacting,
        [idle.id]: idle,
      },
      activeSessionId: thinking.id,
      paneLayout: {
        ...EMPTY_WORKSPACE,
        order: [{ id: "thinking-pane", sessionId: thinking.id }],
        activeId: "thinking-pane",
      },
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    await user.click(expandWorkspaceButton());

    const miniPanel = within(screen.getByTestId("local-chat-mini-panel"));
    const thinkingRow = miniPanel
      .getByRole("button", {
        name: "Load local chat Thinking Chat into active pane",
      })
      .closest(".hc-mini-history-row");
    const compactingRow = miniPanel
      .getByRole("button", {
        name: "Load local chat Compacting Chat into active pane",
      })
      .closest(".hc-mini-history-row");
    const idleRow = miniPanel
      .getByRole("button", {
        name: "Load local chat Idle Chat into active pane",
      })
      .closest(".hc-mini-history-row");

    expect(thinkingRow?.querySelector('[data-activity="thinking"]')).not.toBe(
      null
    );
    expect(
      compactingRow?.querySelector('[data-activity="compacting"]')
    ).not.toBe(null);
    expect(idleRow?.querySelector('[data-harness="claude"]')).not.toBeNull();
    expect(thinkingRow?.querySelector("[data-harness]")).toBeNull();
    expect(compactingRow?.querySelector("[data-harness]")).toBeNull();
  });

  it("groups persisted Codex children before opening any transcript", async () => {
    const user = userEvent.setup();
    const parent = createSession({
      id: "history-parent",
      label: "History parent",
      harness: "codex",
      providerResumeId: "history-root",
      status: "open",
      lifecycle: "idle",
    });
    const child = createSession({
      id: "history-child",
      label: "History worker",
      harness: "codex",
      providerResumeId: "history-worker",
      providerParentResumeId: "history-root",
      status: "open",
      lifecycle: "idle",
    });
    persistLocalChatSession(parent);
    persistLocalChatSession(child);
    const active = createSession({
      id: "unrelated-active",
      label: "Unrelated",
    });
    seedChats({
      sessions: { [active.id]: active },
      activeSessionId: active.id,
      panelOpen: true,
    });
    vi.mocked(commands.loadLocalChatSessionReplay).mockClear();
    render(<ChatWindowManager />);
    await user.click(expandWorkspaceButton());
    await user.click(
      await screen.findByRole("button", {
        name: "Unknown project",
      })
    );

    await user.click(
      await screen.findByRole("button", {
        name: "Subagents for History parent",
      })
    );

    expect(
      await screen.findByRole("button", {
        name: "Open spawned agent History worker from History parent",
      })
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", {
        name: "Load local chat History worker into active pane",
      })
    ).not.toBeInTheDocument();
    expect(commands.loadLocalChatSessionReplay).not.toHaveBeenCalled();
    await user.type(screen.getByRole("searchbox"), "History worker");
    expect(
      screen.getByRole("button", {
        name: "Open spawned agent History worker from History parent",
      })
    ).toBeInTheDocument();
  });

  it("discovers Codex child sessions outside the parent replay page and renders the selected conversation", async () => {
    const user = userEvent.setup();
    const parent = createSession({
      id: "parent",
      label: "Root conversation",
      harness: "codex",
      providerResumeId: "root-thread",
      projectPath: "/test/project",
    });
    persistLocalChatSession(parent);
    seedChats({
      sessions: { parent },
      activeSessionId: parent.id,
      panelOpen: true,
    });
    vi.mocked(commands.discoverLocalChatChildSessions).mockImplementation(
      async (input) => ({
        status: "ok",
        data:
          input.provider_resume_id === "root-thread"
            ? [
                {
                  provider_resume_id: "worker-thread",
                  spawn_tool_call_id: "spawn-outside-page",
                  label: "Codex worker",
                  is_active: true,
                },
              ]
            : [],
      })
    );
    vi.mocked(commands.loadLocalChatSessionReplay).mockResolvedValue({
      status: "ok",
      data: {
        cache_key: "child-revision",
        next_cursor: null,
        has_more: false,
        events: [
          JSON.stringify({
            version: 1,
            event_id: "child-answer",
            stream_id: "child",
            sequence: 1,
            correlation: {
              session_id: "worker-thread",
              thread_id: "worker-thread",
              item_id: "answer",
            },
            timestamp: "2026-01-01T00:00:00Z",
            semantics: "snapshot",
            type: "text",
            data: { text: "This is the child conversation" },
          }),
        ],
      },
    });
    render(<ChatWindowManager />);
    await user.click(expandWorkspaceButton());
    await user.click(
      await screen.findByRole("button", {
        name: "Subagents for Root conversation",
      })
    );

    const row = await screen.findByRole("button", {
      name: "Open spawned agent Codex worker from Root conversation",
    });
    expect(within(row).getByTestId("thinking-indicator")).toBeInTheDocument();
    await user.click(row);
    expect(
      await screen.findByText("This is the child conversation")
    ).toBeInTheDocument();
    expect(useChatStore.getState().sessions[parent.id].messages).toEqual(
      parent.messages
    );
    expect(
      useChatStore.getState().sessions[useChatStore.getState().activeSessionId!]
        .providerResumeId
    ).toBe("worker-thread");
  });

  it("opens spawned agent rows as provider thread sessions", async () => {
    const user = userEvent.setup();

    const parent = createSession({
      id: "parent",
      label: "Inspect Repo",
      harness: "codex",
      model: "gpt-5.5",
      projectPath: "/test/project",
      messages: [
        {
          kind: "user",
          text: "Inspect the repository",
          timestamp: "2024-01-01T11:59:59Z",
        },
        {
          kind: "assistant",
          text: "spawning nested reviewer",
          timestamp: "2026-01-09T23:59:59Z",
        },
        {
          kind: "tool_call",
          toolName: "Agent",
          toolId: "agent-1",
          input: JSON.stringify({
            description: "Inspect repo",
            subagent_type: "analysis",
            receiver_agents: [
              {
                thread_id: "agent-thread-1",
                agent_nickname: "Pasteur",
                agent_role: "reviewer",
              },
            ],
          }),
          timestamp: "2024-01-01T12:00:01Z",
        },
      ],
    });
    persistLocalChatSession(parent);
    persistLocalChatSession(
      createSession({
        id: "stale-child",
        label: "Pasteur",
        title: "Pasteur",
        harness: "codex",
        projectPath: "/test/project",
        providerResumeId: "agent-thread-1",
      })
    );

    seedChats({
      sessions: { parent },
      activeSessionId: "parent",
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    await user.click(expandWorkspaceButton());
    const miniPanel = within(screen.getByTestId("local-chat-mini-panel"));
    expect(
      miniPanel.queryByRole("button", {
        name: "Load local chat Pasteur into active pane",
      })
    ).not.toBeInTheDocument();
    await user.click(
      miniPanel.getByRole("button", { name: "Subagents for Inspect Repo" })
    );

    await user.click(
      miniPanel.getByRole("button", {
        name: "Open spawned agent Pasteur from Inspect Repo",
      })
    );

    await waitFor(() => {
      expect(useChatStore.getState().activeSessionId).toBe(
        "local-chat-codex-agent-thread-1"
      );
    });
    const selected =
      useChatStore.getState().sessions["local-chat-codex-agent-thread-1"];
    expect(selected).toMatchObject({
      label: "Pasteur",
      title: "Pasteur",
      harness: "codex",
      providerResumeId: "agent-thread-1",
    });
    expect(
      miniPanel.getByRole("button", {
        name: "Open spawned agent Pasteur from Inspect Repo",
      })
    ).toHaveAttribute("aria-current", "true");
    expect(selected?.messages).toEqual([]);
    expect(
      loadPersistedLocalChatSession("local-chat-codex-agent-thread-1")
    ).toBeNull();
  });

  it("keeps top-level provider sessions visible when their own outline references their provider thread", async () => {
    const user = userEvent.setup();
    const session = createSession({
      id: "real-session",
      label: "Project Pending Items Summary",
      title: "Project Pending Items Summary",
      harness: "codex",
      model: "gpt-5.5",
      projectPath: "/test/project",
      providerResumeId: "real-provider-thread",
      messages: [
        {
          kind: "tool_call",
          toolName: "Agent",
          toolId: "agent-1",
          input: JSON.stringify({
            description: "Project Pending Items Summary",
            receiver_agents: [
              {
                thread_id: "real-provider-thread",
                agent_nickname: "Project Pending Items Summary",
                agent_role: "analysis",
              },
            ],
          }),
          timestamp: "2024-01-01T12:00:01Z",
        },
      ],
    });
    persistLocalChatSession(session);

    seedChats({
      sessions: { [session.id]: session },
      activeSessionId: session.id,
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    await user.click(expandWorkspaceButton());
    const miniPanel = within(screen.getByTestId("local-chat-mini-panel"));
    expect(
      miniPanel.getByRole("button", {
        name: "Load local chat Project Pending Items Summary into active pane",
      })
    ).toBeInTheDocument();
    expect(
      miniPanel.queryByRole("button", {
        name: "Open spawned agent Project Pending Items Summary from Project Pending Items Summary",
      })
    ).not.toBeInTheDocument();
  });

  it("updates maximized width when the viewport resizes", () => {
    vi.stubGlobal("innerWidth", 1200);
    const s1 = createSession({ id: "s1", label: "Task A" });
    seedChats({
      sessions: { s1 },
      activeSessionId: "s1",
      panelOpen: true,
    });

    render(<ChatWindowManager />);

    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    expectChatWidth(1146);

    vi.stubGlobal("innerWidth", 900);
    fireEvent.resize(window);

    expectChatWidth(846);
  });

  it("keeps the expanded chat's left edge while a side panel opens and closes beside it", () => {
    vi.stubGlobal("innerWidth", 1200);
    const s1 = createSession({ id: "s1", label: "Task A" });
    seedChats({
      sessions: { s1 },
      activeSessionId: "s1",
      panelOpen: true,
    });

    render(<ChatWindowManager />);

    const panel = screen.getByTestId("chat-window-manager");
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    const restingLeft = panel.style.left;

    act(() => {
      usePanelLayoutStore.getState().setPanelReach("task-detail", 466);
    });

    expect(panel.style.left).toBe(restingLeft);
    expect(panel.style.right).toBe("calc(var(--frame-inset) + 466px)");
    expectChatWidth(680);

    act(() => {
      usePanelLayoutStore.getState().clearPanelReach("task-detail");
    });

    expect(panel.style.left).toBe(restingLeft);
    expect(panel.style.right).toBe("calc(var(--frame-inset) + 0px)");
    expectChatWidth(1146);
  });

  it("keeps the history sidebar width when a new chat opens as a tab", async () => {
    vi.stubGlobal("innerWidth", 1072);
    localStorage.setItem(HISTORY_WIDTH_STORAGE_KEY, "400");
    const user = userEvent.setup();
    useChatStore.getState().openSession("Task One", "/test/project");

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    const handle = screen.getByTestId("chat-history-resize-handle");
    expect(handle).toHaveAttribute("aria-valuemax", "640");
    expect(screen.getByTestId("local-chat-mini-panel")).toHaveAttribute(
      "data-sidebar-width",
      "400"
    );

    await user.click(screen.getByTestId("chat-tabs-new"));

    await waitFor(() => {
      expect(screen.getAllByRole("tab")).toHaveLength(2);
    });
    expect(screen.getAllByTestId("chat-pane")).toHaveLength(1);
    expect(handle).toHaveAttribute("aria-valuemax", "640");
    expect(screen.getByTestId("local-chat-mini-panel")).toHaveAttribute(
      "data-sidebar-width",
      "400"
    );
  });

  it("ignores Cmd+\\ when the chat panel is closed and keeps an empty panel open", () => {
    const s1 = createSession({ id: "s1", label: "Task A" });
    seedChats({
      sessions: { s1 },
      activeSessionId: "s1",
      panelOpen: false,
    });

    const { rerender } = render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    expect(screen.queryByTestId("chat-window-manager")).toBeNull();

    act(() => {
      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        panelOpen: true,
      });
    });
    rerender(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    expect(screen.getByTestId("chat-window-manager")).toBeInTheDocument();
  });

  it("toggles maximized width with Cmd+\\ while the composer is focused", async () => {
    const user = userEvent.setup();
    vi.stubGlobal("innerWidth", 1200);
    const s1 = createSession({
      id: "s1",
      label: "New Chat",
    });

    seedChats({
      sessions: { s1 },
      activeSessionId: "s1",
      panelOpen: true,
    });

    render(<ChatWindowManager />);

    const textarea = screen.getByTestId("local-chat-composer");
    await user.click(textarea);
    expect(textarea).toHaveFocus();

    const panel = screen.getByTestId("chat-window-manager");
    fireEvent.keyDown(textarea, { key: "\\", metaKey: true });

    expect(panel).toHaveAttribute("data-maximized", "true");
    expectChatWidth(1146);
  });

  it("manual keyboard resize exits maximized mode and stores the restored width", () => {
    vi.stubGlobal("innerWidth", 1200);
    const s1 = createSession({ id: "s1", label: "Task A" });
    seedChats({
      sessions: { s1 },
      activeSessionId: "s1",
      panelOpen: true,
    });

    render(<ChatWindowManager />);

    const panel = screen.getByTestId("chat-window-manager");
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    expect(panel).toHaveAttribute("data-maximized", "true");

    fireEvent.keyDown(screen.getByTestId("chat-resize-handle"), {
      key: "ArrowLeft",
    });

    expect(panel).not.toHaveAttribute("data-maximized");
    expectChatWidth(760);
    expect(localStorage.getItem("chat-window-manager-width")).toBe("760");
  });

  it("shows close panel button", () => {
    const s1 = createSession({ id: "s1", label: "Task A" });

    seedChats({
      sessions: { s1 },
      activeSessionId: "s1",
      panelOpen: true,
    });

    render(<ChatWindowManager />);

    expect(screen.getByTitle("Close chat panel")).toBeInTheDocument();
  });

  it("toggles panel when close panel button is clicked", async () => {
    const user = userEvent.setup();
    const s1 = createSession({
      id: "s1",
      label: "Task A",
      messages: [
        {
          kind: "user",
          text: "persist through close",
          timestamp: "2026-01-01T00:00:00Z",
        },
      ],
      providerResumeId: "conv-close",
      projectPath: "/test/project",
    });
    persistLocalChatSession(s1);

    seedChats({
      sessions: { s1 },
      activeSessionId: "s1",
      panelOpen: true,
    });

    render(<ChatWindowManager />);

    await user.click(screen.getByTitle("Close chat panel"));
    expect(useChatStore.getState().panelOpen).toBe(false);

    let reopened = "";
    act(() => {
      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        panelOpen: false,
      });
      reopened = useChatStore.getState().openSession("Task A", "/test/project");
    });
    expect(reopened).toBe("s1");
    expect(useChatStore.getState().sessions.s1.messages).toEqual([]);
    expect(useChatStore.getState().sessions.s1.providerResumeId).toBe(
      "conv-close"
    );
  });

  it("trash clears messages and prevents later restored session from reappearing", async () => {
    const user = userEvent.setup();
    const id = useChatStore.getState().openSession("Task A", "/test/project");
    useChatStore.getState().addMessage(id, {
      kind: "user",
      text: "delete this",
      timestamp: "2026-01-01T00:00:00Z",
    });
    useChatStore.getState().setProviderResumeId(id, "conv-delete");

    render(<ChatWindowManager />);

    await clickPaneControl(user, "Clear messages");

    expect(loadPersistedLocalChatSession(id)).toBeNull();
    expect(useChatStore.getState().sessions[id].messages).toEqual([]);

    let reopened = "";
    act(() => {
      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        panelOpen: false,
      });
      reopened = useChatStore.getState().openSession("Task A", "/test/project");
    });

    expect(reopened).not.toBe(id);
    expect(screen.queryByText("delete this")).not.toBeInTheDocument();
    expect(useChatStore.getState().sessions[reopened].messages).toEqual([]);
    expect(
      useChatStore.getState().sessions[reopened].providerResumeId
    ).toBeNull();
  });

  it("manages persisted local sessions without invoking backend chat persistence", async () => {
    const user = userEvent.setup();
    const first = useChatStore
      .getState()
      .openSession("Task One", "/test/project");
    useChatStore.getState().addMessage(first, {
      kind: "user",
      text: "first saved question",
      timestamp: "2026-01-01T00:00:00Z",
    });
    const second = useChatStore
      .getState()
      .startFreshSession("Task Two", "/test/project");
    useChatStore.getState().addMessage(second, {
      kind: "user",
      text: "second saved question",
      timestamp: "2026-01-02T00:00:00Z",
    });
    useChatStore.getState().addMessage(second, {
      kind: "assistant",
      text: "second saved answer",
      timestamp: "2026-01-02T00:00:00Z",
    });
    useChatStore.getState().setProviderResumeId(second, "conv-two");
    useChatStore.getState().focusSession(first);

    render(<ChatWindowManager />);

    await user.click(expandWorkspaceButton());
    const miniPanel = within(screen.getByTestId("local-chat-mini-panel"));
    expect(miniPanel.getByText("Task One")).toBeInTheDocument();
    expect(miniPanel.getByText("Task Two")).toBeInTheDocument();
    expect(miniPanel.getAllByLabelText("Claude harness")).toHaveLength(2);

    await user.click(
      screen.getByLabelText("Load local chat Task Two into active pane")
    );
    expect(useChatStore.getState().activeSessionId).toBe(second);
    expect(useChatStore.getState().sessions[second].providerResumeId).toBe(
      "conv-two"
    );

    await user.click(screen.getByLabelText("Delete local chat Task One"));
    expect(loadPersistedLocalChatSession(first)).toBeNull();
    expect(loadPersistedLocalChatSession(second)?.id).toBe(second);
    expect(
      miniPanel.queryByRole("button", { name: "Start fresh local chat" })
    ).not.toBeInTheDocument();
    expect(commands.createLocalChatSession).not.toHaveBeenCalled();
    expect(commands.sendLocalChatMessage).not.toHaveBeenCalled();
  });

  it("starts a fresh chat in the currently selected project instead of the active session's old project", async () => {
    vi.mocked(commands.getCurrentProjectPath).mockResolvedValue({
      status: "ok",
      data: "/new/project",
    });
    const user = userEvent.setup();
    const stale = useChatStore
      .getState()
      .openSession("Stale Project Chat", "/old/project");
    useChatStore.getState().focusSession(stale);

    render(<ChatWindowManager />);
    await waitFor(() => {
      expect(commands.getCurrentProjectPath).toHaveBeenCalled();
    });

    await user.click(expandWorkspaceButton());
    await clickPaneControl(user, "Start fresh local chat");

    await waitFor(() => {
      expect(useChatStore.getState().activeSessionId).not.toBe(stale);
    });
    const fresh = useChatStore.getState().activeSessionId;
    expect(fresh).not.toBeNull();
    expect(useChatStore.getState().sessions[fresh!]).toMatchObject({
      label: "New Chat",
      projectPath: "/new/project",
      providerResumeId: null,
    });
  });

  it("names the chat's own project in its header while the top selection switches away and back", async () => {
    const projectLookup = vi.spyOn(commands, "getCurrentProjectPath");
    projectLookup.mockResolvedValue({ status: "ok", data: "/work/beta" });
    const chat = useChatStore
      .getState()
      .openSession("Alpha chat", "/work/alpha");
    useChatStore.getState().focusSession(chat);

    render(<ChatWindowManager />);

    const badge = await screen.findByRole("note", { name: "Project: alpha" });
    expect(useChatStore.getState().sessions).toMatchObject({
      [chat]: { messages: [] },
    });

    for (const selected of ["/work/alpha", "/work/beta"]) {
      const lookups = projectLookup.mock.calls.length;
      projectLookup.mockResolvedValue({ status: "ok", data: selected });

      act(() => {
        useProjectScopeStore.getState().bumpGeneration(true);
      });

      await waitFor(() => {
        expect(projectLookup.mock.calls.length).toBeGreaterThan(lookups);
      });
      expect(screen.getByRole("note", { name: "Project: alpha" })).toBe(badge);
    }
  });

  it("starts a new project chat from each visible project group and focuses it", async () => {
    vi.mocked(commands.getCurrentProjectPath).mockResolvedValue({
      status: "ok",
      data: "/new/project",
    });
    const user = userEvent.setup();
    const oldProject = useChatStore
      .getState()
      .openSession("Old Project Chat", "/old/project");
    useChatStore.getState().addMessage(oldProject, {
      kind: "user",
      text: "Keep old project chat",
      timestamp: "2026-01-01T00:00:00Z",
    });
    const newProject = useChatStore
      .getState()
      .openSession("New Project Chat", "/new/project");
    useChatStore.getState().addMessage(newProject, {
      kind: "user",
      text: "Keep new project chat",
      timestamp: "2026-01-02T00:00:00Z",
    });

    render(<ChatWindowManager />);
    await user.click(expandWorkspaceButton());

    const miniPanel = within(screen.getByTestId("local-chat-mini-panel"));
    await waitFor(() => {
      expect(
        miniPanel.getByRole("button", {
          name: "Start new chat in old-project",
        })
      ).toBeEnabled();
    });

    await user.click(
      miniPanel.getByRole("button", {
        name: "Start new chat in old-project",
      })
    );
    await waitFor(() => {
      const active = useChatStore.getState().activeSessionId;
      expect(active).not.toBe(oldProject);
      expect(useChatStore.getState().sessions[active!]).toMatchObject({
        label: "New Chat",
        projectPath: "/old/project",
        messages: [],
      });
    });

    await user.click(
      miniPanel.getByRole("button", {
        name: "Start new chat in new-project",
      })
    );
    await waitFor(() => {
      const active = useChatStore.getState().activeSessionId;
      expect(useChatStore.getState().sessions[active!]).toMatchObject({
        label: "New Chat",
        projectPath: "/new/project",
        messages: [],
      });
    });

    expect(useChatStore.getState().sessions[oldProject].messages).toHaveLength(
      1
    );
    expect(useChatStore.getState().sessions[newProject].messages).toHaveLength(
      1
    );
    expect(useChatStore.getState().panelOpen).toBe(true);
  });

  it("groups local chat history by project with the current project first and fallback last", async () => {
    vi.mocked(commands.getCurrentProjectPath).mockResolvedValue({
      status: "ok",
      data: "/new/project",
    });
    const user = userEvent.setup();
    const stale = useChatStore
      .getState()
      .openSession("Old Project Chat", "/old/project");
    useChatStore.getState().addMessage(stale, {
      kind: "user",
      text: "old project question",
      timestamp: "2026-01-01T23:59:59Z",
    });
    useChatStore.getState().addMessage(stale, {
      kind: "assistant",
      text: "old project answer",
      timestamp: "2026-01-01T00:00:00Z",
    });
    const current = useChatStore
      .getState()
      .openSession("Current Project Chat", "/new/project");
    useChatStore.getState().addMessage(current, {
      kind: "user",
      text: "new project answer",
      timestamp: "2026-01-02T00:00:00Z",
    });
    const currentOlder = useChatStore
      .getState()
      .startFreshSession("Older Current Project Chat", "/new/project");
    useChatStore.getState().addMessage(currentOlder, {
      kind: "user",
      text: "older current project answer",
      timestamp: "2026-01-01T12:00:00Z",
    });
    const noProject = useChatStore
      .getState()
      .startFreshSession("No Project Chat", null);
    useChatStore.getState().addMessage(noProject, {
      kind: "user",
      text: "no-project answer",
      timestamp: "2026-01-03T00:00:00Z",
    });
    useChatStore.getState().focusSession(stale);

    render(<ChatWindowManager />);
    await waitFor(() => {
      expect(commands.getCurrentProjectPath).toHaveBeenCalled();
    });

    await user.click(expandWorkspaceButton());
    const miniPanel = within(screen.getByTestId("local-chat-mini-panel"));
    await waitFor(() => {
      expect(
        miniPanel.getByRole("button", { name: "old-project" })
      ).toHaveAttribute("aria-pressed", "true");
    });

    const projects = within(
      screen.getByTestId("local-chat-project-scroll-region")
    );

    expect(miniPanel.getByText("Old Project Chat")).toBeInTheDocument();
    expect(miniPanel.queryByText("No Project Chat")).not.toBeInTheDocument();

    fireEvent.click(projects.getByRole("button", { name: "new-project" }));

    const currentGroup = within(
      miniPanel.getByRole("region", { name: "new-project chats" })
    );
    expect(
      currentGroup
        .getAllByRole("button", { name: /^Load local chat/ })
        .map((button) => button.getAttribute("aria-label"))
    ).toEqual([
      "Load local chat Current Project Chat into active pane",
      "Load local chat Older Current Project Chat into active pane",
    ]);
    expect(useChatStore.getState().activeSessionId).toBe(stale);

    fireEvent.click(projects.getByRole("button", { name: "Unknown project" }));

    expect(miniPanel.getByText("No Project Chat")).toBeInTheDocument();
  });

  it("keeps long multi-project history scrollable through full-list, search, focus, agent, and deletion flows", async () => {
    vi.stubGlobal("innerWidth", 1200);
    const user = userEvent.setup();
    const active = createSession({
      id: "overflow-active",
      label: "Overflow active",
      title: "Overflow active",
      projectPath: "/test/project",
      messages: [
        {
          kind: "user",
          text: "Review the long history",
          timestamp: "2026-02-01T00:00:00Z",
        },
        {
          kind: "tool_call",
          toolName: "Agent",
          toolId: "nested-agent",
          input: JSON.stringify({
            description: "Review the long history",
            receiver_agents: [
              {
                thread_id: "nested-history-thread",
                agent_nickname: "Nested history reviewer",
                agent_role: "reviewer",
              },
            ],
          }),
          timestamp: "2026-02-01T00:00:00Z",
        },
        {
          kind: "assistant",
          text: "nested reviewer started",
          timestamp: "2026-02-01T00:00:01Z",
          parentToolUseId: "nested-agent",
        },
      ],
    });
    persistLocalChatSession(active);
    Array.from({ length: 15 }, (_, index) =>
      createPersistedHistorySession(
        `current-overflow-${index + 1}`,
        `Current session ${index + 1}`,
        "/test/project",
        `2026-01-${String(20 - index).padStart(2, "0")}T00:00:00Z`
      )
    );
    Array.from({ length: 4 }, (_, index) =>
      createPersistedHistorySession(
        `old-overflow-${index + 1}`,
        index === 3 ? "Older needle session" : `Older session ${index + 1}`,
        "/old/project",
        `2025-12-${String(20 - index).padStart(2, "0")}T00:00:00Z`
      )
    );

    seedChats({
      sessions: { [active.id]: active },
      activeSessionId: active.id,
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    await user.click(expandWorkspaceButton());

    const panel = screen.getByTestId("chat-window-manager");
    const miniPanel = within(screen.getByTestId("local-chat-mini-panel"));

    await screen.findByRole("button", { name: "old-project" });

    const currentGroup = within(
      miniPanel.getByRole("region", { name: "test-project chats" })
    );
    const scrollRegion = screen.getByTestId("local-chat-history-scroll-region");
    expect(
      currentGroup.getAllByRole("button", { name: /^Load local chat/ })
    ).toHaveLength(16);
    expect(panel).toHaveClass("hc-panel");
    expect(screen.getByTestId("local-chat-history-drawer")).toHaveClass(
      "hc-mini-history-body"
    );
    expect(scrollRegion).toHaveClass("hc-mini-history-list");
    expect(screen.getByTestId("chat-pane")).toHaveClass("hc-chat-pane");

    await waitFor(() => {
      expect(
        currentGroup.getByRole("button", {
          name: "Load local chat Current session 1 into active pane",
        })
      ).toBeInTheDocument();
    });
    const expandedRows = currentGroup.getAllByRole("button", {
      name: /^Load local chat/,
    });
    expect(
      expandedRows.map((button) => button.getAttribute("aria-label"))
    ).toEqual(
      expect.arrayContaining([
        "Load local chat Current session 1 into active pane",
        "Load local chat Current session 15 into active pane",
        "Load local chat Overflow active into active pane",
      ])
    );
    expectChatWidth(1146);

    await user.click(
      miniPanel.getByRole("button", { name: "Subagents for Overflow active" })
    );

    const nestedAgent = miniPanel.getByRole("button", {
      name: "Open spawned agent Nested history reviewer from Overflow active",
    });
    await user.click(nestedAgent);
    await waitFor(() => {
      expect(useChatStore.getState().activeSessionId).not.toBe(active.id);
    });

    const search = screen.getByRole("searchbox", {
      name: "Search local chats",
    });

    await user.click(miniPanel.getByRole("button", { name: "old-project" }));
    await user.type(search, "needle");
    await waitFor(() => {
      expect(
        miniPanel.getByRole("button", {
          name: "Load local chat Older needle session into active pane",
        })
      ).toBeInTheDocument();
    });
    expect(
      miniPanel.queryByRole("button", {
        name: "Load local chat Current session 1 into active pane",
      })
    ).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear search" }));
    expect(
      currentGroup.queryByRole("button", {
        name: "Load local chat Current session 1 into active pane",
      })
    ).not.toBeInTheDocument();

    await user.click(miniPanel.getByRole("button", { name: "test-project" }));
    fireEvent.keyDown(screen.getByTestId("local-chat-mini-panel"), {
      key: "Home",
    });
    const rows = currentGroup.getAllByRole("button", {
      name: /^Load local chat/,
    });
    expect(rows.length).toBeGreaterThan(0);
    const homeFocused = document.activeElement as HTMLElement | null;
    expect(homeFocused).toHaveClass("hc-mini-history-open");
    fireEvent.keyDown(homeFocused!, { key: "End" });
    const endFocused = document.activeElement as HTMLElement | null;
    expect(endFocused).toHaveClass("hc-mini-history-open");

    await user.click(
      currentGroup.getByRole("button", {
        name: "Delete local chat Current session 9",
      })
    );
    await waitFor(() => {
      expect(
        currentGroup.queryByRole("button", {
          name: "Load local chat Current session 9 into active pane",
        })
      ).not.toBeInTheDocument();
    });
  });

  it("keeps the sidebar bounds and pane minimum width through new tabs and viewport changes", async () => {
    vi.stubGlobal("innerWidth", 1072);
    localStorage.setItem(HISTORY_WIDTH_STORAGE_KEY, "400");
    const user = userEvent.setup();
    const first = useChatStore
      .getState()
      .openSession("Task One", "/test/project");
    useChatStore.getState().addMessage(first, {
      kind: "user",
      text: "Task One question",
      timestamp: "2026-01-01T00:00:00Z",
    });

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    const history = screen.getByTestId("local-chat-mini-panel");
    expect(history).toHaveAttribute("data-sidebar-width", "400");
    expect(history).toHaveClass("hc-mini-history");
    expect(history).toHaveStyle({ width: "400px" });

    await user.click(screen.getByTestId("chat-tabs-new"));
    await waitFor(() => {
      expect(screen.getAllByRole("tab")).toHaveLength(2);
    });
    expect(screen.getAllByTestId("chat-pane")).toHaveLength(1);
    expect(history).toHaveAttribute("data-sidebar-width", "400");
    expect(screen.getByTestId("chat-history-resize-handle")).toHaveClass(
      "hc-history-resize-handle"
    );
    expect(screen.getByTestId("local-chat-history-scroll-region")).toHaveClass(
      "hc-mini-history-list"
    );
    const panes = screen.getAllByTestId("chat-pane");

    for (const pane of panes) {
      expect(pane).toHaveClass("hc-chat-pane");
    }

    const paneContainer = panes[0].parentElement?.parentElement;
    expect(paneContainer).toHaveClass("hc-chat-panes");

    vi.stubGlobal("innerWidth", 900);
    fireEvent.resize(window);
    expectChatWidth(846);
    // The chat keeps its 360px minimum beside the sidebar.
    expect(screen.getAllByTestId("chat-pane")).toHaveLength(1);
    expect(useChatStore.getState().paneLayout.order).toHaveLength(2);
    expect(history).toHaveAttribute("data-sidebar-width", "400");
    expect(useChatStore.getState().paneLayout.order[0].sessionId).toBe(first);
  });

  it("searches older sessions beyond the seven-row cap and keeps selection and deletion in sync", async () => {
    const user = userEvent.setup();

    const active = createSession({
      id: "current-active",
      label: "Current active",
      title: "Current active",
      projectPath: "/test/project",
      messages: [
        {
          kind: "user",
          text: "Inspect current project",
          timestamp: "2026-01-10T00:00:00Z",
        },
        {
          kind: "tool_call",
          toolName: "Agent",
          toolId: "agent-1",
          input: JSON.stringify({
            description: "Inspect current project",
            receiver_agents: [
              {
                thread_id: "agent-thread-1",
                agent_nickname: "Nested reviewer",
                agent_role: "reviewer",
              },
            ],
          }),
          timestamp: "2026-01-10T00:00:00Z",
        },
        {
          kind: "assistant",
          text: "nested reviewer started",
          timestamp: "2026-01-10T00:00:01Z",
          parentToolUseId: "agent-1",
        },
      ],
    });
    persistLocalChatSession(active);
    const currentRecent = Array.from({ length: 6 }, (_, index) =>
      createPersistedHistorySession(
        `current-recent-${index + 2}`,
        `Current recent ${index + 2}`,
        "/test/project",
        `2026-01-${String(9 - index).padStart(2, "0")}T00:00:00Z`
      )
    );
    const older = createPersistedHistorySession(
      "current-older-match",
      "Older needle session",
      "/test/project",
      "2026-01-01T00:00:00Z"
    );
    createPersistedHistorySession(
      "nested-hidden",
      "Nested hidden thread",
      "/test/project",
      "2026-01-11T00:00:00Z",
      { providerResumeId: "agent-thread-1" }
    );
    createPersistedHistorySession(
      "other-project",
      "Other project chat",
      "/old/project",
      "2026-01-03T00:00:00Z"
    );
    createPersistedHistorySession(
      "fallback-project",
      "Fallback project chat",
      null,
      "2026-01-02T00:00:00Z"
    );

    seedChats({
      sessions: {
        [active.id]: active,
        [currentRecent[0].id]: currentRecent[0],
      },
      activeSessionId: active.id,
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    await user.click(expandWorkspaceButton());
    const miniPanel = within(screen.getByTestId("local-chat-mini-panel"));

    await screen.findByRole("button", { name: "old-project" });

    const currentGroup = within(
      miniPanel.getByRole("region", { name: "test-project chats" })
    );
    expect(
      currentGroup.getAllByRole("button", { name: /^Load local chat/ })
    ).toHaveLength(8);
    expect(
      currentGroup.queryByRole("button", {
        name: "Load local chat Nested hidden thread into active pane",
      })
    ).not.toBeInTheDocument();
    const search = miniPanel.getByRole("searchbox", {
      name: "Search local chats",
    });
    await user.type(search, "needle");
    await waitFor(() => {
      expect(
        currentGroup.getByRole("button", {
          name: "Load local chat Older needle session into active pane",
        })
      ).toBeInTheDocument();
    });
    expect(
      currentGroup.getAllByRole("button", { name: /^Load local chat/ })
    ).toHaveLength(1);

    await user.click(
      currentGroup.getByRole("button", {
        name: "Load local chat Older needle session into active pane",
      })
    );
    await waitFor(() => {
      expect(useChatStore.getState().activeSessionId).toBe(older.id);
    });

    await user.click(
      currentGroup.getByRole("button", {
        name: "Delete local chat Older needle session",
      })
    );
    await waitFor(() => {
      expect(loadPersistedLocalChatSession(older.id)).toBeNull();
      expect(
        miniPanel.getByTestId("local-chat-history-no-results")
      ).toHaveTextContent("No local chats match “needle”.");
    });

    await user.click(miniPanel.getByRole("button", { name: "Clear search" }));
    const restoredCurrentGroup = () =>
      within(miniPanel.getByRole("region", { name: "test-project chats" }));
    await waitFor(() => {
      expect(
        restoredCurrentGroup().getAllByRole("button", {
          name: /^Load local chat/,
        })
      ).toHaveLength(7);
      expect(
        restoredCurrentGroup().queryByRole("button", {
          name: "test-project",
        })
      ).not.toBeInTheDocument();
      expect(
        restoredCurrentGroup().queryByRole("button", {
          name: "Load local chat Older needle session into active pane",
        })
      ).not.toBeInTheDocument();
    });
  });

  it("keeps project load failures scoped to current-project chats", async () => {
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    vi.mocked(commands.getCurrentProjectPath).mockResolvedValue({
      status: "ok",
      data: "/new/project",
    });
    vi.mocked(commands.getProjects).mockResolvedValue({
      status: "error",
      error: { SendFailed: "project registry unavailable" },
    } as never);
    const user = userEvent.setup();
    const stale = useChatStore
      .getState()
      .openSession("Old Project Chat", "/old/project");
    useChatStore.getState().addMessage(stale, {
      kind: "assistant",
      text: "old project answer",
      timestamp: "2026-01-01T00:00:00Z",
    });
    const current = useChatStore
      .getState()
      .openSession("Current Project Chat", "/new/project");
    useChatStore.getState().addMessage(current, {
      kind: "user",
      text: "new project answer",
      timestamp: "2026-01-02T00:00:00Z",
    });
    useChatStore.getState().focusSession(stale);

    try {
      render(<ChatWindowManager />);
      await waitFor(() => {
        expect(commands.getProjects).toHaveBeenCalled();
      });

      await user.click(expandWorkspaceButton());
      const miniPanel = within(screen.getByTestId("local-chat-mini-panel"));

      expect(
        await miniPanel.findByText(
          "Could not load saved projects. Showing current project chats only."
        )
      ).toBeInTheDocument();
      expect(miniPanel.getByText("Current Project Chat")).toBeInTheDocument();
      expect(miniPanel.queryByText("Old Project Chat")).not.toBeInTheDocument();
    } finally {
      warnSpy.mockRestore();
    }
  });

  it("shows a mini thread selector while maximized and keeps the main chat visible", async () => {
    vi.stubGlobal("innerWidth", 1200);
    const first = createSession({
      id: "task-one",
      label: "Task One",
      projectPath: "/test/project",
      messages: [
        {
          kind: "user",
          text: "first saved question",
          timestamp: "2026-01-01T00:00:00Z",
        },
      ],
    });
    const second = createSession({
      id: "task-two",
      label: "Task Two",
      projectPath: "/test/project",
      messages: [
        {
          kind: "user",
          text: "second saved question",
          timestamp: "2026-01-02T00:00:00Z",
        },
        {
          kind: "assistant",
          text: "second saved answer",
          timestamp: "2026-01-02T00:00:00Z",
        },
      ],
    });
    persistLocalChatSession(first);
    persistLocalChatSession(second);
    useChatStore.setState({
      sessions: { [first.id]: first, [second.id]: second },
      activeSessionId: first.id,
      paneLayout: {
        ...EMPTY_WORKSPACE,
        order: [{ id: "pane-one", sessionId: first.id }],
        activeId: "pane-one",
      },
      panelOpen: true,
    });

    render(<ChatWindowManager />);

    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    expect(screen.getByTestId("local-chat-mini-panel")).toBeInTheDocument();
    expect(
      screen.getByLabelText("Load local chat Task One into active pane")
    ).toBeInTheDocument();
    await waitFor(() => {
      expect(screen.getByText("first saved question")).toBeInTheDocument();
    });
    expect(screen.getByText("Task Two")).toBeInTheDocument();

    fireEvent.click(
      screen.getByLabelText("Load local chat Task Two into active pane")
    );

    await waitFor(() => {
      expect(useChatStore.getState().activeSessionId).toBe(second.id);
    });
    expect(screen.getByText("second saved answer")).toBeInTheDocument();
    expect(screen.getByTestId("local-chat-mini-panel")).toBeInTheDocument();
  });

  it("opens a fresh chat as a tab after the active one", async () => {
    vi.stubGlobal("innerWidth", 1200);
    const user = userEvent.setup();
    const first = useChatStore
      .getState()
      .openSession("Task One", "/test/project");

    render(
      <>
        <button type="button">Outside chat</button>
        <ChatWindowManager />
      </>
    );
    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    await user.click(screen.getByTestId("chat-tabs-new"));

    await waitFor(() => {
      expect(screen.getAllByRole("tab")).toHaveLength(2);
    });
    expect(screen.getAllByRole("tab")[1]).toHaveAttribute(
      "aria-selected",
      "true"
    );
    const activePane = screen.getByTestId("chat-pane");
    await waitFor(() =>
      expect(
        within(activePane).getByTestId("local-chat-composer")
      ).toHaveFocus()
    );
    const state = useChatStore.getState();
    const paneSessionIds = state.paneLayout.order.map(
      (pane) => pane.sessionId!
    );
    expect(paneSessionIds).toHaveLength(2);
    expect(new Set(paneSessionIds).size).toBe(2);
    expect(paneSessionIds[0]).toBe(first);
    expect(state.sessions[paneSessionIds[1]]).toMatchObject({
      label: "New Chat",
      projectPath: "/test/project",
      backendSessionId: null,
      hasUserMessage: false,
    });
    expect(
      screen.getAllByText(
        "Create, edit, and delete tasks, steps, and workflows"
      )
    ).toHaveLength(1);

    const outside = screen.getByRole("button", { name: "Outside chat" });
    await user.click(outside);
    act(() => {
      useChatStore.getState().addMessage(first, {
        kind: "assistant",
        text: "Hidden tab update",
        timestamp: "2026-01-01T00:00:00Z",
      });
    });
    expect(outside).toHaveFocus();
  });

  it("opens a new tab with Cmd+Option+Backslash", async () => {
    vi.stubGlobal("innerWidth", 1200);
    useChatStore.getState().openSession("Task One", "/test/project");

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    fireEvent.keyDown(window, { key: "\\", metaKey: true, altKey: true });

    await waitFor(() => {
      expect(useChatStore.getState().paneLayout.order).toHaveLength(2);
    });
    expect(screen.getAllByRole("tab")).toHaveLength(2);
    expect(screen.getAllByTestId("chat-pane")).toHaveLength(1);
  });

  it("opens several fresh chats as distinct tabs", async () => {
    vi.stubGlobal("innerWidth", 1800);
    const user = userEvent.setup();
    const first = useChatStore
      .getState()
      .openSession("Task One", "/test/project");

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    for (let targetCount = 2; targetCount <= 3; targetCount += 1) {
      await user.click(screen.getByTestId("chat-tabs-new"));
      await waitFor(() => {
        expect(screen.getAllByRole("tab")).toHaveLength(targetCount);
      });
      expect(screen.getAllByTestId("chat-pane")).toHaveLength(1);
    }

    const paneSessionIds = useChatStore
      .getState()
      .paneLayout.order.map((pane) => pane.sessionId);
    expect(paneSessionIds).toHaveLength(3);
    expect(new Set(paneSessionIds).size).toBe(3);
    expect(paneSessionIds[0]).toBe(first);
  });

  it("keeps each tab's input and backend sends independent", async () => {
    vi.stubGlobal("innerWidth", 1200);
    const user = userEvent.setup();
    const left = createSession({
      id: "left",
      label: "Left Chat",
      backendSessionId: "backend-left",
      lifecycle: "idle",
    });
    const right = createSession({
      id: "right",
      label: "Right Chat",
      backendSessionId: "backend-right",
      lifecycle: "idle",
    });
    useChatStore.setState({
      sessions: { left, right },
      activeSessionId: "left",
      paneLayout: {
        ...EMPTY_WORKSPACE,
        order: [
          { id: "pane-left", sessionId: "left" },
          { id: "pane-right", sessionId: "right" },
        ],
        activeId: "pane-left",
      },
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    const composer = () => screen.getByTestId("local-chat-composer");
    const nextTab = () =>
      act(() => {
        fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
      });
    await user.type(composer(), "left message");
    nextTab();
    await user.type(composer(), "right message");

    // Each tab keeps its own draft across switches.
    nextTab();
    expect(composer()).toHaveValue("left message");
    await user.click(composer());
    await user.keyboard("{Enter}");
    nextTab();
    expect(composer()).toHaveValue("right message");
    await user.click(composer());
    await user.keyboard("{Enter}");

    await waitFor(() => {
      expect(commands.sendLocalChatMessage).toHaveBeenCalledWith(
        "backend-left",
        "left message",
        DEFAULT_TURN_SETTINGS
      );
      expect(commands.sendLocalChatMessage).toHaveBeenCalledWith(
        "backend-right",
        "right message",
        DEFAULT_TURN_SETTINGS
      );
    });
    expect(useChatStore.getState().sessions.left.messages).toEqual([
      expect.objectContaining({ kind: "user", text: "left message" }),
    ]);
    expect(useChatStore.getState().sessions.right.messages).toEqual([
      expect.objectContaining({ kind: "user", text: "right message" }),
    ]);
  });

  it("shows the context ring only for the tab that has usage", () => {
    vi.stubGlobal("innerWidth", 1200);
    const left = createSession({
      id: "left",
      label: "Left Chat",
      backendSessionId: "backend-left",
      model: "claude-haiku",
      tokenUsage: { used: 28_000, max: 200_000 },
    });
    const right = createSession({
      id: "right",
      label: "Right Chat",
      backendSessionId: null,
    });
    useChatStore.setState({
      sessions: { left, right },
      activeSessionId: "left",
      paneLayout: {
        ...EMPTY_WORKSPACE,
        order: [
          { id: "pane-left", sessionId: "left" },
          { id: "pane-right", sessionId: "right" },
        ],
        activeId: "pane-left",
      },
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    const ring = () =>
      within(screen.getByTestId("chat-pane")).queryByTestId(
        "chat-context-ring"
      );
    expect(ring()).toHaveAccessibleName(/^Context 14%/);
    act(() => {
      fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
    });
    expect(ring()).not.toBeInTheDocument();
  });

  it("renders simultaneous streaming content in the correct tabs", () => {
    vi.stubGlobal("innerWidth", 1200);
    const left = createSession({
      id: "left",
      label: "Left Chat",
      backendSessionId: "backend-left",
      lifecycle: "streaming",
      messages: [
        {
          kind: "user",
          text: "left prompt",
          timestamp: "2026-01-01T00:00:00Z",
        },
      ],
      streamingAssistant: {
        text: "left streaming answer",
        timestamp: "2026-01-01T00:00:01Z",
      },
    });
    const right = createSession({
      id: "right",
      label: "Right Chat",
      backendSessionId: "backend-right",
      lifecycle: "streaming",
      messages: [
        {
          kind: "user",
          text: "right prompt",
          timestamp: "2026-01-01T00:00:00Z",
        },
      ],
      streamingAssistant: {
        text: "right streaming answer",
        timestamp: "2026-01-01T00:00:01Z",
      },
    });
    useChatStore.setState({
      sessions: { left, right },
      activeSessionId: "left",
      paneLayout: {
        ...EMPTY_WORKSPACE,
        order: [
          { id: "pane-left", sessionId: "left" },
          { id: "pane-right", sessionId: "right" },
        ],
        activeId: "pane-left",
      },
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    const pane = () => screen.getByTestId("chat-pane");
    expect(within(pane()).getByText("left streaming answer")).toBeVisible();
    expect(
      within(pane()).queryByText("right streaming answer")
    ).not.toBeInTheDocument();
    act(() => {
      fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
    });
    expect(within(pane()).getByText("right streaming answer")).toBeVisible();
    expect(
      within(pane()).queryByText("left streaming answer")
    ).not.toBeInTheDocument();
  });

  it("isolates text deltas to the tab that owns the session", async () => {
    vi.stubGlobal("innerWidth", 1200);
    const longHistory = (label: string) =>
      Array.from({ length: 40 }, (_, index) => ({
        kind: index % 2 === 0 ? ("user" as const) : ("assistant" as const),
        text: `${label} history ${index}`,
        timestamp: `2026-01-01T00:00:${String(index).padStart(2, "0")}Z`,
      }));
    const left = createSession({
      id: "left",
      label: "Left Chat",
      messages: longHistory("left"),
    });
    const right = createSession({
      id: "right",
      label: "Right Chat",
      messages: longHistory("right"),
    });
    useChatStore.setState({
      sessions: { left, right },
      activeSessionId: "left",
      paneLayout: {
        ...EMPTY_WORKSPACE,
        order: [
          { id: "pane-left", sessionId: "left" },
          { id: "pane-right", sessionId: "right" },
        ],
        activeId: "pane-left",
      },
      panelOpen: true,
    });

    const renders = new Map<string, number>();
    const observe = (paneId: string, part: "transcript" | "composer") => {
      const key = `${paneId}:${part}`;
      renders.set(key, (renders.get(key) ?? 0) + 1);
    };
    render(<ChatWindowManager renderObserver={observe} />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    await waitFor(() => {
      expect(commands.getSupportedLocalChatHarnesses).toHaveBeenCalled();
    });
    await act(async () => {
      await Promise.resolve();
    });
    const baseline = new Map(renders);
    const rightReference = useChatStore.getState().sessions.right;

    for (let index = 0; index < 3; index += 1) {
      act(() => {
        useChatStore
          .getState()
          .updateLastAssistantMessage("left", `left delta ${index}`);
      });
    }

    expect(
      within(screen.getByTestId("chat-pane")).getByText(/left delta 2/)
    ).toBeVisible();
    expect(renders.get("pane-left:transcript")).toBeGreaterThan(
      baseline.get("pane-left:transcript") ?? 0
    );
    expect(renders.get("pane-right:transcript") ?? 0).toBe(
      baseline.get("pane-right:transcript") ?? 0
    );
    expect(renders.get("pane-right:composer") ?? 0).toBe(
      baseline.get("pane-right:composer") ?? 0
    );
    expect(useChatStore.getState().sessions.right).toBe(rightReference);

    // The hidden tab's deltas re-render nothing that is shown.
    const leftReference = useChatStore.getState().sessions.left;
    const leftTranscriptBefore = renders.get("pane-left:transcript") ?? 0;
    for (let index = 0; index < 3; index += 1) {
      act(() => {
        useChatStore
          .getState()
          .updateLastAssistantMessage("right", `right delta ${index}`);
      });
    }
    expect(renders.get("pane-left:transcript")).toBe(leftTranscriptBefore);
    expect(useChatStore.getState().sessions.left).toBe(leftReference);
    act(() => {
      fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
    });
    expect(
      within(screen.getByTestId("chat-pane")).getByText(/right delta 2/)
    ).toBeVisible();
  });

  it("scopes drafts to the session when a tab is retargeted", async () => {
    vi.stubGlobal("innerWidth", 1200);
    const user = userEvent.setup();
    const left = createSession({ id: "draft-left", label: "Draft Left" });
    const right = createSession({ id: "draft-right", label: "Draft Right" });
    const replacement = createSession({
      id: "draft-replacement",
      label: "Replacement",
    });
    useChatStore.setState({
      sessions: {
        [left.id]: left,
        [right.id]: right,
        [replacement.id]: replacement,
      },
      activeSessionId: left.id,
      paneLayout: {
        ...EMPTY_WORKSPACE,
        order: [
          { id: "draft-pane-left", sessionId: left.id },
          { id: "draft-pane-right", sessionId: right.id },
        ],
        activeId: "draft-pane-left",
      },
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    const composer = () => screen.getByTestId("local-chat-composer");
    const nextTab = () =>
      act(() => {
        fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
      });
    await user.type(composer(), "left draft");
    nextTab();
    await user.type(composer(), "right draft");
    nextTab();
    expect(composer()).toHaveValue("left draft");

    act(() => {
      expect(
        useChatStore
          .getState()
          .bindPaneToSession("draft-pane-left", replacement.id)
      ).toBe(true);
    });

    await waitFor(() => {
      expect(composer()).toHaveValue("");
    });
    nextTab();
    expect(composer()).toHaveValue("right draft");
    expect(useChatStore.getState().paneLayout.order[1].sessionId).toBe(
      right.id
    );
  });

  it("routes mini selector choices to the selected pane without duplicating visible sessions", async () => {
    vi.stubGlobal("innerWidth", 1200);
    const user = userEvent.setup();
    const first = useChatStore
      .getState()
      .openSession("Task One", "/test/project");
    const second = useChatStore
      .getState()
      .startFreshSessionInNewTab("Task Two", "/test/project");
    useChatStore.getState().addMessage(second, {
      kind: "user",
      text: "Task Two question",
      timestamp: "2026-01-02T00:00:00Z",
    });
    const third = "third";
    persistLocalChatSession(
      createSession({
        id: third,
        label: "Task Three",
        projectPath: "/test/project",
        messages: [
          {
            kind: "user",
            text: "third saved question",
            timestamp: "2026-01-03T00:00:00Z",
          },
          {
            kind: "assistant",
            text: "third saved answer",
            timestamp: "2026-01-03T00:00:00Z",
          },
        ],
      })
    );
    useChatStore
      .getState()
      .focusPane(useChatStore.getState().paneLayout.order[0].id);

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    const firstPane = screen.getAllByTestId("chat-pane")[0];
    await user.click(firstPane);
    await user.click(
      await screen.findByLabelText(
        "Load local chat Task Three into active pane"
      )
    );

    let paneSessionIds = useChatStore
      .getState()
      .paneLayout.order.map((pane) => pane.sessionId);
    expect(paneSessionIds).toEqual([third, second]);
    expect(useChatStore.getState().activeSessionId).toBe(third);

    await user.click(screen.getAllByTestId("chat-pane")[0]);
    await user.click(
      screen.getByLabelText("Load local chat Task Two into active pane")
    );

    paneSessionIds = useChatStore
      .getState()
      .paneLayout.order.map((pane) => pane.sessionId);
    expect(paneSessionIds).toEqual([third, second]);
    expect(useChatStore.getState().activeSessionId).toBe(second);
    expect(useChatStore.getState().paneLayout.order[0].sessionId).not.toBe(
      second
    );
    expect(useChatStore.getState().sessions[first]).toBeDefined();
  });

  it("loads mini selector choices into the pane selected by keyboard shortcut", async () => {
    vi.stubGlobal("innerWidth", 1200);
    const first = useChatStore
      .getState()
      .openSession("Task One", "/test/project");
    const second = useChatStore
      .getState()
      .startFreshSessionInNewTab("Task Two", "/test/project");
    const third = "third";
    persistLocalChatSession(
      createSession({
        id: third,
        label: "Task Three",
        projectPath: "/test/project",
        messages: [
          {
            kind: "assistant",
            text: "third saved answer",
            timestamp: "2026-01-03T00:00:00Z",
          },
        ],
      })
    );

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    await screen.findByTestId("local-chat-mini-panel");
    fireEvent.keyDown(window, { key: "2", metaKey: true, altKey: true });
    await waitFor(() => {
      expect(useChatStore.getState().activeSessionId).toBe(second);
    });

    await userEvent
      .setup()
      .click(
        await screen.findByLabelText(
          "Load local chat Task Three into active pane"
        )
      );

    expect(
      useChatStore.getState().paneLayout.order.map((pane) => pane.sessionId)
    ).toEqual([first, third]);
    expect(useChatStore.getState().activeSessionId).toBe(third);
    expect(useChatStore.getState().sessions[second]).toBeDefined();
  });

  it("loads mini selector choices into the active pane with arrow keys and Enter", async () => {
    vi.stubGlobal("innerWidth", 1200);
    const first = useChatStore
      .getState()
      .openSession("Task One", "/test/project");
    const second = useChatStore
      .getState()
      .startFreshSessionInNewTab("Task Two", "/test/project");
    const third = "third";
    persistLocalChatSession(
      createSession({
        id: third,
        label: "Task Three",
        projectPath: "/test/project",
        messages: [
          {
            kind: "assistant",
            text: "third saved answer",
            timestamp: "2026-01-03T00:00:00Z",
          },
        ],
      })
    );

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    const miniPanel = await screen.findByTestId("local-chat-mini-panel");
    fireEvent.keyDown(window, {
      key: "™",
      code: "Digit2",
      metaKey: true,
      altKey: true,
    });
    await waitFor(() => {
      expect(useChatStore.getState().activeSessionId).toBe(second);
    });
    fireEvent.keyDown(window, {
      key: "Ó",
      code: "KeyH",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });
    await waitFor(() => {
      expect(miniPanel).toHaveFocus();
    });

    const historyButtons = screen.getAllByRole("button", {
      name: /^Load local chat/,
    });
    const targetIndex = historyButtons.findIndex(
      (button) =>
        button.getAttribute("aria-label") ===
        "Load local chat Task Three into active pane"
    );
    expect(targetIndex).toBeGreaterThanOrEqual(0);

    fireEvent.keyDown(miniPanel, { key: "Home" });
    expect(historyButtons[0]).toHaveFocus();
    for (let index = 0; index < targetIndex; index += 1) {
      fireEvent.keyDown(document.activeElement ?? miniPanel, {
        key: "ArrowDown",
      });
    }
    expect(historyButtons[targetIndex]).toHaveFocus();

    fireEvent.keyDown(historyButtons[targetIndex], { key: "Enter" });

    expect(
      useChatStore.getState().paneLayout.order.map((pane) => pane.sessionId)
    ).toEqual([first, third]);
    expect(useChatStore.getState().activeSessionId).toBe(third);
    expect(useChatStore.getState().sessions[second]).toBeDefined();
  });

  it("removes persisted-only history rows immediately when deleted", async () => {
    const user = userEvent.setup();
    useChatStore.getState().openSession("Active Task", "/test/project");
    persistLocalChatSession(
      createSession({
        id: "history-only",
        label: "History Only",
        projectPath: "/test/project",
        messages: [
          {
            kind: "user",
            text: "delete me",
            timestamp: "2026-01-04T00:00:00Z",
          },
        ],
        createdAt: "2026-01-04T00:00:00Z",
        updatedAt: "2026-01-04T00:00:00Z",
      })
    );

    render(<ChatWindowManager />);
    await user.click(expandWorkspaceButton());

    await user.click(
      await screen.findByLabelText("Delete local chat History Only")
    );

    await waitFor(() => {
      expect(loadPersistedLocalChatSession("history-only")).toBeNull();
    });
    await waitFor(() => {
      expect(
        screen.queryByLabelText("Load local chat History Only into active pane")
      ).not.toBeInTheDocument();
    });
    expect(loadPersistedLocalChatSession("history-only")).toBeNull();
  });

  it("releases the closed Claude tab while keeping both conversations", async () => {
    vi.stubGlobal("innerWidth", 1200);
    const user = userEvent.setup();
    const first = useChatStore
      .getState()
      .openSession("Task One", "/test/project");
    const second = useChatStore
      .getState()
      .startFreshSessionInNewTab("Task Two", "/test/project");
    const store = useChatStore.getState();
    store.setSessionHarness(second, "claude");
    store.setBackendSessionId(first, "first-backend");
    store.setBackendSessionId(second, "second-backend");
    store.setProviderResumeId(second, "second-conversation");
    store.addMessage(second, {
      kind: "assistant",
      text: "keep this pane session",
      timestamp: "2026-01-02T00:00:00Z",
    });

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    expect(screen.getAllByRole("tab")).toHaveLength(2);
    await user.click(screen.getByRole("button", { name: "Close Task Two" }));

    expect(screen.getAllByRole("tab")).toHaveLength(1);
    expect(commands.closeLocalChatSession).toHaveBeenCalledExactlyOnceWith(
      "second-backend"
    );
    await waitFor(() =>
      expect(useChatStore.getState().sessions[second].backendSessionId).toBeNull()
    );
    expect(useChatStore.getState().sessions[first].backendSessionId).toBe("first-backend");
    expect(useChatStore.getState().sessions[second]).toMatchObject({
      providerResumeId: "second-conversation",
      messages: [
        expect.objectContaining({
          kind: "assistant",
          text: "keep this pane session",
        }),
      ],
    });
    expect(useChatStore.getState().paneLayout.order).toEqual([
      expect.objectContaining({ sessionId: first }),
    ]);
  });

  it("gives a composer focus request to the shown chat only, and only once", () => {
    vi.stubGlobal("innerWidth", 1800);
    useChatStore.getState().openSession("Task One");
    const second = useChatStore
      .getState()
      .startFreshSessionInNewTab("Task Two");

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    expect(useChatStore.getState().activeSessionId).toBe(second);
    expect(screen.getByTestId("local-chat-composer")).toHaveFocus();

    // Focus elsewhere: store updates and remaining revisions never pull it.
    const search = screen.getByPlaceholderText("Search chats…");
    search.focus();
    act(() => {
      useChatStore.getState().setSessionLifecycle(second, "streaming");
      useChatStore.getState().updateLastAssistantMessage(second, "chunk");
    });
    expect(search).toHaveFocus();
  });

  it("cancels a pending composer focus request when the user picks a pane", () => {
    useChatStore.getState().openSession("Task One");
    useChatStore.getState().setPanelOpen(false);
    act(() => useChatStore.getState().requestComposerFocus());
    const { composerFocusRevision } = useChatStore.getState();
    const paneId = useChatStore.getState().paneLayout.order[0].id;

    useChatStore.getState().focusPane(paneId);

    expect(useChatStore.getState().composerFocusHandledRevision).toBe(
      composerFocusRevision
    );
  });

  it("uses keyboard shortcuts to switch, move and close chats", () => {
    vi.stubGlobal("innerWidth", 1800);
    const first = useChatStore.getState().openSession("Task One");
    const second = useChatStore
      .getState()
      .startFreshSessionInNewTab("Task Two");
    const third = useChatStore
      .getState()
      .startFreshSessionInNewTab("Task Three");

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    fireEvent.keyDown(window, {
      key: "¡",
      code: "Digit1",
      metaKey: true,
      altKey: true,
    });
    expect(useChatStore.getState().activeSessionId).toBe(first);

    fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
    expect(useChatStore.getState().activeSessionId).toBe(second);

    fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
    expect(useChatStore.getState().activeSessionId).toBe(third);

    const sessionOrder = () =>
      useChatStore.getState().paneLayout.order.map((pane) => pane.sessionId);
    fireEvent.keyDown(window, {
      key: "ArrowLeft",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });
    expect(sessionOrder()).toEqual([first, third, second]);
    fireEvent.keyDown(window, {
      key: "ArrowRight",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });
    expect(sessionOrder()).toEqual([first, second, third]);

    fireEvent.keyDown(window, { key: "w", metaKey: true, altKey: true });
    expect(useChatStore.getState().paneLayout.order).toHaveLength(3);

    fireEvent.keyDown(window, { key: "x", metaKey: true, altKey: true });
    expect(useChatStore.getState().paneLayout.order).toHaveLength(3);

    fireEvent.keyDown(window, {
      key: "|",
      code: "Backslash",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });
    expect(
      useChatStore.getState().paneLayout.order.map((pane) => pane.sessionId)
    ).toEqual([first, second]);
    expect(useChatStore.getState().sessions[third]).toBeDefined();

    fireEvent.keyDown(window, {
      key: "™",
      code: "Digit2",
      metaKey: true,
      altKey: true,
    });
    expect(useChatStore.getState().activeSessionId).toBe(second);
    expect(screen.getAllByTestId("chat-pane")).toHaveLength(1);
  });

  it("keeps each chat's side column through tab switches; Cmd+\\ collapsing closes it (db5160ff, 69c30538)", () => {
    vi.stubGlobal("innerWidth", 1800);
    const running = (workId: string) =>
      applyBackgroundUpdate(
        EMPTY_BACKGROUND_WORK,
        {
          eventId: `e-${workId}`,
          workId,
          generation: 0,
          kind: "command",
          providerKind: null,
          status: "running",
          description: `npm run ${workId}`,
          progress: null,
          launchToolId: null,
          startedAt: null,
          finishedAt: null,
          error: null,
          observedAt: "2026-11-13T12:00:00Z",
          turnId: null,
          threadId: null,
        },
        { live: true }
      ).state;
    const first = useChatStore.getState().openSession("Task One");
    const second = useChatStore
      .getState()
      .startFreshSessionInNewTab("Task Two");
    useChatStore.setState((state) => ({
      sessions: {
        ...state.sessions,
        [first]: { ...state.sessions[first], backgroundWork: running("dev") },
        [second]: {
          ...state.sessions[second],
          backgroundWork: running("test"),
        },
      },
    }));
    render(<ChatWindowManager />);
    const sideColumn = () =>
      screen.queryByRole("complementary", { name: "Side column" });
    const selectedTab = () =>
      within(sideColumn()!).getByRole("tab", { selected: true });
    const key = (init: KeyboardEventInit) =>
      fireEvent.keyDown(window, { metaKey: true, shiftKey: true, ...init });

    fireEvent.keyDown(window, {
      key: "¡",
      code: "Digit1",
      metaKey: true,
      altKey: true,
    });
    expect(useChatStore.getState().activeSessionId).toBe(first);

    // ⌘⇧B opens on the first section with content.
    key({ key: "B", code: "KeyB" });
    expect(selectedTab()).toHaveTextContent("Background tasks");
    expect(sideColumn()).toHaveTextContent("npm run dev");
    // ⌃⌘2 shows Discussions; ⌃⌘1 cannot show Changes without a checkout.
    const section = (digit: number) =>
      fireEvent.keyDown(window, {
        key: `${digit}`,
        code: `Digit${digit}`,
        metaKey: true,
        ctrlKey: true,
      });
    section(2);
    expect(selectedTab()).toHaveTextContent("Discussions");
    section(1);
    expect(selectedTab()).toHaveTextContent("Discussions");
    expect(
      within(sideColumn()!).getByRole("tab", { name: "Changes" })
    ).toBeDisabled();

    // ⌘⌥→ moves composer ↔ side column inside the chat, never switching tabs.
    const composer = screen.getByTestId("local-chat-composer");
    act(() => composer.focus());
    fireEvent.keyDown(composer, {
      key: "ArrowRight",
      code: "ArrowRight",
      metaKey: true,
      altKey: true,
    });
    expect(useChatStore.getState().activeSessionId).toBe(first);
    expect(screen.getByRole("region", { name: "Discussions" })).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, {
      key: "ArrowRight",
      code: "ArrowRight",
      metaKey: true,
      altKey: true,
    });
    expect(screen.getByTestId("local-chat-composer")).toHaveFocus();
    expect(useChatStore.getState().activeSessionId).toBe(first);

    // ⌘⇧] is the next chat tab; the other chat has its own, closed, column.
    key({ key: "}", code: "BracketRight" });
    expect(useChatStore.getState().activeSessionId).toBe(second);
    expect(sideColumn()).toBeNull();
    section(3);
    expect(selectedTab()).toHaveTextContent("Background tasks");
    expect(sideColumn()).toHaveTextContent("npm run test");

    // Back on the first chat (⌘⇧[): still open on Discussions.
    key({ key: "{", code: "BracketLeft" });
    expect(useChatStore.getState().activeSessionId).toBe(first);
    expect(selectedTab()).toHaveTextContent("Discussions");

    // The column holds the chat expanded (69c30538): ⌘\\ collapsing the chat
    // closes it, since a compact chat never shows the column.
    expect(useShellStore.getState().chatPanelPresentation).toBe("expanded");
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    expect(useShellStore.getState().chatPanelPresentation).toBe("compact");
    endPanelMotion();
    expect(sideColumn()).toBeNull();

    // Reopens on its last section, expanding the chat again.
    key({ key: "B", code: "KeyB" });
    expect(selectedTab()).toHaveTextContent("Discussions");
    expect(useShellStore.getState().chatPanelPresentation).toBe("expanded");
    key({ key: "B", code: "KeyB" });
    endPanelMotion();
    expect(sideColumn()).toBeNull();
    expect(useShellStore.getState().chatPanelPresentation).toBe("compact");
  });

  it("does not prevent app shortcuts when chat pane shortcuts cannot run", () => {
    useChatStore.getState().openSession("Task One");

    render(<ChatWindowManager />);

    const ctrlTab = new KeyboardEvent("keydown", {
      key: "Tab",
      ctrlKey: true,
      cancelable: true,
      bubbles: true,
    });
    window.dispatchEvent(ctrlTab);
    expect(ctrlTab.defaultPrevented).toBe(false);

    const unshiftedNewChat = new KeyboardEvent("keydown", {
      key: "Dead",
      code: "KeyN",
      metaKey: true,
      altKey: true,
      cancelable: true,
      bubbles: true,
    });
    window.dispatchEvent(unshiftedNewChat);
    expect(unshiftedNewChat.defaultPrevented).toBe(false);
  });

  it("keeps the global shortcut listener stable while sessions stream", () => {
    const addSpy = vi.spyOn(window, "addEventListener");
    const removeSpy = vi.spyOn(window, "removeEventListener");
    const id = useChatStore.getState().openSession("Task One");

    render(<ChatWindowManager />);
    const keydownAdds = addSpy.mock.calls.filter(
      ([type]) => type === "keydown"
    ).length;
    const keydownRemoves = removeSpy.mock.calls.filter(
      ([type]) => type === "keydown"
    ).length;

    act(() => {
      useChatStore.getState().updateLastAssistantMessage(id, "stream");
    });

    expect(
      addSpy.mock.calls.filter(([type]) => type === "keydown")
    ).toHaveLength(keydownAdds);
    expect(
      removeSpy.mock.calls.filter(([type]) => type === "keydown")
    ).toHaveLength(keydownRemoves);

    addSpy.mockRestore();
    removeSpy.mockRestore();
  });

  it.each(["shortcut", "header", "palette"])(
    "focuses a reused empty chat from the %s",
    async (entryPoint) => {
      const user = userEvent.setup();
      const id = useChatStore
        .getState()
        .startFreshSession("New Chat", "/test/project");

      render(
        <MemoryRouter>
          <button type="button">Outside chat</button>
          <ChatWindowManager />
          <CommandPalette />
        </MemoryRouter>
      );
      const composer = screen.getByTestId("local-chat-composer");
      await user.click(screen.getByRole("button", { name: "Outside chat" }));

      if (entryPoint === "shortcut") {
        fireEvent.keyDown(window, {
          key: "Dead",
          code: "KeyN",
          metaKey: true,
          altKey: true,
          shiftKey: true,
        });
      } else if (entryPoint === "header") {
        await clickPaneControl(user, "Start fresh local chat");
      } else {
        fireEvent.keyDown(window, { key: "k", metaKey: true });
        await user.type(
          screen.getByTestId("command-palette-input"),
          "new chat"
        );
        await user.keyboard("{Enter}");
      }

      await waitFor(() => expect(composer).toHaveFocus());
      expect(useChatStore.getState().activeSessionId).toBe(id);
      expect(screen.getByTestId("local-chat-composer")).toBe(composer);
      await user.keyboard("draft");
      expect(composer).toHaveValue("draft");
    }
  );

  it("focuses the composer after Alt-Alt resolves a project and creates a session", async () => {
    const user = userEvent.setup();
    let resolveProject!: (value: { status: "ok"; data: string }) => void;
    render(
      <>
        <button type="button">Outside chat</button>
        <FloatingChatLauncher />
        <ChatWindowManager />
      </>
    );
    const outside = screen.getByRole("button", { name: "Outside chat" });
    await user.click(outside);
    vi.mocked(commands.getCurrentProjectPath).mockReturnValueOnce(
      new Promise((resolve) => {
        resolveProject = resolve;
      })
    );
    await user.keyboard("{Alt}{Alt}");
    expect(useChatStore.getState().panelOpen).toBe(true);
    expect(useChatStore.getState().activeSessionId).toBeNull();
    expect(outside).toHaveFocus();

    resolveProject({ status: "ok", data: "/test/project" });
    const composer = await screen.findByTestId("local-chat-composer");
    await waitFor(() => expect(composer).toHaveFocus());
    await user.keyboard("launcher draft");
    expect(composer).toHaveValue("launcher draft");
  });

  it("uses keyboard shortcuts to open history and start fresh chats", async () => {
    const first = useChatStore
      .getState()
      .openSession("Task One", "/test/project");

    render(<ChatWindowManager />);

    fireEvent.keyDown(window, {
      key: "˙",
      code: "KeyH",
      metaKey: true,
      altKey: true,
    });
    expect(
      screen.queryByTestId("local-chat-mini-panel")
    ).not.toBeInTheDocument();

    fireEvent.keyDown(window, {
      key: "Ó",
      code: "KeyH",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });
    expect(screen.getByTestId("local-chat-mini-panel")).toBeInTheDocument();
    expect(screen.getByTestId("chat-window-manager")).toHaveAttribute(
      "data-maximized",
      "true"
    );
    // Flush the requestAnimationFrame that focuses the mini panel so it does
    // not leak into subsequent tests.
    await waitFor(() => {
      expect(screen.getByTestId("local-chat-mini-panel")).toHaveFocus();
    });

    fireEvent.keyDown(window, {
      key: "Dead",
      code: "KeyN",
      metaKey: true,
      altKey: true,
    });
    expect(useChatStore.getState().activeSessionId).toBe(first);

    fireEvent.keyDown(window, {
      key: "Dead",
      code: "KeyN",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });

    await waitFor(() => {
      expect(useChatStore.getState().activeSessionId).not.toBe(first);
    });
    const fresh = useChatStore.getState().activeSessionId;
    expect(fresh).not.toBeNull();
    expect(useChatStore.getState().sessions[fresh!]).toMatchObject({
      label: "New Chat",
      projectPath: "/test/project",
    });
  });

  function freshChatShortcut() {
    fireEvent.keyDown(window, {
      key: "Dead",
      code: "KeyN",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });
  }

  async function browseBeta() {
    const user = userEvent.setup();
    await user.click(expandWorkspaceButton());
    await user.click(
      await screen.findByRole("button", { name: "old-project" })
    );
    return user;
  }

  it.each([
    [false, "history"],
    [true, "history"],
    [false, "empty-project"],
    [true, "empty-project"],
    [false, "reusable"],
    [true, "reusable"],
  ])(
    "targets the browsed project (collapsed=%s, Beta=%s) and preserves split history",
    async (collapsed, betaState) => {
      vi.stubGlobal("innerWidth", 1200);
      const alpha = useChatStore
        .getState()
        .openSession("Alpha", "/test/project");
      const active = useChatStore
        .getState()
        .startFreshSessionInNewTab("Alpha second", "/test/project");
      if (betaState !== "empty-project") {
        createPersistedHistorySession(
          "beta",
          "Beta conversation",
          "/old/project",
          "2026-01-01T00:00:00Z",
          betaState === "reusable" ? { messages: [], title: null } : {}
        );
      }
      render(<ChatWindowManager />);
      const user = await browseBeta();
      if (collapsed)
        await user.click(screen.getByRole("button", { name: "Projects" }));
      const targetPane = useChatStore.getState().paneLayout.activeId;
      freshChatShortcut();
      await waitFor(() =>
        expect(useChatStore.getState().activeSessionId).not.toBe(active)
      );
      const state = useChatStore.getState();
      const fresh = state.activeSessionId!;
      expect(state.sessions[fresh].projectPath).toBe("/old/project");
      expect(state.paneLayout.order.map((pane) => pane.sessionId)).toEqual([
        alpha,
        fresh,
      ]);
      expect(state.paneLayout.activeId).toBe(targetPane);
      expect(state.sessions[active]).toBeDefined();
      expect(state.sessions[alpha]).toBeDefined();
      expect(commands.getLocalFileRoots).toHaveBeenCalledWith("/old/project");
      if (betaState === "reusable") expect(fresh).toBe("beta");
    }
  );

  it.each(["error", "throw"])(
    "refuses an unavailable selected directory (%s) without creating a chat elsewhere",
    async (failure) => {
      const alpha = useChatStore
        .getState()
        .openSession("Alpha", "/test/project");
      render(<ChatWindowManager />);
      await browseBeta();
      const before = Object.keys(useChatStore.getState().sessions);
      if (failure === "error")
        vi.mocked(commands.getLocalFileRoots).mockResolvedValue({
          status: "error",
          error: { message: "Missing directory" },
        });
      if (failure === "throw")
        vi.mocked(commands.getLocalFileRoots).mockRejectedValue(
          new Error("Missing directory")
        );
      freshChatShortcut();
      expect(await screen.findByRole("alert")).toHaveTextContent(
        "Restore the directory or update the saved project path"
      );
      expect(Object.keys(useChatStore.getState().sessions)).toEqual(before);
      expect(useChatStore.getState().activeSessionId).toBe(alpha);
    }
  );

  it("reports a selected project with no known path instead of falling back", async () => {
    const user = userEvent.setup();
    const alpha = useChatStore.getState().openSession("Alpha", "/test/project");
    createPersistedHistorySession(
      "unknown",
      "Unmapped chat",
      null,
      "2026-01-01T00:00:00Z"
    );
    render(<ChatWindowManager />);
    await user.click(expandWorkspaceButton());
    await user.click(
      await screen.findByRole("button", { name: "Unknown project" })
    );
    const before = Object.keys(useChatStore.getState().sessions);
    freshChatShortcut();
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "project directory unavailable"
    );
    expect(Object.keys(useChatStore.getState().sessions)).toEqual(before);
    expect(useChatStore.getState().activeSessionId).toBe(alpha);
  });

  it("keeps the captured project when browsing changes during directory validation", async () => {
    useChatStore.getState().openSession("Alpha", "/test/project");
    render(<ChatWindowManager />);
    const user = await browseBeta();
    let resolve!: (
      result: Awaited<ReturnType<typeof commands.getLocalFileRoots>>
    ) => void;
    vi.mocked(commands.getLocalFileRoots).mockImplementationOnce(
      () =>
        new Promise((done) => {
          resolve = done;
        })
    );
    freshChatShortcut();
    await user.click(screen.getByRole("button", { name: "new-project" }));
    await act(async () => {
      resolve({ status: "ok", data: ["/old/project"] });
    });
    const state = useChatStore.getState();
    expect(state.sessions[state.activeSessionId!].projectPath).toBe(
      "/old/project"
    );
    expect(screen.getByRole("button", { name: "new-project" })).toHaveAttribute(
      "aria-pressed",
      "true"
    );
  });

  it("does not create a chat or rebind a removed pane after directory validation", async () => {
    vi.stubGlobal("innerWidth", 1200);
    const alpha = useChatStore.getState().openSession("Alpha", "/test/project");
    useChatStore
      .getState()
      .startFreshSessionInNewTab("Alpha second", "/test/project");
    render(<ChatWindowManager />);
    await browseBeta();
    const before = Object.keys(useChatStore.getState().sessions);
    const paneId = useChatStore.getState().paneLayout.activeId!;
    let resolve!: (
      result: Awaited<ReturnType<typeof commands.getLocalFileRoots>>
    ) => void;
    vi.mocked(commands.getLocalFileRoots).mockImplementationOnce(
      () =>
        new Promise((done) => {
          resolve = done;
        })
    );
    freshChatShortcut();
    act(() => useChatStore.getState().closePane(paneId));
    await act(async () => {
      resolve({ status: "ok", data: ["/old/project"] });
    });
    expect(Object.keys(useChatStore.getState().sessions)).toEqual(before);
    expect(
      useChatStore.getState().paneLayout.order.map((pane) => pane.sessionId)
    ).toEqual([alpha]);
  });

  it("uses shifted session shortcuts against the active chat", async () => {
    vi.stubGlobal("innerWidth", 1200);
    const first = useChatStore
      .getState()
      .openSession("Task One", "/test/project");
    const second = useChatStore
      .getState()
      .startFreshSessionInNewTab("Task Two", "/test/project");

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    await screen.findByTestId("local-chat-mini-panel");
    fireEvent.keyDown(window, {
      key: "™",
      code: "Digit2",
      metaKey: true,
      altKey: true,
    });
    await waitFor(() => {
      expect(useChatStore.getState().activeSessionId).toBe(second);
    });

    fireEvent.keyDown(window, {
      key: "˙",
      code: "KeyH",
      metaKey: true,
      altKey: true,
    });
    expect(screen.getByTestId("local-chat-mini-panel")).not.toHaveFocus();

    fireEvent.keyDown(window, {
      key: "Ó",
      code: "KeyH",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });
    await waitFor(() => {
      expect(screen.getByTestId("local-chat-mini-panel")).toHaveFocus();
    });

    fireEvent.keyDown(window, {
      key: "Dead",
      code: "KeyN",
      metaKey: true,
      altKey: true,
    });
    expect(
      useChatStore.getState().paneLayout.order.map((pane) => pane.sessionId)
    ).toEqual([first, second]);

    fireEvent.keyDown(window, {
      key: "Dead",
      code: "KeyN",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });

    await waitFor(() => {
      expect(useChatStore.getState().activeSessionId).not.toBe(second);
    });
    const fresh = useChatStore.getState().activeSessionId;
    expect(fresh).not.toBeNull();
    expect(
      useChatStore.getState().paneLayout.order.map((pane) => pane.sessionId)
    ).toEqual([first, fresh]);
    expect(useChatStore.getState().sessions[second]).toBeDefined();
  });

  it("initializes project browsing from a fresh active chat without adding it to history", async () => {
    const user = userEvent.setup();
    const active = useChatStore
      .getState()
      .openSession("Fresh old project", "/old/project");

    render(<ChatWindowManager />);

    await user.click(expandWorkspaceButton());
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "old-project" })
      ).toHaveAttribute("aria-pressed", "true")
    );

    expect(screen.getByTestId("local-chat-history-empty")).toBeInTheDocument();
    expect(useChatStore.getState().activeSessionId).toBe(active);
    expect(commands.sendLocalChatMessage).not.toHaveBeenCalled();
  });

  it("regroups live association corrections while preserving the conversation", async () => {
    const user = userEvent.setup();
    const association = (
      ticketId: string | null,
      ticketTitle: string | null
    ) => ({
      ticketId,
      ticketTitle,
      worktreePath: null,
      branch: null,
      lastProcessedAt: null,
      processedAtCount: 0,
      awaitingWorktree: null,
      recentWorktrees: [],
    });
    const session = createPersistedHistorySession(
      "corrected-history",
      "Corrected chat",
      "/test/project",
      "2026-01-01T00:00:00Z",
      { association: association("ticket-a", "Original ticket") }
    );

    seedChats({
      sessions: { [session.id]: session },
      activeSessionId: session.id,
      panelOpen: true,
    });

    render(<ChatWindowManager />);

    await user.click(expandWorkspaceButton());
    await screen.findByRole("button", { name: "Original ticket" });

    act(() =>
      useChatStore
        .getState()
        .setSessionAssociation(
          session.id,
          association("ticket-b", "Corrected ticket")
        )
    );
    await screen.findByRole("button", { name: "Corrected ticket" });

    expect(
      screen.queryByRole("button", { name: "Original ticket" })
    ).not.toBeInTheDocument();

    act(() =>
      useChatStore
        .getState()
        .setSessionAssociation(session.id, association(null, null))
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "Corrected ticket" })
      ).not.toBeInTheDocument()
    );

    expect(
      screen.getAllByRole("button", {
        name: "Load local chat Corrected chat into active pane",
      })
    ).toHaveLength(1);
    expect(useChatStore.getState().activeSessionId).toBe(session.id);
  });

  it("browses projects with unshifted brackets and wraps matching sessions without sending", async () => {
    const user = userEvent.setup();
    const first = createPersistedHistorySession(
      "project-first",
      "Alpha chat",
      "/test/project",
      "2026-01-03T00:00:00Z"
    );
    const second = createPersistedHistorySession(
      "project-second",
      "Beta needle",
      "/old/project",
      "2026-01-02T00:00:00Z"
    );

    createPersistedHistorySession(
      "project-third",
      "Beta other",
      "/old/project",
      "2026-01-01T00:00:00Z"
    );
    seedChats({
      sessions: { [first.id]: first },
      activeSessionId: first.id,
      panelOpen: true,
    });

    render(<ChatWindowManager />);

    await user.click(expandWorkspaceButton());
    await screen.findByRole("button", { name: "old-project" });

    const search = screen.getByRole("searchbox");

    search.focus();

    fireEvent.keyDown(search, {
      code: "BracketRight",
      key: "≠",
      metaKey: true,
      altKey: true,
    });

    expect(screen.getByRole("button", { name: "old-project" })).toHaveAttribute(
      "aria-pressed",
      "true"
    );
    expect(useChatStore.getState().activeSessionId).toBe(first.id);
    expect(Object.keys(useChatStore.getState().sessions)).toEqual([first.id]);
    expect(Object.keys(readSessions()).sort()).toEqual(
      [first.id, second.id, "project-third"].sort()
    );

    await user.type(search, "needle");
    fireEvent.keyDown(search, {
      code: "BracketRight",
      key: "}",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });
    await waitFor(() =>
      expect(useChatStore.getState().activeSessionId).toBe(second.id)
    );
    fireEvent.keyDown(search, {
      code: "BracketLeft",
      key: "{",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });
    await waitFor(() =>
      expect(useChatStore.getState().activeSessionId).toBe(second.id)
    );
    await user.clear(search);
    // One eligible filtered session wraps safely; no-match session navigation is inert.
    await user.type(search, "missing");
    fireEvent.keyDown(search, {
      code: "BracketRight",
      key: "}",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });

    expect(useChatStore.getState().activeSessionId).toBe(second.id);

    fireEvent.keyDown(search, {
      code: "BracketLeft",
      key: "[",
      metaKey: true,
      altKey: true,
    });

    expect(
      screen.getByRole("button", { name: "test-project" })
    ).toHaveAttribute("aria-pressed", "true");
    expect(useChatStore.getState().activeSessionId).toBe(second.id);
    expect(commands.sendLocalChatMessage).not.toHaveBeenCalled();
  });

  it("navigates matching ticket rows in displayed order, revealing collapsed targets and wrapping", async () => {
    const user = userEvent.setup();
    const association = {
      ticketId: "ticket-a",
      ticketTitle: "Grouped ticket",
      worktreePath: null,
      branch: null,
      lastProcessedAt: null,
      processedAtCount: 0,
      awaitingWorktree: null,
      recentWorktrees: [],
    };
    const first = createPersistedHistorySession(
      "ticket-first",
      "First ticket chat",
      "/test/project",
      "2026-01-03T00:00:00Z",
      { association, updatedAt: "2026-01-03T00:00:00Z" }
    );
    const standalone = createPersistedHistorySession(
      "standalone-middle",
      "Standalone chat",
      "/test/project",
      "2026-01-02T00:00:00Z",
      { updatedAt: "2026-01-02T00:00:00Z" }
    );
    const older = createPersistedHistorySession(
      "ticket-older",
      "Older ticket chat",
      "/test/project",
      "2026-01-01T00:00:00Z",
      { association, updatedAt: "2026-01-01T00:00:00Z" }
    );

    seedChats({
      sessions: { [first.id]: first },
      activeSessionId: first.id,
      panelOpen: true,
    });

    render(<ChatWindowManager />);

    await user.click(expandWorkspaceButton());
    expect(
      await screen.findByRole("button", { name: "Grouped ticket" })
    ).toHaveAttribute("aria-expanded", "false");

    expect(
      screen.queryByRole("button", {
        name: /Load local chat Older ticket chat/,
      })
    ).not.toBeInTheDocument();

    const next = () =>
      fireEvent.keyDown(window, {
        code: "BracketRight",
        key: "}",
        metaKey: true,
        altKey: true,
        shiftKey: true,
      });

    next();

    await waitFor(() =>
      expect(useChatStore.getState().activeSessionId).toBe(older.id)
    );

    expect(
      screen.getByRole("button", { name: "Grouped ticket" })
    ).toHaveAttribute("aria-expanded", "true");
    expect(
      screen.getByRole("button", { name: /Load local chat Older ticket chat/ })
    ).toHaveAttribute("aria-current", "true");

    next();

    await waitFor(() =>
      expect(useChatStore.getState().activeSessionId).toBe(standalone.id)
    );
    next();

    await waitFor(() =>
      expect(useChatStore.getState().activeSessionId).toBe(first.id)
    );

    // Expanding again starts collapsed, even after a shortcut reveal.
    const toggleExpanded = () =>
      fireEvent.keyDown(window, { key: "\\", metaKey: true });
    toggleExpanded();
    toggleExpanded();

    expect(
      screen.getByRole("button", { name: "Grouped ticket" })
    ).toHaveAttribute("aria-expanded", "false");
    expect(
      screen.queryByRole("button", {
        name: /Load local chat First ticket chat/,
      })
    ).not.toBeInTheDocument();
    expect(useChatStore.getState().activeSessionId).toBe(first.id);
    expect(commands.sendLocalChatMessage).not.toHaveBeenCalled();
  });

  it("uses maximized history shortcuts to focus search and switch conversations", async () => {
    const user = userEvent.setup();
    const first = createPersistedHistorySession(
      "history-first",
      "First chat",
      "/test/project",
      "2026-01-03T00:00:00Z",
      {
        createdAt: "2026-01-03T00:00:00Z",
        updatedAt: "2026-01-03T00:00:00Z",
      }
    );
    const second = createPersistedHistorySession(
      "history-second",
      "Second chat",
      "/test/project",
      "2026-01-02T00:00:00Z",
      {
        createdAt: "2026-01-02T00:00:00Z",
        updatedAt: "2026-01-02T00:00:00Z",
      }
    );
    createPersistedHistorySession(
      "history-third",
      "Third chat",
      "/test/project",
      "2026-01-01T00:00:00Z",
      {
        createdAt: "2026-01-01T00:00:00Z",
        updatedAt: "2026-01-01T00:00:00Z",
      }
    );

    seedChats({
      sessions: { [first.id]: first },
      activeSessionId: first.id,
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, {
      key: "F",
      code: "KeyF",
      metaKey: true,
      shiftKey: true,
    });
    expect(
      screen.queryByTestId("local-chat-session-search")
    ).not.toBeInTheDocument();

    await user.click(expandWorkspaceButton());
    const search = await screen.findByRole("searchbox", {
      name: "Search local chats",
    });
    await waitFor(() => {
      expect(
        screen.getByRole("button", {
          name: "Load local chat Second chat into active pane",
        })
      ).toBeInTheDocument();
    });

    fireEvent.keyDown(window, {
      key: "F",
      code: "KeyF",
      metaKey: true,
      shiftKey: true,
    });
    expect(search).toHaveFocus();

    fireEvent.keyDown(window, {
      key: "]",
      code: "BracketRight",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });
    await waitFor(() => {
      expect(useChatStore.getState().activeSessionId).toBe(second.id);
    });
    expect(
      screen.getByRole("button", {
        name: "Load local chat Second chat into active pane",
      })
    ).toHaveAttribute("aria-current", "true");

    fireEvent.keyDown(window, {
      key: "[",
      code: "BracketLeft",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });
    await waitFor(() => {
      expect(useChatStore.getState().activeSessionId).toBe(first.id);
    });
  });

  it("activates the open chat when history shortcut navigation reaches it", async () => {
    vi.stubGlobal("innerWidth", 1200);
    const first = createPersistedHistorySession(
      "history-first",
      "First chat",
      "/test/project",
      "2026-01-03T00:00:00Z",
      {
        createdAt: "2026-01-03T00:00:00Z",
        updatedAt: "2026-01-03T00:00:00Z",
      }
    );
    const second = createPersistedHistorySession(
      "history-second",
      "Second chat",
      "/test/project",
      "2026-01-02T00:00:00Z",
      {
        createdAt: "2026-01-02T00:00:00Z",
        updatedAt: "2026-01-02T00:00:00Z",
      }
    );
    const third = createPersistedHistorySession(
      "history-third",
      "Third chat",
      "/test/project",
      "2026-01-01T00:00:00Z",
      {
        createdAt: "2026-01-01T00:00:00Z",
        updatedAt: "2026-01-01T00:00:00Z",
      }
    );

    useChatStore.setState({
      sessions: {
        [first.id]: first,
        [second.id]: second,
        [third.id]: third,
      },
      activeSessionId: first.id,
      paneLayout: {
        ...EMPTY_WORKSPACE,
        order: [
          { id: "pane-one", sessionId: third.id },
          { id: "pane-two", sessionId: first.id },
        ],
        activeId: "pane-two",
      },
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    await screen.findByTestId("local-chat-mini-panel");

    fireEvent.keyDown(window, {
      key: "]",
      code: "BracketRight",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });
    await waitFor(() => {
      expect(useChatStore.getState().activeSessionId).toBe(second.id);
    });
    expect(useChatStore.getState().paneLayout.activeId).toBe("pane-two");

    fireEvent.keyDown(window, {
      key: "]",
      code: "BracketRight",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });
    await waitFor(() => {
      expect(useChatStore.getState().activeSessionId).toBe(third.id);
    });
    // Third is already open: its chat activates rather than a duplicate.
    expect(useChatStore.getState().paneLayout.activeId).toBe("pane-one");
    expect(
      useChatStore.getState().paneLayout.order.map((pane) => pane.sessionId)
    ).toEqual([third.id, second.id]);
    expect(
      screen
        .getAllByTestId("chat-pane")
        .map((pane) => pane.getAttribute("aria-label"))
    ).toEqual(["Third chat"]);
  });

  it("shows chat keyboard shortcut hints with Cmd+Shift+Slash", () => {
    useChatStore.getState().openSession("Task One");

    render(<ChatWindowManager />);

    fireEvent.keyDown(window, { key: "?", metaKey: true, shiftKey: true });
    const dialog = screen.getByRole("dialog", {
      name: "Chat keyboard shortcuts",
    });
    expect(within(dialog).getByText("Chat shortcuts")).toBeInTheDocument();
    expect(within(dialog).getByText("Close chat")).toBeInTheDocument();
    expect(within(dialog).queryByText("X")).not.toBeInTheDocument();
    expect(
      within(dialog).getByText("History for active pane")
    ).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "Escape" });
    expect(
      screen.queryByRole("dialog", { name: "Chat keyboard shortcuts" })
    ).not.toBeInTheDocument();
    expect(useChatStore.getState().panelOpen).toBe(true);
  });

  it("toggles chat keyboard shortcut hints with Cmd+Shift+Slash", () => {
    useChatStore.getState().openSession("Task One");

    render(<ChatWindowManager />);

    fireEvent.keyDown(window, { key: "/", metaKey: true, shiftKey: true });
    expect(
      screen.getByRole("dialog", { name: "Chat keyboard shortcuts" })
    ).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "/", metaKey: true, shiftKey: true });
    expect(
      screen.queryByRole("dialog", { name: "Chat keyboard shortcuts" })
    ).not.toBeInTheDocument();
  });

  it("groups the maximized mini thread selector by project", async () => {
    const user = userEvent.setup();
    vi.mocked(commands.getCurrentProjectPath).mockResolvedValue({
      status: "ok",
      data: "/new/project",
    });
    vi.stubGlobal("innerWidth", 1200);

    const oldProject = useChatStore
      .getState()
      .openSession("Old Project Chat", "/old/project");
    useChatStore.getState().addMessage(oldProject, {
      kind: "user",
      text: "old project answer",
      timestamp: "2026-01-03T00:00:00Z",
    });
    const currentOlder = useChatStore
      .getState()
      .openSession("Current Older Chat", "/new/project");
    useChatStore.getState().addMessage(currentOlder, {
      kind: "user",
      text: "older current answer",
      timestamp: "2026-01-01T00:00:00Z",
    });
    const currentNewer = useChatStore
      .getState()
      .startFreshSession("Current Newer Chat", "/new/project");
    useChatStore.getState().addMessage(currentNewer, {
      kind: "user",
      text: "newer current answer",
      timestamp: "2026-01-02T00:00:00Z",
    });
    const noProject = useChatStore
      .getState()
      .startFreshSession("No Project Chat", null);
    useChatStore.getState().addMessage(noProject, {
      kind: "user",
      text: "no-project answer",
      timestamp: "2026-01-04T00:00:00Z",
    });
    useChatStore.getState().focusSession(oldProject);

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    const miniPanel = within(screen.getByTestId("local-chat-mini-panel"));

    await waitFor(() =>
      expect(
        miniPanel.getByRole("button", { name: "old-project" })
      ).toHaveAttribute("aria-pressed", "true")
    );

    expect(miniPanel.getByText("Old Project Chat")).toBeInTheDocument();

    await user.click(miniPanel.getByRole("button", { name: "new-project" }));

    const rows = within(
      await miniPanel.findByRole("region", { name: "new-project chats" })
    ).getAllByRole("button", { name: /^Load local chat/ });

    expect(rows.map((row) => row.getAttribute("aria-label"))).toEqual([
      "Load local chat Current Newer Chat into active pane",
      "Load local chat Current Older Chat into active pane",
    ]);
    expect(useChatStore.getState().activeSessionId).toBe(oldProject);

    await user.click(
      miniPanel.getByRole("button", { name: "Unknown project" })
    );

    expect(await miniPanel.findByText("No Project Chat")).toBeInTheDocument();
  });

  it("shows chat harness indicators in the maximized mini thread selector", async () => {
    vi.stubGlobal("innerWidth", 1200);
    const first = useChatStore
      .getState()
      .openSession("Task One", "/test/project");
    useChatStore.getState().addMessage(first, {
      kind: "user",
      text: "first saved question",
      timestamp: "2026-01-01T00:00:00Z",
    });
    const second = useChatStore
      .getState()
      .startFreshSession("New Chat", "/test/project");
    useChatStore.getState().setSessionHarness(second, "codex");
    useChatStore.getState().addMessage(second, {
      kind: "user",
      text: "no model yet",
      timestamp: "2026-01-02T00:00:00Z",
    });
    useChatStore.getState().focusSession(first);

    render(<ChatWindowManager />);

    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    const miniPanel = within(screen.getByTestId("local-chat-mini-panel"));

    await waitFor(() => {
      expect(miniPanel.getByLabelText("Claude harness")).toBeInTheDocument();
    });
    expect(miniPanel.getByLabelText("Codex harness")).toBeInTheDocument();
    expect(miniPanel.queryByText("sonnet-4.5")).not.toBeInTheDocument();
  });

  it("deletes a live chat immediately while its Claude session closes in the background", async () => {
    const user = userEvent.setup();
    let resolveClose!: (result: { status: "ok"; data: null }) => void;
    vi.mocked(commands.closeLocalChatSession).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveClose = resolve;
        }) as never
    );
    const id = useChatStore
      .getState()
      .openSession("Live Task", "/test/project");
    useChatStore.getState().addMessage(id, {
      kind: "user",
      text: "live question",
      timestamp: "2026-01-01T00:00:00Z",
    });
    useChatStore.getState().setBackendSessionId(id, "live-backend-session");
    const otherId = useChatStore
      .getState()
      .startFreshSession("Other Task", "/test/project");

    render(<ChatWindowManager />);

    await user.click(expandWorkspaceButton());
    await user.click(
      await screen.findByLabelText("Delete local chat Live Task")
    );

    expect(commands.closeLocalChatSession).toHaveBeenCalledWith(
      "live-backend-session"
    );
    expect(loadPersistedLocalChatSession(id)).toBeNull();
    expect(useChatStore.getState().sessions[id]).toBeUndefined();
    expect(useChatStore.getState().sessions[otherId]).toBeDefined();
    expect(screen.getByTestId("local-chat-mini-panel")).toBeInTheDocument();
    expect(
      screen.queryByLabelText("Delete local chat Live Task")
    ).not.toBeInTheDocument();

    await act(async () => {
      resolveClose({ status: "ok", data: null });
    });
  });

  it("keeps the chat deleted and notifies when background close fails", async () => {
    vi.mocked(commands.closeLocalChatSession).mockResolvedValueOnce({
      status: "error",
      error: { SendFailed: "pipe closed" },
    } as never);
    const user = userEvent.setup();
    const id = useChatStore
      .getState()
      .openSession("Live Task", "/test/project");
    useChatStore.getState().addMessage(id, {
      kind: "user",
      text: "keep me",
      timestamp: "2026-01-01T00:00:00Z",
    });
    useChatStore.getState().setBackendSessionId(id, "live-backend-session");

    render(<ChatWindowManager />);

    await user.click(expandWorkspaceButton());
    await user.click(
      await screen.findByLabelText("Delete local chat Live Task")
    );

    await waitFor(() => {
      expect(useNotificationStore.getState().notifications).toEqual(
        expect.arrayContaining([
          expect.objectContaining({
            message:
              "The chat was deleted, but some session cleanup may have failed.",
            type: "error",
            entity: "application",
            entityId: `local-chat-close-${id}`,
          }),
        ])
      );
    });
    expect(loadPersistedLocalChatSession(id)).toBeNull();
    expect(useChatStore.getState().sessions[id]).toBeUndefined();
  });

  it("notifies when the background close command rejects", async () => {
    vi.mocked(commands.closeLocalChatSession).mockRejectedValueOnce(
      new Error("invoke failed")
    );
    const user = userEvent.setup();
    const id = useChatStore
      .getState()
      .openSession("Live Task", "/test/project");
    useChatStore.getState().addMessage(id, {
      kind: "user",
      text: "live question",
      timestamp: "2026-01-01T00:00:00Z",
    });
    useChatStore.getState().setBackendSessionId(id, "live-backend-session");

    render(<ChatWindowManager />);

    await user.click(expandWorkspaceButton());
    await user.click(
      await screen.findByLabelText("Delete local chat Live Task")
    );

    await waitFor(() => {
      expect(useNotificationStore.getState().notifications).toEqual(
        expect.arrayContaining([
          expect.objectContaining({
            message:
              "The chat was deleted, but some session cleanup may have failed.",
            type: "error",
            entity: "application",
            entityId: `local-chat-close-${id}`,
          }),
        ])
      );
    });
    expect(loadPersistedLocalChatSession(id)).toBeNull();
    expect(useChatStore.getState().sessions[id]).toBeUndefined();
  });

  it("closes the panel on Escape when it is the focused glass panel", async () => {
    const user = userEvent.setup();
    const s1 = createSession({ id: "s1", label: "Task A" });

    seedChats({
      sessions: { s1 },
      activeSessionId: "s1",
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    // Registered itself and became the focused panel.
    expect(usePanelFocusStore.getState().stack).toContain("chat");

    await user.keyboard("{Escape}");
    expect(useChatStore.getState().panelOpen).toBe(false);
  });

  it("returns to the compact chat on Escape when the side column expanded it (69c30538)", async () => {
    const user = userEvent.setup();
    const s1 = createSession({ id: "s1", label: "Task A" });
    seedChats({ sessions: { s1 }, activeSessionId: "s1", panelOpen: true });
    render(<ChatWindowManager />);
    fireEvent.keyDown(window, {
      key: "2",
      code: "Digit2",
      metaKey: true,
      ctrlKey: true,
    });
    expect(
      screen.getByRole("complementary", { name: "Side column" })
    ).toBeInTheDocument();
    expect(screen.getByTestId("chat-window-manager")).toHaveAttribute(
      "data-maximized",
      "true"
    );

    await user.keyboard("{Escape}");
    endPanelMotion();
    expect(
      screen.queryByRole("complementary", { name: "Side column" })
    ).toBeNull();
    expect(useShellStore.getState().chatPanelPresentation).toBe("compact");
    expect(useChatStore.getState().panelOpen).toBe(true);

    await user.keyboard("{Escape}");
    expect(useChatStore.getState().panelOpen).toBe(false);
  });

  it("refocuses the same composer and preserves its draft when reopening during exit", () => {
    useChatStore.getState().openSession("Task A", "/test/project");
    render(
      <>
        <button type="button">Outside chat</button>
        <ChatWindowManager />
      </>
    );
    const composer = screen.getByTestId("local-chat-composer");
    fireEvent.change(composer, { target: { value: "keep this draft" } });

    act(() => useChatStore.getState().setPanelOpen(false));
    expect(screen.getByTestId("chat-window-manager")).toHaveClass("is-closing");
    const outside = screen.getByRole("button", { name: "Outside chat" });
    outside.focus();
    expect(outside).toHaveFocus();
    act(() => useChatStore.getState().setPanelOpen(true));

    expect(screen.getByTestId("local-chat-composer")).toBe(composer);
    expect(composer).toHaveFocus();
    expect(composer).toHaveValue("keep this draft");
  });

  it("drills out on close: lingers with is-closing, then unmounts when the exit animation ends", () => {
    const s1 = createSession({ id: "s1", label: "Task A" });
    seedChats({
      sessions: { s1 },
      activeSessionId: "s1",
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    expect(screen.getByTestId("chat-window-manager")).not.toHaveClass(
      "is-closing"
    );

    // Close: the panel stays mounted and drills out.
    act(() => {
      useChatStore.setState({ panelOpen: false });
    });
    const panel = screen.getByTestId("chat-window-manager");
    expect(panel).toHaveClass("is-closing");

    // The exit animation finishing on the panel root unmounts it.
    fireEvent.animationEnd(panel);
    expect(screen.queryByTestId("chat-window-manager")).not.toBeInTheDocument();
    expect(usePanelLayoutStore.getState().chat.isPresent).toBe(false);
  });

  it("keeps wide geometry published until the exit animation completes", () => {
    vi.stubGlobal("innerWidth", 1200);
    const s1 = createSession({ id: "s1", label: "Task A" });
    seedChats({
      sessions: { s1 },
      activeSessionId: "s1",
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    const panel = screen.getByTestId("chat-window-manager");

    act(() => useChatStore.setState({ panelOpen: false }));

    expect(panel).toHaveAttribute("data-maximized", "true");
    expectChatWidth(1146);
    expect(usePanelLayoutStore.getState().chat).toEqual({
      isPresent: true,
      renderedWidth: 1146,
      isMaximized: true,
    });

    fireEvent.animationEnd(panel);

    expect(usePanelLayoutStore.getState().chat).toEqual({
      isPresent: false,
      renderedWidth: 0,
      isMaximized: false,
    });
  });

  it("gives the page its room back as soon as the side chat starts closing", () => {
    vi.stubGlobal("innerWidth", 1200);
    const s1 = createSession({ id: "s1", label: "Task A" });
    seedChats({
      sessions: { s1 },
      activeSessionId: "s1",
      panelOpen: true,
    });

    render(<ChatWindowManager />);
    const panel = screen.getByTestId("chat-window-manager");
    expect(usePanelLayoutStore.getState().panelReach).toEqual({ chat: 390 });

    act(() => {
      useChatStore.setState({ panelOpen: false });
    });

    expect(panel).toHaveClass("is-closing");
    expect(usePanelLayoutStore.getState().panelReach).toEqual({ chat: 0 });
  });

  it("drags the sidebar beyond 400px and restores its width and chats with Cmd+B", async () => {
    vi.stubGlobal("innerWidth", 1600);
    const id = useChatStore
      .getState()
      .openSession("Sidebar resizing", "/test/project");
    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });

    const handle = screen.getByRole("separator", {
      name: "Resize chat history",
    });
    expect(handle).toHaveAttribute("aria-valuemax", "640");

    fireEvent.mouseDown(handle, { button: 0, clientX: 272 });
    fireEvent.mouseMove(document, { clientX: 560 });
    fireEvent.mouseUp(document);

    expect(screen.getByTestId("local-chat-mini-panel")).toHaveStyle({
      width: "560px",
    });
    expect(localStorage.getItem(HISTORY_WIDTH_STORAGE_KEY)).toBe("560");
    const panes = useChatStore.getState().paneLayout;
    const search = screen.getByRole("searchbox", {
      name: "Search local chats",
    });
    search.focus();

    fireEvent.keyDown(search, { key: "b", metaKey: true });
    endPanelMotion();

    expect(
      screen.queryByTestId("local-chat-mini-panel")
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("separator", { name: "Resize chat history" })
    ).not.toBeInTheDocument();
    expect(screen.getByTestId("chat-pane")).toHaveFocus();
    expect(useChatStore.getState().paneLayout).toEqual(panes);
    expect(useChatStore.getState().activeSessionId).toBe(id);

    fireEvent.keyDown(window, { key: "b", metaKey: true });
    expect(screen.getByTestId("local-chat-mini-panel")).toHaveStyle({
      width: "560px",
    });

    fireEvent.keyDown(window, { key: "b", metaKey: true });
    fireEvent.keyDown(window, { key: "F", metaKey: true, shiftKey: true });
    await waitFor(() =>
      expect(
        screen.getByRole("searchbox", { name: "Search local chats" })
      ).toHaveFocus()
    );
  });

  it("opens the active pane's find bar with Cmd+F and closes it with Escape", async () => {
    useChatStore.getState().openSession("Find chat", "/test/project");

    render(<ChatWindowManager />);
    fireEvent.keyDown(window, { key: "f", code: "KeyF", metaKey: true });

    const input = await screen.findByTestId("pane-find-input");
    await waitFor(() => expect(input).toHaveFocus());

    fireEvent.keyDown(input, { key: "Escape" });
    expect(screen.queryByTestId("pane-find-input")).toBeNull();
    expect(useChatStore.getState().panelOpen).toBe(true);
  });

  it("opens the sidebar from compact mode with Cmd+B and reveals hidden history with the history shortcut", async () => {
    useChatStore.getState().openSession("Sidebar toggle", "/test/project");
    render(<ChatWindowManager />);
    expect(
      screen.queryByTestId("local-chat-mini-panel")
    ).not.toBeInTheDocument();

    fireEvent.keyDown(window, { key: "b", metaKey: true });
    expect(screen.getByTestId("local-chat-mini-panel")).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "b", metaKey: true });
    fireEvent.keyDown(window, {
      key: "h",
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });
    expect(screen.getByTestId("local-chat-mini-panel")).toBeInTheDocument();
  });

  it("puts the keyboard in the composer of a chat shown with ⌘⌥N", async () => {
    vi.stubGlobal("innerWidth", 1600);
    useChatStore.getState().openSession("Task One", "/test/project");
    useChatStore
      .getState()
      .startFreshSessionInNewTab("Task Two", "/test/project");
    useChatStore
      .getState()
      .startFreshSessionInNewTab("Task Three", "/test/project");

    render(
      <StrictMode>
        <ChatWindowManager />
      </StrictMode>
    );
    fireEvent.keyDown(window, { key: "\\", code: "Backslash", metaKey: true });
    await waitFor(() =>
      expect(screen.getByTestId("chat-window-manager")).toHaveAttribute(
        "data-maximized",
        "true"
      )
    );

    for (const digit of ["1", "3", "2"]) {
      fireEvent.keyDown(window, {
        key: digit,
        code: `Digit${digit}`,
        metaKey: true,
        altKey: true,
      });
      const { order, activeId } = useChatStore.getState().paneLayout;
      expect(activeId).toBe(order[Number(digit) - 1].id);
      await waitFor(() => {
        const composer = screen.getByTestId("local-chat-composer");
        expect(composer.isConnected).toBe(true);
        expect(composer).toHaveFocus();
      });
    }
  });
});
