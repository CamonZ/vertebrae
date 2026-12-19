import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { ChatPaneList } from "./ChatPaneList";
import { useChatStore, type ChatSession, type LocalChatPane } from "../../stores/chatStore";
import { EMPTY_WORKSPACE } from "../../chat/chatWorkspace";

const windowRenders = vi.hoisted(() => ({ count: 0 }));
vi.mock("./ChatWindow", () => ({
  ChatWindow: ({ sessionId, projectLabel }: { sessionId: string; projectLabel?: string }) => {
    windowRenders.count++;
    return (
      <div data-testid="mock-chat-window" data-project-label={projectLabel}>
        <textarea data-testid="local-chat-composer" aria-label={`${sessionId} input`} />
        <section data-chat-area="changes"><p data-testid="changes-text">changed line</p></section>
      </div>
    );
  },
}));

const createSession = (id: string): ChatSession => ({
  id, label: id, messages: [], status: "open", harness: "claude", backendSessionId: null, providerResumeId: null,
});

beforeEach(() => { useChatStore.setState({ paneLayout: EMPTY_WORKSPACE }); });

function renderPaneList(count = 1, projectLabelBySessionId?: ReadonlyMap<string, string>) {
  const panes: LocalChatPane[] = Array.from({ length: count }, (_, i) => ({ id: `pane-${String(i + 1)}`, sessionId: `session-${String(i + 1)}` }));
  useChatStore.setState({ sessions: Object.fromEntries(panes.map((p) => [p.sessionId, createSession(p.sessionId)])) });
  const focusPane = vi.fn();
  const props = { shownPane: panes[0], tabPanels: false, focusPane, closeChatPanel: vi.fn(), startFreshActiveSession: vi.fn(), projectLabelBySessionId };
  return { ...render(<ChatPaneList {...props} />), props, panes, focusPane };
}

describe("ChatPaneList", () => {
  it("isolates live deltas from pane rerenders, updates title, passes projectLabel, and renders active tabpanel", () => {
    const { props, panes, rerender } = renderPaneList(2, new Map([["session-1", "alpha"]]));
    expect(screen.getByTestId("mock-chat-window")).toHaveAttribute("data-project-label", "alpha");
    expect(screen.queryByRole("separator")).not.toBeInTheDocument();

    const delta = (text: string) => { useChatStore.getState().addMessage("session-1", { kind: "assistant", itemId: "live", turnId: "t", text, timestamp: "2026-11-03T12:00:00Z", lifecycle: "streaming", isPartial: true }); };
    act(() => { delta("first"); });
    const before = windowRenders.count;
    act(() => { for (let i = 0; i < 10; i++) delta(` ${String(i)}`); });
    expect(windowRenders.count).toBe(before);

    act(() => { useChatStore.setState((s) => ({ sessions: { ...s.sessions, "session-1": { ...s.sessions["session-1"], title: "Renamed" } } })); });
    expect(screen.getByTestId("chat-pane")).toHaveAttribute("aria-label", "Renamed");

    rerender(<ChatPaneList {...props} shownPane={panes[1]} tabPanels />);
    const slots = document.querySelectorAll(".hc-chat-pane-slot");
    expect(slots).toHaveLength(1);
    expect(slots[0]).toHaveAttribute("role", "tabpanel");
    expect(slots[0]).toHaveAttribute("id", "chat-tabpanel-pane-2");
    expect(slots[0]).toHaveAttribute("data-pane-id", "pane-2");
  });

  it("focuses composer on pane mousedown, preserves side-column selection, and parks focus when unmounting focused chat", () => {
    const { props, panes, focusPane, rerender, container } = renderPaneList(2);
    const pane = screen.getByTestId("chat-pane"), input = screen.getByTestId("local-chat-composer");
    fireEvent.mouseDown(pane);
    expect(focusPane).toHaveBeenCalledWith("pane-1");
    expect(document.activeElement).toBe(input);

    pane.focus();
    fireEvent.mouseDown(screen.getByTestId("changes-text"));
    expect(document.activeElement).toBe(pane);

    input.focus();
    rerender(<ChatPaneList {...props} shownPane={panes[1]} />);
    expect(input.isConnected).toBe(false);
    expect(document.activeElement).toBe(container.querySelector(".hc-chat-panes"));

    const outside = document.createElement("button");
    document.body.append(outside); outside.focus();
    rerender(<ChatPaneList {...props} shownPane={panes[0]} />);
    expect(outside).toHaveFocus();
    outside.remove();
  });
});
