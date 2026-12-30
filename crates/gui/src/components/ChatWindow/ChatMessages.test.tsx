import { required } from "../../test/required";
import { usePreferencesStore } from "../../stores/preferencesStore";
import { useUIStore } from "../../stores/uiStore";
import type { ComponentProps } from "react";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { ChatMessages } from "./ChatMessages";
import { useChatStore, type ChatMessage } from "../../stores/chatStore";
import { CHAT_HELP_SHORTCUT, presentChatShortcut } from "./chatShortcuts";

const { markdownRenderSpy } = vi.hoisted(() => ({ markdownRenderSpy: vi.fn() }));

vi.mock("react-markdown", async () => {
  const actual = await vi.importActual<typeof import("react-markdown")>("react-markdown");
  const Markdown = actual.default;
  return { ...actual, default: (props: ComponentProps<typeof Markdown>) => { markdownRenderSpy(props.children); return <Markdown {...props} />; } };
});

Element.prototype.scrollIntoView = vi.fn();
const defaultProps = (overrides: Record<string, unknown> = {}) => ({
  sessionId: "test-session", messages: [] as ChatMessage[], assistantLabel: "Claude",
  isEmpty: true, isActive: false, isWaiting: false, activityLabel: null, streamingAssistant: null, ...overrides,
});
const renderChatMessages = (overrides?: Record<string, unknown>) => render(<ChatMessages {...defaultProps(overrides)} />);

function selectText(node: Text, start: number, end: number) {
  const range = document.createRange(); range.setStart(node, start); range.setEnd(node, end);
  Object.defineProperty(range, "getBoundingClientRect", { value: () => ({ bottom: 24, left: 32 }) });
  const sel = required(window.getSelection()); sel.removeAllRanges(); sel.addRange(range);
  return sel;
}

