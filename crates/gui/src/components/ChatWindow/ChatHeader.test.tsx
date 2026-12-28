import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { ChatHeader } from "./ChatHeader";
import { WorkspaceChromeContext } from "./WorkspaceChromeContext";
import type { ChatAttention, ChatAttentionState } from "../../utils/chatAttention";

const attention = (state: ChatAttentionState, reason: string | null = null): ChatAttention => ({ state, reason, since: null });

function renderHeader(overrides: Record<string, unknown> = {}) {
  const props = {
    label: "Test Chat", attention: attention("idle"), isClosing: false,
    canStopGeneration: false, onClearMessages: vi.fn(), onStopGeneration: vi.fn(), ...overrides,
  };
  return { props, ...render(<ChatHeader {...props} />) };
}
const openPaneMenu = () => fireEvent.click(screen.getByRole("button", { name: "More pane actions" }));
const menuItem = (name: string) => screen.getByRole("menuitem", { name });

describe("ChatHeader", () => {
  it("renders label, neutral project fallback, and project move chip/menu", () => {
    const onMoveChat = vi.fn();
    const { rerender, props } = renderHeader({ label: "My Chat" });
    expect(screen.getByText("My Chat")).toBeInTheDocument();
    expect(screen.getByRole("note", { name: "Project: Unknown project" })).toHaveTextContent("Unknown project");

    rerender(<ChatHeader {...props} projectLabel="harbor" />);
    expect(screen.getByTestId("local-chat-project-context").tagName).toBe("SPAN");

    rerender(<ChatHeader {...props} projectLabel="harbor" onMoveChat={onMoveChat} />);
    fireEvent.click(screen.getByRole("button", { name: "Project: harbor. Move to another project" }));
    openPaneMenu(); fireEvent.click(menuItem("Move to project…"));
    expect(onMoveChat).toHaveBeenCalledTimes(2);
  });

  it("handles title rename normalization, Esc focus return, blank rejection, and regeneration state", async () => {
    const onTitleSave = vi.fn().mockResolvedValue(undefined);
    const onTitleRegenerate = vi.fn();
    const composer = document.createElement("textarea");
    document.body.appendChild(composer); composer.focus();

    const { rerender, props } = renderHeader({ label: "Old title", onTitleSave, onTitleRegenerate });
    fireEvent.click(screen.getByRole("button", { name: "Rename chat: Old title" }));
    const input = screen.getByRole("textbox", { name: "Chat title" });
    expect(input.closest("[data-owns-escape]")).not.toBeNull();
    fireEvent.change(input, { target: { value: "   " } });
    fireEvent.click(screen.getByRole("button", { name: "Save chat title" }));
    expect(screen.getByRole("alert")).toHaveTextContent("Chat title cannot be empty.");
    fireEvent.keyDown(input, { key: "Escape" });
    expect(composer).toHaveFocus(); composer.remove();
    expect(onTitleSave).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Rename chat: Old title" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Chat title" }), { target: { value: "  New   title  " } });
    fireEvent.keyDown(screen.getByRole("textbox", { name: "Chat title" }), { key: "Enter" });
    await waitFor(() => { expect(onTitleSave).toHaveBeenCalledWith("New title"); });

    openPaneMenu(); fireEvent.click(menuItem("Regenerate chat title"));
    expect(onTitleRegenerate).toHaveBeenCalledTimes(1);

    rerender(<ChatHeader {...props} isTitleRegenerating />);
    expect(screen.getByRole("status", { name: "Regenerating chat title" }).querySelector("svg.animate-spin")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Rename chat: Old title" })).toBeDisabled();
    openPaneMenu(); expect(menuItem("Regenerating chat title")).toBeDisabled();
  });

  it.each([
    ["error", null, "err", "Error", "Error"],
    ["blocked", "Allow Bash?", "accent", "Needs an answer: Allow Bash?", "Allow Bash?"],
    ["needs-you", "Asked you something", "accent", "Needs you: Asked you something", "Asked you something"],
    ["running", null, "ok", null, null],
    ["your-turn", null, "mute", null, null],
    ["closed", null, "hollow", null, null],
  ] as const)("renders %s attention state", (state, reason, tone, imgName, reasonText) => {
    renderHeader({ attention: attention(state, reason) });
    const dot = imgName ? screen.getByRole("img", { name: imgName }) : screen.getByTestId("chat-attention-dot");
    expect(dot).toHaveAttribute("data-tone", tone);
    if (reasonText) expect(screen.getByTestId("chat-attention-reason")).toHaveTextContent(reasonText);
    else expect(screen.queryByTestId("chat-attention-reason")).not.toBeInTheDocument();
  });

  it("wires stop, clear, start-fresh, close-panel actions and omits workspace controls", () => {
    const onClearMessages = vi.fn(), onStopGeneration = vi.fn(), onStartFresh = vi.fn(), onClosePanel = vi.fn();
    const { rerender, props } = renderHeader({ onClearMessages, onStopGeneration });
    expect(screen.queryByTestId("chat-attention-dot")).not.toBeInTheDocument();
    expect(screen.getAllByRole("button")).toHaveLength(2);
    expect(screen.queryByRole("button", { name: "Stop generation" })).not.toBeInTheDocument();

    rerender(<ChatHeader {...props} canStopGeneration onStartFresh={onStartFresh} onClosePanel={onClosePanel} />);
    expect(screen.getAllByRole("button")).toHaveLength(4);
    const stop = screen.getByTestId("local-chat-stop-generation");
    expect(stop.className).toContain("danger");
    fireEvent.click(stop); expect(onStopGeneration).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "Close chat panel" })); expect(onClosePanel).toHaveBeenCalledTimes(1);

    openPaneMenu();
    for (const removed of ["Toggle chat history", "Widen chat panel", "Collapse chat panel", "Split chat pane", "Keep only this pane", "Close this pane"]) {
      expect(screen.queryByRole("menuitem", { name: removed })).not.toBeInTheDocument();
    }
    const clear = menuItem("Clear messages");
    expect(clear).toHaveClass("danger");
    expect(clear.parentElement?.querySelector('[role="separator"]')).not.toBeNull();
    fireEvent.click(clear); expect(onClearMessages).toHaveBeenCalledTimes(1);
    openPaneMenu(); fireEvent.click(menuItem("Start fresh local chat")); expect(onStartFresh).toHaveBeenCalledTimes(1);

    rerender(<ChatHeader {...props} isClosing />);
    openPaneMenu(); expect(menuItem("Clear messages")).toBeDisabled();
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(screen.getByRole("button", { name: "More pane actions" })).toHaveFocus();
  });

  it("opens the branch's review, and says when it is opening; a chat without a branch has no such control", () => {
    const review = { branch: "vertebrae-e6ecb293", open: vi.fn(), opening: false, error: null };
    const { rerender, props } = renderHeader({ review, filesAvailable: true });
    const button = screen.getByRole("button", { name: "Open review" });
    expect(button).toHaveAttribute("title", "Open the review of vertebrae-e6ecb293");
    fireEvent.click(button);
    expect(review.open).toHaveBeenCalledOnce();
    openPaneMenu();
    expect(screen.queryByRole("menuitem", { name: /changes/i })).toBeNull();
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });

    rerender(<ChatHeader {...props} review={{ ...review, opening: true }} />);
    expect(screen.getByRole("button", { name: "Opening the review" })).toBeInTheDocument();
    rerender(<ChatHeader {...props} review={null} />);
    expect(screen.queryByTestId("local-chat-open-review")).toBeNull();
  });

  it("manages side section toggles and compact workspace chrome menu items", () => {
    const onToggleSection = vi.fn();
    const { rerender, props } = renderHeader({ onToggleSection, filesAvailable: true, backgroundAvailable: true });
    expect(screen.queryByTestId("local-chat-view-files")).toBeNull();
    openPaneMenu(); fireEvent.click(menuItem("Files")); expect(onToggleSection).toHaveBeenLastCalledWith("files");
    openPaneMenu(); fireEvent.click(menuItem("Discussions")); expect(onToggleSection).toHaveBeenLastCalledWith("discussions");

    rerender(<ChatHeader {...props} backgroundRunning={2} />);
    expect(screen.getByRole("button", { name: "Background tasks, 2 running" })).toHaveAttribute("aria-expanded", "false");

    rerender(<ChatHeader {...props} sideSection="files" backgroundRunning={2} />);
    expect(screen.getByTestId("local-chat-view-files")).toHaveAttribute("aria-pressed", "true");
    expect(screen.queryByRole("button", { name: "Background tasks, 2 running" })).toBeNull();

    rerender(<ChatHeader {...props} filesAvailable={false} />);
    openPaneMenu(); expect(screen.queryByRole("menuitem", { name: "Discussions" })).toBeNull();

    const chrome = { expanded: false, historyVisible: true, onToggleExpanded: vi.fn(), onToggleHistory: vi.fn() };
    rerender(<WorkspaceChromeContext.Provider value={chrome}><ChatHeader {...props} /></WorkspaceChromeContext.Provider>);
    openPaneMenu(); fireEvent.click(menuItem("Chat history")); expect(chrome.onToggleHistory).toHaveBeenCalledTimes(1);
    openPaneMenu(); fireEvent.click(menuItem("Expand chat workspace")); expect(chrome.onToggleExpanded).toHaveBeenCalledTimes(1);

    rerender(<WorkspaceChromeContext.Provider value={{ ...chrome, expanded: true }}><ChatHeader {...props} /></WorkspaceChromeContext.Provider>);
    openPaneMenu(); expect(screen.queryByRole("menuitem", { name: "Chat history" })).toBeNull();
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    expect(screen.getByRole("button", { name: "Chat history" })).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(screen.getByRole("button", { name: "Collapse chat workspace" }));
    expect(chrome.onToggleExpanded).toHaveBeenCalledTimes(2);

    rerender(<WorkspaceChromeContext.Provider value={{ ...chrome, expanded: true, historyVisible: false }}><ChatHeader {...props} /></WorkspaceChromeContext.Provider>);
    expect(screen.getByRole("button", { name: "Chat history" })).toHaveAttribute("aria-pressed", "false");
  });
});
