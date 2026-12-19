import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useRef } from "react";
import { CommentHighlightMarkers } from "./CommentHighlightMarkers";
import { useCommentHover } from "./useCommentHover";

const RAIL = 100;
const LINE = { top: 40, bottom: 60, left: 160, right: 260 };
const rect = ({ top, bottom, left, right }: typeof LINE): DOMRect => ({ top, bottom, left, right, x: left, y: top, width: right - left, height: bottom - top, toJSON: () => ({}) });
const fakeRange = (node: Node, lines: (typeof LINE)[]): Range => ({ startContainer: node, getClientRects: () => lines.map(rect) }) as unknown as Range;

function Pane({ enabled = true, activeId = null, onOpen = () => {} }: { enabled?: boolean; activeId?: string | null; onOpen?: (id: string) => void }) {
  const viewportRef = useRef<HTMLDivElement>(null);
  const rangesRef = useRef<ReadonlyMap<string, Range>>(new Map());
  const hovered = useCommentHover(viewportRef, rangesRef, enabled);
  return (
    <div ref={(el) => { viewportRef.current = el; const text = el?.querySelector("p")?.firstChild; if (text && !rangesRef.current.size) rangesRef.current = new Map([["a", fakeRange(text, [LINE])]]); }} data-testid="viewport">
      <div data-local-chat-assistant-response-id="r1"><p>quoted text</p></div>
      <output data-testid="hovered">{hovered ?? ""}</output>
      <CommentHighlightMarkers viewportRef={viewportRef} rangesRef={rangesRef} hoveredId={hovered} activeId={activeId} numbers={new Map([["a", 3]])} revision={0} onOpen={onOpen} />
    </div>
  );
}

function pointAt(target: Element, x: number, y: number) {
  const e = new MouseEvent("pointermove", { bubbles: true, clientX: x, clientY: y });
  Object.defineProperty(e, "pointerType", { value: "mouse" });
  act(() => { target.dispatchEvent(e); vi.runOnlyPendingTimers(); });
}

const hovered = () => screen.getByTestId("hovered").textContent;

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame"] });
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    return rect({ top: 0, bottom: 600, left: this.matches("[data-local-chat-assistant-response-id]") ? RAIL : 0, right: 800 });
  });
});
afterEach(() => { cleanup(); vi.useRealTimers(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

describe("comment hover and highlight markers", () => {
  it("tracks hover across quote, rail corridor, marker, pointerLeave, and disabled state", () => {
    const { rerender } = render(<Pane />);
    const viewport = screen.getByTestId("viewport");
    pointAt(viewport, 120, 50); expect(hovered()).toBe("");
    pointAt(viewport, 200, 50); expect(hovered()).toBe("a");
    pointAt(viewport, 120, 50); expect(hovered()).toBe("a");
    pointAt(viewport, RAIL - 8, 50); expect(hovered()).toBe("a");
    pointAt(viewport, RAIL - 30, 50); expect(hovered()).toBe("");

    pointAt(viewport, 200, 50); act(() => vi.runOnlyPendingTimers());
    pointAt(screen.getByTestId("comment-hover-marker"), 0, 0); expect(hovered()).toBe("a");
    act(() => { fireEvent.pointerLeave(viewport); }); expect(hovered()).toBe("");

    rerender(<Pane enabled={false} />);
    pointAt(viewport, 200, 50); expect(hovered()).toBe("");
  });

  it("places numbered rail marker on hover, focus bar when active, and nothing when idle", () => {
    const onOpen = vi.fn();
    const { rerender } = render(<Pane onOpen={onOpen} />);
    act(() => vi.runOnlyPendingTimers());
    expect(screen.queryByTestId("comment-focus-bar")).toBeNull();
    expect(screen.queryByTestId("comment-hover-marker")).toBeNull();

    pointAt(screen.getByTestId("viewport"), 200, 50); act(() => vi.runOnlyPendingTimers());
    const marker = screen.getByRole("button", { name: "Open comment 3" });
    expect([marker.style.left, marker.style.top, marker.tabIndex, marker.textContent]).toEqual([`${String(RAIL)}px`, `${String((LINE.top + LINE.bottom) / 2)}px`, -1, "3"]);
    fireEvent.click(marker); expect(onOpen).toHaveBeenCalledWith("a");

    act(() => { fireEvent.pointerLeave(screen.getByTestId("viewport")); });
    rerender(<Pane activeId="a" onOpen={onOpen} />); act(() => vi.runOnlyPendingTimers());
    const bar = screen.getByTestId("comment-focus-bar");
    expect([bar.style.left, bar.style.top, bar.style.height]).toEqual([`${String(RAIL)}px`, `${String(LINE.top)}px`, `${String(LINE.bottom - LINE.top)}px`]);
    expect(screen.queryByTestId("comment-hover-marker")).toBeNull();
  });
});
