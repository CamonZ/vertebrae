import { describe, it, expect, beforeEach } from "vitest";
import { renderHook, act } from "@testing-library/react";
import { useChatPaneManagement } from "./useChatPaneManagement";
import { chatsNeedingYou, useChatTabs } from "../components/ChatWindow/useChatTabs";
import { useChatStore, type ChatSession } from "../stores/chatStore";
import { EMPTY_WORKSPACE, type ChatWorkspaceLayout } from "../chat/chatWorkspace";

const makeSession = (o: Partial<ChatSession> = {}): ChatSession => ({
  id: "s1", label: "Test", messages: [], status: "open", harness: "claude", backendSessionId: null, providerResumeId: null, ...o,
});
type SessionPane = { id: string; sessionId: string };
const [pane1, pane2, pane3]: [SessionPane, SessionPane, SessionPane] = [
  { id: "p1", sessionId: "s1" }, { id: "p2", sessionId: "s2" }, { id: "p3", sessionId: "s3" },
];

function seed(order: SessionPane[], layout: Partial<ChatWorkspaceLayout> = {}, extra: ChatSession[] = []) {
  const sessions: Record<string, ChatSession> = {};
  for (const p of order) sessions[p.sessionId] = makeSession({ id: p.sessionId, label: p.sessionId });
  for (const s of extra) sessions[s.id] = s;
  const first = order.at(0);
  useChatStore.setState({
    sessions,
    activeSessionId: first?.sessionId ?? null,
    paneLayout: { ...EMPTY_WORKSPACE, order, activeId: first?.id ?? null, ...layout },
  });
}

const renderPaneHook = () => renderHook(() => useChatPaneManagement({ needingYou: chatsNeedingYou(useChatTabs(useChatStore((s) => s.paneLayout.order))) }));
const layout = () => useChatStore.getState().paneLayout;

describe("useChatPaneManagement", () => {
  beforeEach(() => { useChatStore.setState({ sessions: {}, activeSessionId: null, paneLayout: EMPTY_WORKSPACE, panelOpen: true }); });

  it("resolves shownPane, focuses by index/offset, cycles needing-you, moves, and closes panes", () => {
    const { result, rerender } = renderPaneHook();
    expect(result.current.shownPane).toBeNull();

    act(() => { seed([pane1, pane2, pane3], { activeId: "p2" }); });
    rerender();
    expect(result.current.shownPane?.id).toBe("p2");

    act(() => { seed([pane1, pane2], { activeId: null }); });
    rerender();
    expect(result.current.shownPane?.id).toBe("p1");

    act(() => { seed([pane1, pane2, pane3]); });
    const rev = useChatStore.getState().composerFocusRevision;
    act(() => { expect(result.current.focusPaneByIndex(1)).toBe(true); });
    expect(layout().activeId).toBe("p2");
    expect(useChatStore.getState().composerFocusRevision).toBe(rev + 1);
    act(() => { result.current.focusPaneByIndex(8); });
    expect(layout().activeId).toBe("p3");
    expect(result.current.focusPaneByIndex(5)).toBe(false);

    for (const [from, offset, to] of [["p1", 1, "p2"], ["p2", 1, "p1"], ["p1", -1, "p2"]] as const) {
      act(() => { seed([pane1, pane2], { activeId: from }); });
      act(() => { expect(result.current.focusPaneByOffset(offset)).toBe(true); });
      expect(layout().activeId).toBe(to);
    }
    act(() => { seed([pane1]); });
    expect(result.current.focusPaneByOffset(1)).toBe(false);

    act(() => { seed([pane1, pane2]); });
    expect(result.current.focusNeedingYou(1)).toBe(false);
    act(() => { seed([pane1, pane2, pane3], {}, [makeSession({ id: "s2", label: "s2", lifecycle: "error" }), makeSession({ id: "s3", label: "s3", lifecycle: "error" })]); });
    rerender();
    act(() => { expect(result.current.focusNeedingYou(1)).toBe(true); });
    const first = layout().activeId;
    expect(["p2", "p3"]).toContain(first);
    rerender();
    act(() => { result.current.focusNeedingYou(1); });
    expect(layout().activeId).not.toBe(first);
    expect(["p2", "p3"]).toContain(layout().activeId);

    act(() => { seed([pane1, pane2, pane3], { activeId: "p1" }); });
    act(() => { expect(result.current.moveActivePane(1)).toBe(true); });
    expect(layout().order.map((p) => p.id)).toEqual(["p2", "p1", "p3"]);

    act(() => { seed([pane1, pane2], { activeId: "p1" }); });
    act(() => { expect(result.current.closeActivePane()).toBe(true); });
    expect(layout().order.map((p) => p.id)).toEqual(["p2"]);
    act(() => { expect(result.current.closeActivePane()).toBe(true); });
    expect(layout()).toEqual(EMPTY_WORKSPACE);
    expect(useChatStore.getState().activeSessionId).toBeNull();
    expect(useChatStore.getState().panelOpen).toBe(false);
    expect(result.current.closeActivePane()).toBe(false);
  });
});
