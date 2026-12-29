import { required } from "../../test/required";
import { clearPersistedLocalChatSessions, listPersistedLocalChatSessions, loadPersistedLocalChatSession } from "../../query/localChatPersistence";
import { EMPTY_WORKSPACE } from "../../chat/chatWorkspace";
import { describe, expect, it, beforeEach, vi } from "vitest";
import { act, render, screen, fireEvent, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { CommentEditor } from "../thread/toolChange/CommentEditor";
import { unplacedDraft } from "../../dictation/drafts";
import { FloatingChatLauncher } from "./FloatingChatLauncher";
import { TOGGLE_CHAT_SHORTCUT, presentChatShortcut, shortcutText } from "./chatShortcuts";
import { useChatStore, type ChatSession } from "../../stores/chatStore";

const mockGetCurrentProjectPath = vi.fn();
const mockGetMainChatWorktree = vi.fn();
vi.mock("../../bindings", () => ({
  commands: {
    getMainChatWorktree: (path: string) => mockGetMainChatWorktree(path),
    getCurrentProjectPath: (...args: unknown[]) => mockGetCurrentProjectPath(...args),
  },
}));

const COMMAND_J = { key: "j", code: "KeyJ", metaKey: true };
const OPTION = { key: "Alt", code: "AltLeft", altKey: true };

const comment = unplacedDraft({ id: "chat", chatId: null }, "comment");
function CommentHarness() {
  return (
    <CommentEditor
      label="Comment" draft={comment} submitLabel="Comment" testIdPrefix="comment"
      onSubmit={() => {}} onCancel={() => {}}
    />
  );
}

describe("FloatingChatLauncher", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockGetMainChatWorktree.mockResolvedValue(null);
    mockGetCurrentProjectPath.mockResolvedValue({ status: "ok", data: "/test/project" });
    window.localStorage.clear();
    clearPersistedLocalChatSessions();
    useChatStore.getState().reset();
  });

  it("renders Command+J pill, opens panel immediately on click, and associates main worktree", async () => {
    let resolvePath!: (v: { status: "ok"; data: string }) => void;
    mockGetCurrentProjectPath.mockReturnValueOnce(new Promise((r) => { resolvePath = r; }));
    mockGetMainChatWorktree.mockResolvedValueOnce({ path: "/test/project", branch: "trunk" });

    render(<FloatingChatLauncher />);
    const btn = screen.getByRole("button", { name: "Open project chat" });
    expect(btn).toHaveClass("hc-launch");
    expect([...btn.querySelectorAll("kbd.key")].map((key) => key.textContent)).toEqual(presentChatShortcut(TOGGLE_CHAT_SHORTCUT)?.keys);
    expect(btn).toHaveAttribute("title", `Open project chat (${shortcutText(TOGGLE_CHAT_SHORTCUT)})`);
    expect(btn).toHaveAttribute("aria-keyshortcuts", "Meta+J");
    fireEvent.click(btn);
    await waitFor(() => { expect(useChatStore.getState().panelOpen).toBe(true); });
    expect(screen.queryByRole("button", { name: "Open project chat" })).not.toBeInTheDocument();

    resolvePath({ status: "ok", data: "/test/feature" });
    await waitFor(() => { expect(useChatStore.getState().activeSessionId).toBeTruthy(); });
    const session = required(useChatStore.getState().sessions[required(useChatStore.getState().activeSessionId)]);
    expect(mockGetMainChatWorktree).toHaveBeenCalledWith("/test/feature");
    expect(session.association).toMatchObject({ worktreePath: "/test/project", branch: "trunk" });
    expect(loadPersistedLocalChatSession(session.id)?.association).toEqual(session.association);
  });

  it("opens fresh ephemeral chat when history exists and reopens active project chat with transcript", async () => {
    const user = userEvent.setup();
    const id = useChatStore.getState().openSession("Task Chat", "/test/project");
    useChatStore.getState().addMessage(id, { kind: "user", text: "still here", timestamp: "2026-01-01T00:00:00Z" });
    useChatStore.setState({ sessions: {}, activeSessionId: null, paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null }, panelOpen: false });

    const { unmount } = render(<FloatingChatLauncher />);
    await user.click(screen.getByRole("button", { name: "Open project chat" }));
    await waitFor(() => { expect(useChatStore.getState().activeSessionId).toBeTruthy(); });
    const freshId = required(useChatStore.getState().activeSessionId);
    expect(freshId).not.toBe(id);
    expect(listPersistedLocalChatSessions("/test/project").some((s) => s.id === freshId)).toBe(false);
    useChatStore.getState().addMessage(freshId, { kind: "user", text: "start", timestamp: "2026-01-02T00:00:00Z" });
    expect(listPersistedLocalChatSessions("/test/project").some((s) => s.id === freshId)).toBe(true);
    unmount();

    useChatStore.getState().setPanelOpen(false);
    render(<FloatingChatLauncher />);
    await user.click(screen.getByRole("button", { name: "Open project chat" }));
    await waitFor(() => { expect(useChatStore.getState().activeSessionId).toBe(freshId); });
  });

  it.each([
    ["other project while current succeeds", "/other/project", { status: "ok", data: "/test/project" }, false, "/test/project"],
    ["other project when lookup fails", "/other/project", { status: "error", error: { message: "no" } }, false, null],
    ["no-project empty chat when lookup fails", null, { status: "error", error: { message: "no" } }, true, null],
  ] as const)("session scoping: %s", async (_name, existingPath, lookup, shouldReuse, expectedPath) => {
    const user = userEvent.setup();
    mockGetCurrentProjectPath.mockResolvedValueOnce(lookup);
    const existing = useChatStore.getState().openSession("New Chat", existingPath);
    useChatStore.getState().setPanelOpen(false);
    render(<FloatingChatLauncher />);
    await user.click(screen.getByRole("button", { name: "Open project chat" }));
    await waitFor(() => { expect(useChatStore.getState().panelOpen).toBe(true); });
    const activeId = required(useChatStore.getState().activeSessionId);
    expect(activeId === existing).toBe(shouldReuse);
    expect(required(useChatStore.getState().sessions[activeId]).projectPath).toBe(expectedPath);
  });

  it("opens and hides the panel with an exact Command+J, ignoring key repeat", async () => {
    render(<FloatingChatLauncher />);
    expect(fireEvent.keyDown(window, { ...COMMAND_J, repeat: true })).toBe(false);
    expect(useChatStore.getState().panelOpen).toBe(false);

    expect(fireEvent.keyDown(window, COMMAND_J)).toBe(false);
    await waitFor(() => { expect(useChatStore.getState().panelOpen).toBe(true); });
    fireEvent.keyDown(window, { ...COMMAND_J, repeat: true });
    expect(useChatStore.getState().panelOpen).toBe(true);

    fireEvent.keyDown(window, COMMAND_J);
    expect(useChatStore.getState().panelOpen).toBe(false);
  });

  it.each([
    ["J alone", { metaKey: false }],
    ["Command+Shift+J", { key: "J", shiftKey: true }],
    ["Command+Control+J", { ctrlKey: true }],
    ["Command+Option+J", { key: "∆", altKey: true }],
    ["Command+Option+Shift+J", { key: "Ô", altKey: true, shiftKey: true }],
    ["an input method composing", { isComposing: true }],
    ["Command+H on Dvorak", { key: "h" }],
  ])("leaves %s alone", (_name, keys) => {
    render(<FloatingChatLauncher />);
    expect(fireEvent.keyDown(window, { ...COMMAND_J, ...keys })).toBe(true);
    expect(useChatStore.getState().panelOpen).toBe(false);
  });

  it("does nothing on double Option", () => {
    render(<FloatingChatLauncher />);
    for (const panelOpen of [false, true]) {
      act(() => { useChatStore.getState().setPanelOpen(panelOpen); });
      for (let tap = 0; tap < 2; tap++) {
        fireEvent.keyDown(window, OPTION);
        fireEvent.keyUp(window, OPTION);
      }
      expect(useChatStore.getState().panelOpen).toBe(panelOpen);
    }
  });

  it("keeps the panel, focus and draft of a comment through rapid Option+Left/Right", async () => {
    const user = userEvent.setup();
    useChatStore.getState().setPanelOpen(true);
    render(<><FloatingChatLauncher /><CommentHarness /></>);
    const editor = screen.getByRole("textbox", { name: "Comment" });
    await user.type(editor, "an unsent comment");

    const arrow = (key: string) => {
      expect(fireEvent.keyDown(editor, { key, code: key, altKey: true })).toBe(true);
      fireEvent.keyUp(editor, { key, code: key, altKey: true });
    };
    for (const key of ["ArrowLeft", "ArrowRight", "ArrowLeft", "ArrowRight"]) {
      expect(fireEvent.keyDown(editor, OPTION)).toBe(true);
      arrow(key);
      fireEvent.keyUp(editor, OPTION);
    }
    fireEvent.keyDown(editor, OPTION);
    arrow("ArrowLeft");
    arrow("ArrowRight");
    fireEvent.keyUp(editor, OPTION);

    expect(useChatStore.getState().panelOpen).toBe(true);
    expect(editor).toHaveFocus();
    expect(editor).toHaveValue("an unsent comment");
  });

  it("toggles from a control that stops key events", () => {
    useChatStore.getState().setPanelOpen(true);
    render(<><FloatingChatLauncher /><input aria-label="Field" onKeyDown={(e) => { e.nativeEvent.stopImmediatePropagation(); }} /></>);
    fireEvent.keyDown(screen.getByLabelText("Field"), COMMAND_J);
    expect(useChatStore.getState().panelOpen).toBe(false);
  });

  it("shows running glow (excluding discussions) and attention dot/count", () => {
    const chat = (id: string, extra: Partial<ChatSession> = {}): ChatSession => ({
      id, label: id, messages: [{ kind: "user", text: "Go", timestamp: "2026-11-22T10:00:00.000Z" }],
      status: "open", harness: "claude", backendSessionId: null, providerResumeId: null, lifecycle: "idle", ...extra,
    });
    const put = (...sessions: ChatSession[]) => { act(() => { useChatStore.setState({ sessions: Object.fromEntries(sessions.map((s) => [s.id, s])) }); }); };

    render(<FloatingChatLauncher />);
    const launcher = screen.getByTestId("local-chat-launcher");
    expect(launcher).not.toHaveAttribute("data-running");
    expect(screen.queryByTestId("local-chat-launcher-attention")).not.toBeInTheDocument();

    put(chat("d", { lifecycle: "streaming", discussion: {} as never }));
    expect(launcher).not.toHaveAttribute("data-running");

    put(chat("a", { lifecycle: "error" }), chat("b", { lifecycle: "streaming" }));
    expect(screen.getByRole("button", { name: "Open project chat, 1 need you" })).toHaveAttribute("data-running", "true");
    expect(screen.getByTestId("local-chat-launcher-attention")).toBeInTheDocument();
  });
});
