import { renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import {
  historyShortcutOffset,
  isLetterShortcutKey,
  isShortcutHintsKey,
  paneNumberShortcutIndex,
  useChatKeyboardShortcuts,
  type ShortcutDispatchState,
} from "./useChatKeyboardShortcuts";

const makeDispatch = (overrides: Partial<ShortcutDispatchState> = {}): ShortcutDispatchState => ({
  shortcutsOpen: false, hasActiveSession: true, historyNavigationEnabled: true,
  toggleExpanded: vi.fn(), focusPaneByIndex: vi.fn(() => true), focusPaneByOffset: vi.fn(() => true),
  focusNeedingYou: vi.fn(() => true), moveActivePane: vi.fn(() => true), focusAreaByOffset: vi.fn(() => true),
  focusHistorySearch: vi.fn(() => true), openPaneFind: vi.fn(() => true), selectHistorySessionByOffset: vi.fn(() => true),
  closeActivePane: vi.fn(() => true), openFreshChat: vi.fn(() => Promise.resolve(true)),
  startFreshActiveSession: vi.fn(() => Promise.resolve(true)), toggleHistorySelector: vi.fn(() => true),
  toggleHistoryVisibility: vi.fn(), toggleSideColumn: vi.fn(() => true), toggleSideSection: vi.fn(() => true),
  ...overrides,
});

const fireKey = (init: KeyboardEventInit & { key: string }, target: EventTarget = window) => {
  const e = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
  target.dispatchEvent(e);
  return e;
};

const mount = (dispatch: ShortcutDispatchState, open = true) => {
  const setShortcutsOpen = vi.fn();
  const r = renderHook(({ isOpen, state }) => { useChatKeyboardShortcuts({ open: isOpen, dispatch: state, setShortcutsOpen }); }, { initialProps: { isOpen: open, state: dispatch } });
  return { setShortcutsOpen, ...r };
};

describe("useChatKeyboardShortcuts", () => {
  it("ignores keys when closed/unmounted and traps Escape while hints are open", () => {
    const closed = makeDispatch();
    mount(closed, false);
    fireKey({ key: "\\", metaKey: true });
    expect(closed.toggleExpanded).not.toHaveBeenCalled();

    const hints = makeDispatch({ shortcutsOpen: true });
    const { setShortcutsOpen, unmount } = mount(hints);
    fireKey({ key: "\\", metaKey: true });
    expect(hints.toggleExpanded).not.toHaveBeenCalled();

    const panelEscape = vi.fn();
    window.addEventListener("keydown", panelEscape, true);
    fireKey({ key: "Escape" });
    window.removeEventListener("keydown", panelEscape, true);
    expect(setShortcutsOpen).toHaveBeenCalledWith(false);
    expect(panelEscape).not.toHaveBeenCalled();
    unmount();

    const live = makeDispatch();
    mount(live).unmount();
    fireKey({ key: "\\", metaKey: true });
    expect(live.toggleExpanded).not.toHaveBeenCalled();
  });

  it("dispatches workspace, pane, find, sidebar, and side-column shortcuts", () => {
    const d = makeDispatch();
    const { setShortcutsOpen } = mount(d);

    fireKey({ key: "?", metaKey: true, shiftKey: true });
    fireKey({ key: "/", metaKey: true, shiftKey: true });
    expect(setShortcutsOpen).toHaveBeenCalledTimes(2);

    fireKey({ key: "\\", code: "Backslash", metaKey: true });
    fireKey({ key: "|", code: "Backslash", metaKey: true, shiftKey: true });
    expect(d.toggleExpanded).toHaveBeenCalledTimes(1);

    fireKey({ key: "\\", code: "Backslash", metaKey: true, altKey: true });
    fireKey({ key: "|", code: "Backslash", metaKey: true, altKey: true, shiftKey: true });
    expect(d.openFreshChat).toHaveBeenCalledTimes(1);
    expect(d.closeActivePane).toHaveBeenCalledTimes(1);

    fireKey({ key: "∆", code: "KeyJ", metaKey: true, altKey: true });
    fireKey({ key: "∆", code: "KeyJ", metaKey: true, altKey: true, shiftKey: true });
    expect(d.focusNeedingYou).toHaveBeenNthCalledWith(1, 1);
    expect(d.focusNeedingYou).toHaveBeenNthCalledWith(2, -1);

    fireKey({ key: "ArrowLeft", code: "ArrowLeft", metaKey: true, altKey: true, shiftKey: true });
    fireKey({ key: "ArrowRight", code: "ArrowRight", metaKey: true, altKey: true, shiftKey: true });
    expect(d.moveActivePane).toHaveBeenNthCalledWith(1, -1);
    expect(d.moveActivePane).toHaveBeenNthCalledWith(2, 1);

    fireKey({ key: "ArrowRight", code: "ArrowRight", metaKey: true, altKey: true });
    fireKey({ key: "ArrowLeft", code: "ArrowLeft", metaKey: true, altKey: true });
    expect(d.focusAreaByOffset).toHaveBeenNthCalledWith(1, 1);
    expect(d.focusAreaByOffset).toHaveBeenNthCalledWith(2, -1);

    fireKey({ key: "Tab", ctrlKey: true });
    fireKey({ key: "Tab", ctrlKey: true, shiftKey: true });
    expect(d.focusPaneByOffset).toHaveBeenNthCalledWith(1, 1);
    expect(d.focusPaneByOffset).toHaveBeenNthCalledWith(2, -1);

    expect(fireKey({ key: "f", code: "KeyF", metaKey: true }).defaultPrevented).toBe(true);
    expect(d.openPaneFind).toHaveBeenCalledTimes(1);
    fireKey({ key: "F", code: "KeyF", metaKey: true, shiftKey: true });
    expect(d.focusHistorySearch).toHaveBeenCalledTimes(1);

    fireKey({ key: "¡", code: "Digit1", metaKey: true, altKey: true });
    fireKey({ key: "ª", code: "Digit9", metaKey: true, altKey: true });
    expect(d.focusPaneByIndex).toHaveBeenNthCalledWith(1, 0);
    expect(d.focusPaneByIndex).toHaveBeenNthCalledWith(2, 8);

    fireKey({ key: "n", code: "KeyN", metaKey: true, altKey: true });
    fireKey({ key: "n", code: "KeyN", metaKey: true, altKey: true, shiftKey: true });
    expect(d.startFreshActiveSession).toHaveBeenCalledTimes(1);
    expect(fireKey({ key: "Dead", code: "KeyN", altKey: true, shiftKey: true }).defaultPrevented).toBe(true);
    fireKey({ key: "Dead", code: "KeyN", altKey: true, shiftKey: true, repeat: true });
    expect(d.startFreshActiveSession).toHaveBeenCalledTimes(2);

    fireKey({ key: "h", code: "KeyH", metaKey: true, altKey: true });
    fireKey({ key: "h", code: "KeyH", metaKey: true, altKey: true, shiftKey: true });
    expect(d.toggleHistorySelector).toHaveBeenCalledTimes(1);

    expect(fireKey({ key: "b", code: "KeyB", metaKey: true }).defaultPrevented).toBe(true);
    for (const extra of [{ repeat: true }, { isComposing: true }, { altKey: true }, { ctrlKey: true }]) {
      fireKey({ key: "b", code: "KeyB", metaKey: true, ...extra });
      fireKey({ key: "B", code: "KeyB", metaKey: true, shiftKey: true, ...extra });
    }
    expect(d.toggleHistoryVisibility).toHaveBeenCalledTimes(1);
    expect(fireKey({ key: "B", code: "KeyB", metaKey: true, shiftKey: true }).defaultPrevented).toBe(true);
    expect(d.toggleSideColumn).toHaveBeenCalledTimes(1);

    for (const [code, section] of [["Digit1", "changes"], ["Digit2", "discussions"], ["Digit3", "background"]] as const) {
      expect(fireKey({ key: code.slice(-1), code, metaKey: true, ctrlKey: true }).defaultPrevented).toBe(true);
      expect(d.toggleSideSection).toHaveBeenLastCalledWith(section);
    }
    for (const [key, code, offset] of [["{", "BracketLeft", -1], ["ü", "BracketLeft", -1], ["}", "BracketRight", 1], ["+", "BracketRight", 1]] as const) {
      expect(fireKey({ key, code, metaKey: true, shiftKey: true }).defaultPrevented).toBe(true);
      expect(d.focusPaneByOffset).toHaveBeenLastCalledWith(offset);
    }
  });

  it("respects false/disabled guards, routes history brackets in inputs, and matches key helpers", () => {
    const d = makeDispatch({ hasActiveSession: false, historyNavigationEnabled: false, closeActivePane: vi.fn(() => false), focusHistorySearch: vi.fn(() => false), toggleSideColumn: vi.fn(() => false) });
    const { unmount } = mount(d);
    expect(fireKey({ key: "|", code: "Backslash", metaKey: true, altKey: true, shiftKey: true }).defaultPrevented).toBe(false);
    expect(fireKey({ key: "F", code: "KeyF", metaKey: true, shiftKey: true }).defaultPrevented).toBe(false);
    expect(fireKey({ key: "B", metaKey: true, shiftKey: true }).defaultPrevented).toBe(false);
    expect(fireKey({ key: "}", code: "BracketRight", metaKey: true, altKey: true, shiftKey: true }).defaultPrevented).toBe(false);
    fireKey({ key: "n", code: "KeyN", metaKey: true, altKey: true, shiftKey: true });
    expect(d.startFreshActiveSession).not.toHaveBeenCalled();
    unmount();

    const enabled = makeDispatch();
    mount(enabled);
    const input = document.createElement("textarea");
    document.body.append(input);
    input.focus();
    for (const [code, key, offset] of [["BracketLeft", "{", -1], ["BracketRight", "}", 1]] as const) {
      expect(fireKey({ code, key, metaKey: true, altKey: true, shiftKey: true }, input).defaultPrevented).toBe(true);
      expect(enabled.selectHistorySessionByOffset).toHaveBeenLastCalledWith(offset);
    }
    input.remove();

    expect(isShortcutHintsKey({ metaKey: true, shiftKey: true, key: "?" } as KeyboardEvent)).toBe(true);
    expect(isShortcutHintsKey({ metaKey: true, shiftKey: false, key: "?" } as KeyboardEvent)).toBe(false);
    expect(historyShortcutOffset({ code: "BracketLeft", key: "[" } as KeyboardEvent)).toBe(-1);
    expect(historyShortcutOffset({ code: "BracketRight", key: "]" } as KeyboardEvent)).toBe(1);
    expect(historyShortcutOffset({ code: "KeyF", key: "f" } as KeyboardEvent)).toBeNull();
    expect(isLetterShortcutKey({ code: "KeyM", key: "z" } as KeyboardEvent, "KeyM", "m")).toBe(true);
    expect(isLetterShortcutKey({ code: "", key: "M" } as KeyboardEvent, "KeyM", "m")).toBe(true);
    expect(isLetterShortcutKey({ code: "KeyA", key: "a" } as KeyboardEvent, "KeyM", "m")).toBe(false);
    expect(paneNumberShortcutIndex({ code: "Digit1" } as KeyboardEvent)).toBe(0);
    expect(paneNumberShortcutIndex({ code: "Digit9" } as KeyboardEvent)).toBe(8);
    expect(paneNumberShortcutIndex({ code: "Digit0", key: "0" } as KeyboardEvent)).toBeNull();
  });
});
