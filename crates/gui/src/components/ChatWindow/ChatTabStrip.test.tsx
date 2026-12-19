import { required } from "../../test/required";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { useChatStore, type ChatSession } from "../../stores/chatStore";
import { moveEntryBefore, type ChatPane } from "../../chat/chatWorkspace";
import { ChatTabStrip, type ChatTabStripProps } from "./ChatTabStrip";
import { useChatTabs } from "./useChatTabs";

const seed = (ids: string[]) => {
  useChatStore.setState({
    sessions: Object.fromEntries(ids.map((id) => [id, {
      id, label: id, title: `Chat ${id}`, messages: [], status: "open",
      harness: "claude", backendSessionId: null, providerResumeId: null,
    } as ChatSession])),
  });
  return ids.map((id): ChatPane => ({ id: `e-${id}`, sessionId: id }));
};

type Handlers = Pick<ChatTabStripProps, "onEnterChat" | "onClose" | "onMoveBefore" | "onFreshChat" | "onToggleExpanded" | "onToggleHistory" | "onNextNeedingYou">;
const handlers = (): Handlers => ({
  onEnterChat: vi.fn(), onClose: vi.fn(), onMoveBefore: vi.fn(), onFreshChat: vi.fn(),
  onToggleExpanded: vi.fn(), onToggleHistory: vi.fn(), onNextNeedingYou: vi.fn(),
});

function Strip({ initial, props = {}, spies = handlers() }: { initial: ChatPane[]; props?: Partial<ChatTabStripProps>; spies?: Handlers }) {
  const [order, setOrder] = useState(initial);
  const [activeId, setActiveId] = useState(initial[0]?.id ?? null);
  const tabs = useChatTabs(order, undefined);
  return (
    <ChatTabStrip tabs={tabs} activeId={activeId} expanded needingYou={[]} historyVisible onSelect={setActiveId} {...spies}
      onClose={(id) => { spies.onClose(id); setOrder((c) => c.filter((p) => p.id !== id)); }}
      onMoveBefore={(id, beforeId) => { spies.onMoveBefore(id, beforeId); setOrder((c) => moveEntryBefore({ order: c, activeId }, id, beforeId).order); }}
      {...props} />
  );
}

const tabs = () => screen.getAllByRole("tab");
const selected = () => tabs().find((t) => t.getAttribute("aria-selected") === "true");
const layoutTabs = () => { tabs().forEach((t, i) => { t.getBoundingClientRect = () => ({ left: i * 100, width: 100 }) as DOMRect; }); };

beforeEach(() => { useChatStore.setState({ sessions: {} }); });