describe("ChatMessages", () => {
  beforeEach(() => { vi.clearAllMocks(); useUIStore.getState().resetEntityPanel(); usePreferencesStore.setState({ thinkingIndicatorStyle: "shimmer" }); });

  it("shows empty state, shortcut hint, grayscale icon, and entity link copy/open", async () => {
    const user = userEvent.setup();
    const writeText = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
    const { unmount } = renderChatMessages();
    expect(screen.getByText("Create, edit, and delete tasks, steps, and workflows")).toBeInTheDocument();
    const shortcut = presentChatShortcut(CHAT_HELP_SHORTCUT, navigator.platform);
    const hint = screen.getByTestId("chat-help-shortcut-hint");
    expect(hint).toHaveAccessibleName(`Press ${shortcut?.ariaLabel} to show keyboard shortcuts`);
    expect([...hint.querySelectorAll("kbd")].map((k) => k.textContent)).toEqual(shortcut?.keys);
    expect(screen.getByTestId("chat-empty-state-icon")).toHaveAttribute("data-chat-icon-tone", "grayscale");
    unmount();

    const id = "860cde1b-9093-42ff-a19d-7453f3b7891b";
    for (const type of ["ticket", "task", "epic"] as const) {
      useUIStore.getState().resetEntityPanel();
      writeText.mockClear();
      const v = renderChatMessages({ messages: [{ kind: "assistant", text: `[Review this ${type}](vtb://${type}/${id})`, timestamp: "2024-01-01T12:00:00Z" }], isEmpty: false });
      const link = screen.getByRole("link", { name: `Open ${type} ${id}` });
      expect(screen.getByTestId("vtb-entity-level-mark")).toHaveAttribute("data-level", type);
      await user.click(screen.getByRole("button", { name: `Copy full ${type} ID` }));
      expect(writeText).toHaveBeenCalledExactlyOnceWith(id);
      expect(useUIStore.getState().project.selection).toBeNull();
      await user.click(link);
      expect(useUIStore.getState().project.selection).toEqual({ type: "task", taskId: id, target: { kind: "unavailable" } });
      v.unmount();
    }
  });

  it("shows comment pill only for unpressed assistant selections and saves comments", () => {
    vi.useFakeTimers({ toFake: ["setTimeout"] });
    const onAddComment = vi.fn();
    const messages: ChatMessage[] = [
      { kind: "user", text: "User phrase.", timestamp: "2024-01-01T12:00:00Z" },
      { kind: "assistant", itemId: "a42", text: "Read this carefully, then update the parser.", timestamp: "2024-01-01T12:00:01Z" },
    ];
    const { container } = renderChatMessages({ messages, isEmpty: false, onAddComment });
    const resp = required(container.querySelector('[data-local-chat-assistant-item-id="a42"]'));
    const assistantText = required(resp.querySelector("p")).firstChild as Text;
    const userText = required(container.querySelector(".evrow--user p")).firstChild as Text;
    const scrollEl = screen.getByTestId("chat-messages-scroll");

    // User text selection does not show comment pill
    const sel = selectText(userText, 0, 4);
    fireEvent(document, new Event("selectionchange")); fireEvent.mouseUp(scrollEl);
    expect(screen.queryByRole("button", { name: "Add comment" })).toBeNull();

    // Active pointer press hides pill until release
    fireEvent.pointerDown(required(assistantText.parentElement), { button: 0 });
    selectText(assistantText, 10, 19);
    fireEvent(document, new Event("selectionchange"));
    expect(screen.queryByRole("button", { name: "Add comment" })).toBeNull();
    fireEvent.pointerUp(scrollEl, { button: 0 }); act(() => { vi.runOnlyPendingTimers(); });

    fireEvent.click(screen.getByRole("button", { name: "Add comment" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Comment on selected text" }), { target: { value: "Explain wording." } });
    fireEvent.click(screen.getByTestId("local-chat-save-comment"));
    expect(onAddComment).toHaveBeenCalledWith(
      { responseId: "a42", itemId: "a42", quote: "carefully", contextBefore: "Read this ", contextAfter: ", then update the parser." },
      "Explain wording."
    );
    sel.removeAllRanges();
    vi.useRealTimers();
  });

  it("preserves tool expansion when conversation segmentation remounts the row", () => {
    const tail = "PRESERVED-AFTER-REMOUNT";
    const toolMessages: ChatMessage[] = [
      { kind: "tool_call", toolName: "Read", toolId: "tool-stable", input: "{}", timestamp: "2024-01-01T12:00:01Z" },
      { kind: "tool_result", toolId: "tool-stable", result: `${"line\n".repeat(800)}${tail}`, isError: false, timestamp: "2024-01-01T12:00:02Z" },
    ];
    const { rerender } = renderChatMessages({ messages: toolMessages, isEmpty: false });
    fireEvent.click(screen.getByRole("button", { name: /1 call for/ }));
    fireEvent.click(screen.getByRole("button", { name: /Raw arguments/ }));
    expect(screen.getByText((t) => t.endsWith(tail))).toBeInTheDocument();

    rerender(<ChatMessages {...defaultProps({
      messages: [
        { kind: "user", text: "Before", timestamp: "2024-01-01T12:00:00Z" },
        { kind: "permission_request", requestId: "r1", toolName: "Bash", message: "Allow?", input: undefined, timestamp: "2024-01-01T12:00:00Z" },
        ...toolMessages,
      ],
      isEmpty: false,
    })} />);
    expect(screen.getByText((t) => t.endsWith(tail))).toBeInTheDocument();
    expect(screen.queryByTestId("bounded-content-preview")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Raw arguments/ })).toHaveAttribute("aria-expanded", "true");
  });

  it("keeps historical rows mounted across streaming deltas and finalizes to one row", () => {
    const messages: ChatMessage[] = [{ kind: "assistant", text: "Finalized history", timestamp: "2024-01-01T12:00:00Z" }];
    const { rerender } = renderChatMessages({ messages, isEmpty: false, streamingAssistant: { text: "First draft", timestamp: "2024-01-01T12:00:01Z" } });
    const historicalRow = screen.getByText("Finalized history").closest(".evrow--agent");
    markdownRenderSpy.mockClear();

    rerender(<ChatMessages {...defaultProps({ messages, isEmpty: false, streamingAssistant: { text: "Second draft", timestamp: "2024-01-01T12:00:01Z" } })} />);
    expect(screen.getByText("Finalized history").closest(".evrow--agent")).toBe(historicalRow);
    expect(markdownRenderSpy.mock.calls.filter(([t]) => t === "Finalized history")).toHaveLength(0);
    expect(screen.getByTestId("chat-streaming-tail")).toHaveTextContent("Second draft");

    rerender(<ChatMessages {...defaultProps({
      messages: [...messages, { kind: "assistant", text: "Second draft", timestamp: "2024-01-01T12:00:01Z", isPartial: false }],
      isEmpty: false, streamingAssistant: null,
    })} />);
    expect(screen.queryByTestId("chat-streaming-tail")).not.toBeInTheDocument();
    expect(screen.getAllByText("Second draft")).toHaveLength(1);
    expect(document.querySelector(".ev-cursor")).not.toBeInTheDocument();
  });

  it("typesets math when a live reply completes and again when history reloads", async () => {
    const text = "So\n\\[\ny=f_\\theta(x)\n\\]\nwith \\(x^2\\).";
    const timestamp = "2024-01-01T12:00:01Z";
    const math = () => screen.queryAllByRole("math").map((el) => el.getAttribute("aria-label"));
    const { rerender, unmount } = renderChatMessages({ isEmpty: false, streamingAssistant: { text: text.slice(0, 12), timestamp } });
    rerender(<ChatMessages {...defaultProps({ isEmpty: false, streamingAssistant: { text, timestamp } })} />);
    expect(screen.getByTestId("chat-streaming-tail").querySelector(".evprose")?.textContent).toBe(text);
    const messages: ChatMessage[] = [{ kind: "assistant", text, timestamp, isPartial: false }];
    rerender(<ChatMessages {...defaultProps({ messages, isEmpty: false })} />);
    await screen.findAllByRole("math");
    expect(math()).toEqual(["y=f_\\theta(x)", "x^2"]);
    unmount();

    renderChatMessages({ messages: JSON.parse(JSON.stringify(messages)) as ChatMessage[], isEmpty: false });
    expect(math()).toEqual(["y=f_\\theta(x)", "x^2"]);
  });

  it("shows loading states, keeps prepend anchor through live messages, and retries history", async () => {
    let resolveLoad: ((applied: boolean) => void) | undefined;
    const onLoadOlderMessages = vi.fn(() => new Promise<boolean>((r) => { resolveLoad = r; }));
    const { rerender, unmount } = renderChatMessages({ isLoadingInitialHistory: true, onLoadOlderMessages });
    expect(screen.getByText("Loading conversation history…")).toHaveAttribute("role", "status");
    rerender(<ChatMessages {...defaultProps({ hasOlderMessages: true, isLoadingOlderMessages: true, onLoadOlderMessages })} />);
    expect(screen.getByText("Loading older messages…")).toHaveAttribute("role", "status");
    unmount();

    const newest: ChatMessage = { kind: "assistant", text: "Newest", timestamp: "2024-01-01T00:00:02Z" };
    const live: ChatMessage = { kind: "assistant", text: "Live", timestamp: "2024-01-01T00:00:03Z" };
    const v = renderChatMessages({ messages: [newest], isEmpty: false, hasOlderMessages: true, onLoadOlderMessages });
    const container = screen.getByTestId("chat-messages-scroll");
    Object.defineProperties(container, { clientHeight: { configurable: true, value: 100 }, scrollHeight: { configurable: true, value: 400 } });
    container.scrollTop = 300; fireEvent.scroll(container);
    container.scrollTop = 150; fireEvent.scroll(container);
    Object.defineProperty(container, "scrollHeight", { configurable: true, value: 450 });
    v.rerender(<ChatMessages {...defaultProps({ messages: [newest, live], isEmpty: false, hasOlderMessages: true, isLoadingOlderMessages: true, onLoadOlderMessages })} />);
    expect(container.scrollTop).toBe(150);

    Object.defineProperty(screen.getByText("Loading older messages…"), "offsetHeight", { value: 32 });
    Object.defineProperty(container, "scrollHeight", { configurable: true, value: 482 });
    fireEvent.scroll(container);

    Object.defineProperty(container, "scrollHeight", { configurable: true, value: 650 });
    v.rerender(<ChatMessages {...defaultProps({ messages: [{ kind: "user", text: "Older", timestamp: "2024-01-01T00:00:01Z" }, newest, live], isEmpty: false, onLoadOlderMessages })} />);
    expect(container.scrollTop).toBe(350);
    await act(async () => resolveLoad?.(true));

    const retry = vi.spyOn(useChatStore.getState(), "refreshProviderThreadSession").mockImplementation(() => {});
    try {
      v.rerender(<ChatMessages {...defaultProps({ replayError: "History preparation failed" })} />);
      fireEvent.click(screen.getByRole("button", { name: "Retry history" }));
      expect(retry).toHaveBeenCalledExactlyOnceWith("test-session");
    } finally { retry.mockRestore(); }
  });
});
