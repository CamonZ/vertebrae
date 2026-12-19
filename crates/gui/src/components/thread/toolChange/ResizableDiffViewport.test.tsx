import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FAR_VIEWPORT_MARGIN_PX, NEAR_VIEWPORT_DWELL_MS } from "../../../hooks/useNearViewport";
import { DEFAULT_DIFF_HEIGHT, MIN_DIFF_HEIGHT, ResizableDiffViewport } from "./ResizableDiffViewport";

function setup() {
  render(<ResizableDiffViewport><span>diff body</span></ResizableDiffViewport>);
  return {
    viewport: screen.getByTestId("diff-viewport"),
    handle: screen.getByRole("separator", { name: "Resize diff" }),
  };
}

function stubObservers() {
  const observers: { callback: IntersectionObserverCallback; margin: number }[] = [];
  const resizes: ResizeObserverCallback[] = [];
  vi.stubGlobal("IntersectionObserver", class {
    constructor(callback: IntersectionObserverCallback, options: IntersectionObserverInit) {
      observers.push({ callback, margin: parseInt(options.rootMargin ?? "0", 10) });
    }
    observe() { /* noop */ }
    unobserve() { /* noop */ }
    disconnect() { /* noop */ }
  });
  vi.stubGlobal("ResizeObserver", class {
    constructor(callback: ResizeObserverCallback) { resizes.push(callback); }
    observe() { /* noop */ }
    disconnect() { /* noop */ }
  });
  const fire = (target: Element, isIntersecting: boolean, far = false) => {
    act(() => {
      for (const o of observers) {
        if ((o.margin === FAR_VIEWPORT_MARGIN_PX) === far) {
          o.callback([{ target, isIntersecting }] as unknown as IntersectionObserverEntry[], {} as IntersectionObserver);
        }
      }
    });
  };
  const resize = () => { act(() => { for (const r of resizes) r([], {} as ResizeObserver); }); };
  return { fire, resize };
}

afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers(); vi.unstubAllGlobals(); });

describe("ResizableDiffViewport", () => {
  it("caps at default height, drags handle, and resizes with arrow keys", () => {
    const { viewport, handle } = setup();
    expect(viewport.style.maxHeight).toBe(`${String(DEFAULT_DIFF_HEIGHT)}px`);
    expect(handle).toHaveAttribute("aria-valuenow", String(DEFAULT_DIFF_HEIGHT));

    viewport.getBoundingClientRect = () => ({ height: 200 }) as DOMRect;
    fireEvent.pointerDown(handle, { button: 0, clientY: 100, pointerId: 1 });
    expect(handle).toHaveAttribute("data-resizing");
    fireEvent.pointerMove(handle, { clientY: 250, pointerId: 1 });
    expect(viewport.style.maxHeight).toBe("350px");
    fireEvent.pointerMove(handle, { clientY: -500, pointerId: 1 });
    expect(viewport.style.maxHeight).toBe(`${String(MIN_DIFF_HEIGHT)}px`);
    fireEvent.pointerUp(handle, { pointerId: 1 });
    expect(handle).not.toHaveAttribute("data-resizing");

    fireEvent.keyDown(handle, { key: "ArrowDown" });
    expect(viewport.style.maxHeight).toBe(`${String(MIN_DIFF_HEIGHT + 24)}px`);
  });

  it("gates children behind placeholder far from view and preserves rendered height", () => {
    const { fire, resize } = stubObservers();
    vi.useFakeTimers();
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({ top: 50_000, bottom: 50_100, height: 212 } as DOMRect);
    render(
      <ResizableDiffViewport placeholder={(limit) => <span>plain {limit}</span>}>
        <span>diff body</span>
      </ResizableDiffViewport>
    );
    const viewport = screen.getByTestId("diff-viewport");
    expect(screen.getByText(`plain ${String(DEFAULT_DIFF_HEIGHT)}`)).toBeTruthy();
    expect(screen.queryByText("diff body")).toBeNull();

    fire(viewport, true);
    act(() => { vi.advanceTimersByTime(NEAR_VIEWPORT_DWELL_MS); });
    expect(screen.getByText("diff body")).toBeTruthy();
    resize();

    fire(viewport, false, true);
    expect(viewport.style.height).toBe("212px");
  });
});