describe("ChatTabStrip", () => {
  it("exposes tablist with single tab stop, arrow/Home/End wrapping, and ignores modified arrows", () => {
    render(<Strip initial={seed(["a", "b", "c"])} />);
    expect(screen.getByRole("tablist", { name: "Open chats" })).toBeVisible();
    expect(tabs().map((t) => t.getAttribute("tabindex"))).toEqual(["0", "-1", "-1"]);
    expect(tabs()[0]).toHaveAttribute("aria-controls", "chat-tabpanel-e-a");
    expect(tabs()[1]).not.toHaveAttribute("aria-controls");
    expect(screen.queryByRole("group", { name: "Layout" })).toBeNull();

    act(() => { required(tabs()[0]).focus(); });
    fireEvent.keyDown(required(tabs()[0]), { key: "ArrowRight", metaKey: true, altKey: true, shiftKey: true });
    expect(selected()).toHaveAccessibleName(/^Chat a/);
    fireEvent.keyDown(required(tabs()[0]), { key: "ArrowRight" }); expect(selected()).toHaveAccessibleName(/^Chat b/);
    fireEvent.keyDown(required(selected()), { key: "End" }); expect(selected()).toHaveAccessibleName(/^Chat c/);
    fireEvent.keyDown(required(selected()), { key: "ArrowRight" }); expect(selected()).toHaveAccessibleName(/^Chat a/);
    fireEvent.keyDown(required(selected()), { key: "ArrowLeft" }); expect(selected()).toHaveAccessibleName(/^Chat c/);
    fireEvent.keyDown(required(selected()), { key: "Home" }); expect(selected()).toHaveAccessibleName(/^Chat a/);
  });

  it.each(["Enter", "ArrowDown", "click"])("enters chat on %s and closes with Delete/Backspace/button", (trigger) => {
    const spies = handlers();
    render(<Strip initial={seed(["a", "b", "c"])} spies={spies} />);
    if (trigger === "click") fireEvent.click(required(tabs()[1]));
    else fireEvent.keyDown(required(tabs()[1]), { key: trigger });
    expect(spies.onEnterChat).toHaveBeenCalledWith("e-b");

    act(() => { required(tabs()[0]).focus(); });
    fireEvent.keyDown(required(tabs()[0]), { key: "ArrowRight" });
    fireEvent.keyDown(required(selected()), { key: trigger === "Enter" ? "Backspace" : "Delete" });
    expect(spies.onClose).toHaveBeenCalledWith("e-b");
    expect(screen.getByRole("tab", { name: /^Chat c/ })).toHaveFocus();

    const closeBtn = screen.getByRole("button", { name: "Close Chat c" });
    expect(closeBtn).not.toHaveAttribute("title");
    act(() => { closeBtn.focus(); }); expect(closeBtn).toHaveAccessibleDescription(/^Close chat/);
    fireEvent.click(closeBtn);
    expect(tabs()).toHaveLength(1);
    expect(screen.getByRole("tablist")).toHaveAttribute("data-single");
    fireEvent.keyDown(required(tabs()[0]), { key: "Delete" });
    expect(spies.onClose).toHaveBeenCalledTimes(2);
  });

  it("reorders by dragging, swallows post-drag click only, and treats short press as click", () => {
    const spies = handlers();
    render(<Strip initial={seed(["a", "b", "c"])} spies={spies} />);
    layoutTabs();
    const tablist = screen.getByRole("tablist");

    // Drag past neighbour
    fireEvent.pointerDown(required(tabs()[0]), { button: 0, clientX: 10, pointerId: 1 });
    fireEvent.pointerMove(tablist, { clientX: 160, pointerId: 1 });
    fireEvent.pointerUp(tablist, { clientX: 160, pointerId: 1 });
    fireEvent.click(tablist);
    expect(spies.onMoveBefore).toHaveBeenCalledWith("e-a", "e-c");
    expect(spies.onEnterChat).not.toHaveBeenCalled();

    // Drag to end
    layoutTabs();
    fireEvent.pointerDown(required(tabs()[0]), { button: 0, clientX: 10, pointerId: 2 });
    fireEvent.pointerMove(tablist, { clientX: 290, pointerId: 2 });
    fireEvent.pointerUp(tablist, { clientX: 290, pointerId: 2 });
    expect(spies.onMoveBefore).toHaveBeenLastCalledWith("e-b", null);

    // Short press is a click
    fireEvent.pointerDown(required(tabs()[1]), { button: 0, clientX: 10, pointerId: 3 });
    fireEvent.pointerMove(tablist, { clientX: 12, pointerId: 3 });
    fireEvent.pointerUp(tablist, { clientX: 12, pointerId: 3 });
    fireEvent.click(required(tabs()[1]));
    expect(spies.onEnterChat).toHaveBeenCalledTimes(1);
  });

  describe("overflow", () => {
    let widthSpy: ReturnType<typeof vi.spyOn>;
    beforeEach(() => { widthSpy = vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(88 + 112 * 2); });
    afterEach(() => widthSpy.mockRestore());

    it("moves excess tabs to +N menu, marks needingYou, keeps active inline, and drops before first hidden", () => {
      const spies = handlers();
      const { unmount } = render(<Strip initial={seed(["a", "b", "c", "d"])} spies={spies} props={{ needingYou: ["e-c", "e-d"] }} />);
      expect(tabs()).toHaveLength(2);
      expect(screen.getByTestId("chat-tabs-overflow-dot")).toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "2 more open chats, 2 need you" }));
      fireEvent.click(screen.getByRole("menuitem", { name: /^Chat d/ }));
      expect(spies.onEnterChat).toHaveBeenCalledWith("e-d");

      layoutTabs();
      const tablist = screen.getByRole("tablist");
      fireEvent.pointerDown(required(tabs()[0]), { button: 0, clientX: 10, pointerId: 1 });
      fireEvent.pointerMove(tablist, { clientX: 190, pointerId: 1 });
      fireEvent.pointerUp(tablist, { clientX: 190, pointerId: 1 });
      expect(spies.onMoveBefore).toHaveBeenCalledWith("e-a", "e-c");
      unmount();

      render(<Strip initial={seed(["a", "b", "c", "d"])} props={{ activeId: "e-d" }} />);
      expect(tabs().map((t) => t.getAttribute("data-entry-id"))).toEqual(["e-a", "e-d"]);
    });
  });

  it("handles status counter, live announcements, strip controls, and compact switcher", () => {
    const spies = handlers();
    const { rerender } = render(<Strip initial={seed(["a", "b"])} spies={spies} props={{ needingYou: ["e-a", "e-b"] }} />);
    fireEvent.click(screen.getByRole("button", { name: "2 chats need you; go to the next" }));
    expect(spies.onNextNeedingYou).toHaveBeenCalledTimes(1);

    const setLifecycle = (lifecycle: ChatSession["lifecycle"]) => { act(() => { useChatStore.setState((s) => ({
      sessions: { ...s.sessions, b: { ...s.sessions.b, lifecycle } },
    })); }); };
    const live = screen.getByTestId("chat-tabs-live");
    setLifecycle("error");
    const first = live.firstElementChild;
    expect(within(screen.getByRole("tab", { name: /^Chat b, Error/i })).getByTestId("chat-tab-dot")).toHaveAttribute("data-attention", "error");
    setLifecycle(undefined); setLifecycle("error");
    expect(live.firstElementChild).not.toBe(first);

    fireEvent.click(screen.getByRole("button", { name: "New chat" }));
    fireEvent.click(screen.getByRole("button", { name: "Chat history" }));
    fireEvent.click(screen.getByRole("button", { name: "Collapse chat workspace" }));
    expect(spies.onFreshChat).toHaveBeenCalledTimes(1);
    expect(spies.onToggleHistory).toHaveBeenCalledTimes(1);
    expect(spies.onToggleExpanded).toHaveBeenCalledTimes(1);

    rerender(<Strip initial={seed(["a", "b"])} spies={spies} props={{ expanded: false }} />);
    expect(screen.queryByRole("tablist")).toBeNull();
    const switcher = screen.getByRole("button", { name: /^Switch chat: Chat a/ });
    expect(switcher).not.toHaveTextContent("Chat a");
    fireEvent.click(switcher);
    fireEvent.click(screen.getByRole("menuitemcheckbox", { name: /^Chat b/ }));
    expect(spies.onEnterChat).toHaveBeenCalledWith("e-b");

    rerender(<Strip initial={seed(["a"])} props={{ expanded: false }} />);
    expect(screen.getByTestId("chat-tab-strip")).toHaveAttribute("data-empty");
    expect(screen.queryByTestId("chat-tabs-switcher")).toBeNull();
  });
});
