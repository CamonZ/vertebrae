import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EMPTY_WORKSPACE } from "../chat/chatWorkspace";
import { useChatStore } from "../stores/chatStore";
import { useUIStore } from "../stores/uiStore";
import {
  DEFAULT_PANEL_LEFT_INSET,
  DEFAULT_PANEL_RIGHT_INSET,
  useChatPanelLayout,
} from "./useChatPanelLayout";

const WIDTH_KEY = "chat-window-manager-width";

function seedWorkspace() {
  const layout = {
    ...EMPTY_WORKSPACE,
    order: [
      { id: "a", sessionId: "s-a" },
      { id: "b", sessionId: "s-b" },
    ],
    activeId: "b",
  };
  useChatStore.setState({ paneLayout: layout });
  return layout;
}

describe("useChatPanelLayout", () => {
  beforeEach(() => {
    localStorage.clear();
    useUIStore.getState().setChatPanelPresentation("compact");
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("initializes and clamps panel width from localStorage and persists only when compact", () => {
    expect(renderHook(() => useChatPanelLayout()).result.current.panelWidth).toBe(384);

    for (const [stored, expected] of [["500", 500], ["9999", 760], ["100", 320]] as const) {
      localStorage.setItem(WIDTH_KEY, stored);
      expect(renderHook(() => useChatPanelLayout()).result.current.panelWidth).toBe(expected);
    }

    const { result } = renderHook(() => useChatPanelLayout());
    act(() => { result.current.setPanelWidth(450); });
    expect(localStorage.getItem(WIDTH_KEY)).toBe("450");

    localStorage.clear();
    act(() => { result.current.toggleMaximized(); });
    act(() => { result.current.setPanelWidth(480); });
    expect(localStorage.getItem(WIDTH_KEY)).toBeNull();
  });

  it("toggles/collapses maximize, preserves workspace & restoredPanelWidth, and clamps resizePanel", () => {
    const layout = seedWorkspace();
    const { result } = renderHook(() => useChatPanelLayout());

    act(() => { result.current.collapseMaximized(); });
    expect(result.current.isMaximized).toBe(false);

    act(() => { result.current.resizePanel(50); });
    expect(result.current.panelWidth).toBe(320);
    act(() => { result.current.resizePanel(9999); });
    expect(result.current.panelWidth).toBe(760);
    act(() => { result.current.resizePanel(500); });

    act(() => { result.current.toggleMaximized(); });
    expect(result.current.isMaximized).toBe(true);
    expect(result.current.restoredPanelWidth).toBe(500);
    expect(result.current.renderedPanelWidth).toBe(result.current.maximizedWidth);
    expect(result.current.computeMaximizedWidth()).toBe(
      Math.max(320, window.innerWidth - DEFAULT_PANEL_RIGHT_INSET - DEFAULT_PANEL_LEFT_INSET)
    );

    act(() => { result.current.collapseMaximized(); });
    expect(result.current.isMaximized).toBe(false);
    expect(result.current.panelWidth).toBe(500);
    expect(useChatStore.getState().paneLayout).toBe(layout);

    act(() => { result.current.toggleMaximized(); });
    act(() => { result.current.resizePanel(460); });
    expect(result.current.isMaximized).toBe(false);
    expect(result.current.panelWidth).toBe(460);
    expect(useChatStore.getState().paneLayout).toBe(layout);
  });

  it("tracks window resizes only while maximized and widens leftward on drag", () => {
    vi.stubGlobal("innerWidth", 1000 + DEFAULT_PANEL_RIGHT_INSET);
    const { result } = renderHook(() => useChatPanelLayout());

    act(() => { window.dispatchEvent(new Event("resize")); });
    expect(result.current.isWindowResizing).toBe(false);

    act(() => { result.current.toggleMaximized(); });
    act(() => { window.dispatchEvent(new Event("resize")); });
    expect(result.current.isWindowResizing).toBe(true);
    act(() => {
      vi.advanceTimersByTime(100);
      window.dispatchEvent(new Event("resize"));
      vi.advanceTimersByTime(100);
    });
    expect(result.current.isWindowResizing).toBe(true);
    act(() => { vi.advanceTimersByTime(100); });
    expect(result.current.isWindowResizing).toBe(false);

    act(() => { result.current.startResizeDrag(); });
    expect(result.current.isResizing).toBe(true);
    act(() => { document.dispatchEvent(new MouseEvent("mousemove", { clientX: 500 })); });
    expect(result.current.panelWidth).toBe(500);
  });
});
