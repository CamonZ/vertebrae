import { required } from "../../test/required";
import { usePreferencesStore } from "../../stores/preferencesStore";
import { EMPTY_WORKSPACE } from "../../chat/chatWorkspace";
import { findComposerPicker } from "../../test/composerControls";
import { clickPaneControl, firePaneControl } from "../../test/paneControls";
import { endPanelMotion } from "../../test/panelMotion";
import { useLocalChatDefaultsStore } from "../../utils/localChatDefaults";
import { describe, it, expect, beforeEach, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import userEvent from "@testing-library/user-event";
import { ChatWindow } from "./ChatWindow";
import { useChatStore, type ChatSession } from "../../stores/chatStore";
import { commands } from "../../bindings";
import { useDocumentStore } from "./workspace/documentStore";
import { loadPersistedLocalChatSession } from "../../query/localChatPersistence";
import { chooseDropdownValue } from "../../test/dropdown";

vi.mock("./workspace/SourceEvidenceCode", () => ({
  default: ({ source, line, endLine }: { source: { contents: string }; line?: number; endLine?: number }) => (
    <pre data-line={line} data-end-line={endLine}>{source.contents}</pre>
  ),
}));

Element.prototype.scrollIntoView = vi.fn();
const mockedCommands = vi.mocked(commands);

vi.mock("../../bindings", async () => {
  const { chatCatalogWithAgents } = await import("../../test/localChatCatalog");
  const ok = (data: unknown) => vi.fn().mockResolvedValue({ status: "ok", data });
  const listener = () => ({ listen: vi.fn(() => Promise.resolve(() => {})) });
  return {
    commands: {
      prewarmLocalChatSession: ok(false),
      releaseLocalChatStandby: ok(null),
      worktreeFileExists: ok(true),
      readChatHistoryFile: ok({ kind: "text", contents: "recorded file", revision: "old" }),
      readWorktreeFile: ok({ kind: "text", contents: "file", revision: "r" }),
      loadWorktreeChanges: ok({
        base_branch: null,
        base_unavailable: "No base",
        files: [],
        comparison: { base_commit: "base", selected_base_commit: "base", target_commit: "head", working_tree: true, merge_base: true },
        totals: { additions: 0, deletions: 0, binary_files: 0 },
      }),
      resolveWorktreeGithub: vi.fn(),
      pollGithubPrs: vi.fn(),
      rerunGithubPrCheck: vi.fn(),
      cancelGithubPrCheck: vi.fn(),
      getWorktreePublishedHead: ok(null),
      listWorktreeDirectory: ok({ path: "", entries: [], truncated: false }),
      getCurrentProjectPath: ok("/test/project"),
      getSupportedLocalChatHarnesses: ok(chatCatalogWithAgents()),
      createLocalChatSession: ok(null),
      getLocalFileRoots: ok(["/test/project"]),
      inferLocalChatSessionTitle: ok({ title: "Inferred Title", confidence: 0.91, sufficient_signal: true }),
      steerLocalChatTurn: vi.fn(),
      sendLocalChatMessage: ok(null),
      submitLocalChatMessage: ok({ request_id: "r", state: { kind: "queued", request_id: "r" }, deduplicated: false }),
      closeLocalChatSession: ok(null),
      interruptLocalChatTurn: ok(null),
      resolvePermissionRequest: ok(null),
      getTask: ok(null),
      getStep: ok(null),
      getWorkflowWithTasks: ok(null),
      getCurrentProject: ok("test-project"),
      getTaskExecutions: ok([]),
    },
    events: {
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
    id: "test-session",
    label: "Test Task",
    messages: [],
    status: "open",
    harness: "claude",
    backendSessionId: null,
    providerResumeId: null,
    ...overrides,
  };
}

function renderSession(session: ChatSession, active = false) {
  useChatStore.setState({
    sessions: { "test-session": session },
    ...(active ? { activeSessionId: "test-session", panelOpen: true } : {}),
  });
  return render(<ChatWindow sessionId="test-session" />, { wrapper: MemoryRouter });
}

const worktreeAssociation = (worktreePath: string) => ({
  ticketId: null, ticketTitle: null, worktreePath, branch: "feature",
  lastProcessedAt: null, processedAtCount: 0, awaitingWorktree: null, recentWorktrees: [],
});

describe("ChatWindow", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    useLocalChatDefaultsStore.setState({ defaults: {}, defaultProvider: null });
    usePreferencesStore.setState({ inlineDiscussionPreference: { mode: "follow" } });
    useChatStore.setState({
      sessions: {},
      activeSessionId: null,
      paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
      panelOpen: false,
    });
  });

  it("returns null when session does not exist", () => {
    const { container } = render(<ChatWindow sessionId="non-existent" />, { wrapper: MemoryRouter });
    expect(container.innerHTML).toBe("");
  });

  it("uses the captured project and inferred title without a worktree", () => {
    renderSession(createSession({ title: "Refactor parser", projectPath: "/saved/parser" }), true);
    expect(screen.getByTestId("local-chat-window")).toHaveAttribute("data-project-path", "/saved/parser");
    expect(screen.getByText("Refactor parser")).toBeVisible();
    expect(screen.getByTestId("local-chat-project-context")).toHaveTextContent("parser");
    expect(screen.queryByTestId("local-chat-view-files")).toBeNull();
  });

  it.each(["sending", "streaming"] as const)("queues drafts while %s", async (kind) => {
    const turn = { phase: "active", localId: "draft", turnId: "server" } as const;
    renderSession(createSession({
      backendSessionId: "live", lifecycle: kind, activeTurn: turn,
      phase: { kind, backend: "live", turn, compacting: false, summary: null },
    }), true);
    const input = screen.getByPlaceholderText("Type a message to queue...");
    expect(screen.getByRole("button", { name: "Queue message" })).toBeDisabled();
    fireEvent.change(input, { target: { value: "next" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => {
      expect(mockedCommands.submitLocalChatMessage.mock.calls.at(-1)).toEqual(["live", expect.any(String), "next", expect.any(Object)]);
      const session = required(useChatStore.getState().sessions["test-session"]);
      expect(session.messages).toEqual([]);
      expect(session.staging?.items).toMatchObject([{ kind: "queued", text: "next" }]);
      expect(session.queuedMessages ?? []).toEqual([]);
    });
  });

  it("opens Files on demand, preserves draft/scroll, and confirms before discarding unsaved docs", async () => {
    const { container } = renderSession(createSession({ association: worktreeAssociation("/dirty-wt") }));
    expect(mockedCommands.loadWorktreeChanges).not.toHaveBeenCalled();

    const composer = screen.getByTestId("local-chat-composer");
    fireEvent.change(composer, { target: { value: "keep this draft" } });
    const conversation = screen.getByTestId("chat-messages-scroll");
    Object.defineProperties(conversation, { scrollHeight: { configurable: true, value: 1000 }, clientHeight: { configurable: true, value: 500 } });
    conversation.scrollTop = 500;
    fireEvent.scroll(conversation);
    fireEvent.wheel(conversation, { deltaY: -100 });
    conversation.scrollTop = 123;
    fireEvent.scroll(conversation);

    firePaneControl("Files");
    await screen.findByText("No file open.");
    expect(screen.getByRole("region", { name: "Files" })).toHaveAttribute("data-chat-area", "files");

    act(() => {
      useDocumentStore.setState({
        workspaces: {
          "/dirty-wt": {
            order: ["a.txt"],
            active: "a.txt",
            documents: {
              "a.txt": {
                path: "a.txt", disk: { kind: "text", contents: "disk", revision: "r1" }, draft: "draft",
                seed: 0, conflict: null, saving: false, saveError: null, loadToken: 1,
              },
            },
          },
        },
      });
    });

    firePaneControl("Files");
    expect(await screen.findByRole("dialog", { name: "Unsaved changes" })).toHaveTextContent("a.txt has unsaved changes.");
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("dialog")).toBeNull();

    firePaneControl("Files");
    fireEvent.click(await screen.findByRole("button", { name: "Discard" }));
    endPanelMotion();

    expect(screen.getByTestId("local-chat-composer")).toBe(composer);
    expect(composer).toHaveValue("keep this draft");
    expect(conversation.scrollTop).toBe(123);
    expect(container.contains(conversation)).toBe(true);
    expect(useDocumentStore.getState().workspaces["/dirty-wt"]?.documents["a.txt"]).toBeUndefined();
  });

  it("saves a normalized manual title and protects it from regeneration", async () => {
    const user = userEvent.setup();
    renderSession(createSession({
      title: "Generated Title",
      titleStatus: "generated",
      messages: [{ kind: "user", text: "Keep this conversation title", timestamp: "2026-01-01T00:00:00Z" }],
    }), true);

    await user.click(screen.getByRole("button", { name: "Rename chat: Generated Title" }));
    const input = screen.getByRole("textbox", { name: "Chat title" });
    await user.clear(input);
    await user.type(input, "  Manual   conversation title  ");
    await user.click(screen.getByRole("button", { name: "Save chat title" }));

    await waitFor(() => {
      expect(useChatStore.getState().sessions["test-session"]).toMatchObject({
        title: "Manual conversation title",
        titleStatus: "manual",
      });
    });
    expect(loadPersistedLocalChatSession("test-session")).toMatchObject({
      title: "Manual conversation title",
      titleStatus: "manual",
    });

    await clickPaneControl(user, "Regenerate chat title");
    expect(mockedCommands.inferLocalChatSessionTitle).not.toHaveBeenCalled();
  });

  it.each(["local:acp:archive", "local:acp:writer"])("starts a chat with the selected agent %s", async (providerId) => {
    const user = userEvent.setup();
    renderSession(createSession(), true);

    chooseDropdownValue(await findComposerPicker("local-chat-provider-picker"), providerId);
    await user.type(screen.getByTestId("local-chat-composer"), "Start");
    await user.click(screen.getByTitle("Start session"));

    await waitFor(() => {
      expect(mockedCommands.createLocalChatSession.mock.calls[0]?.[0]).toMatchObject({
        harness: "acp", provider_id: providerId, initial_prompt: "Start",
      });
    });
    expect(loadPersistedLocalChatSession("test-session")).toMatchObject({ providerId });
  });

  it("resumes the saved agent even when another provider is the default", async () => {
    const user = userEvent.setup();
    renderSession(createSession({
      harness: "acp",
      providerId: "local:acp:writer",
      providerResumeId: "saved-session",
      messages: [{ kind: "user", text: "Start", timestamp: "2024-01-01T12:00:00Z" }],
    }), true);

    expect(await findComposerPicker("local-chat-provider-picker")).toBeDisabled();
    await user.type(screen.getByTestId("local-chat-composer"), "Continue");
    await user.click(screen.getByTitle("Resume session"));

    await waitFor(() => {
      expect(mockedCommands.createLocalChatSession.mock.calls[0]?.[0]).toMatchObject({
        harness: "acp",
        provider_id: "local:acp:writer",
        provider_resume_id: "saved-session",
        initial_prompt: "Continue",
      });
    });
  });

  it("persists selected model changes and sends the model when starting", async () => {
    const user = userEvent.setup();
    renderSession(createSession(), true);
    chooseDropdownValue(await findComposerPicker("local-chat-model-picker"), "opus");
    await user.type(screen.getByTestId("local-chat-composer"), "Start");
    await user.click(screen.getByTitle("Start session"));

    await waitFor(() => {
      expect(mockedCommands.createLocalChatSession).toHaveBeenCalledWith(
        expect.objectContaining({
          harness: "claude",
          working_dir: "/test/project",
          initial_prompt: "Start",
          model_id: "opus",
          permission_mode: "default",
        })
      );
    });
    expect(required(useChatStore.getState().sessions["test-session"]).selectedModelId).toBe("opus");
  });

  it("closes the backend before clearing an active session", async () => {
    const user = userEvent.setup();
    renderSession(createSession({
      backendSessionId: "claude-abc",
      lifecycle: "streaming",
      messages: [{ kind: "user", text: "Hello", timestamp: "2024-01-01T12:00:00Z" }],
    }), true);

    await clickPaneControl(user, "Clear messages");
    await waitFor(() => {
      expect(mockedCommands.closeLocalChatSession).toHaveBeenCalledWith("claude-abc");
      expect(required(useChatStore.getState().sessions["test-session"]).messages).toHaveLength(0);
    });
  });

  it("disables ordinary composer sends while a user question is pending", () => {
    const questions = [{ question: "Proceed?", header: "Confirm", options: [{ label: "Yes", description: "Continue" }], multi_select: false }];
    renderSession(createSession({
      backendSessionId: "claude-abc",
      lifecycle: "streaming",
      messages: [{
        kind: "user_question", requestId: "req-1", toolUseId: "tool-1",
        questions, originalQuestions: questions, status: "pending", timestamp: "2026-07-14T00:00:00Z",
      }],
    }), true);

    expect(screen.getByPlaceholderText("Answer the question above to continue...")).toBeEnabled();
    expect(screen.getByRole("button", { name: "Send answer" })).toBeDisabled();
  });

  it("keeps the unsent draft when the pane remounts its chat", () => {
    const { rerender } = renderSession(createSession(), true);
    const composer = screen.getByTestId("local-chat-composer");
    fireEvent.change(composer, { target: { value: "unsent draft" } });
    rerender(<ChatWindow key="remounted" sessionId="test-session" />);
    expect(screen.getByTestId("local-chat-composer")).toHaveValue("unsent draft");
  });
});
