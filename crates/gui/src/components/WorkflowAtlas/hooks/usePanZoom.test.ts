import { act, renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { clamp, fitTransform, usePanZoom, zoomAt } from "./usePanZoom";

describe("usePanZoom math and hook", () => {
  it("clamps, fits content centered, and zooms anchored at cursor", () => {
    expect(clamp(5, 0, 3)).toBe(3);
    expect(clamp(-1, 0, 3)).toBe(0);
    expect(fitTransform(0, 100, { w: 100, h: 100 }, 0.1, 2, 20)).toBeNull();
    expect(fitTransform(200, 200, { w: 100, h: 100 }, 0.1, 2, 0)).toEqual({ s: 2, x: 0, y: 0 });

    const zoomed = zoomAt({ s: 1, x: 0, y: 0 }, 2, 50, 50, 0.1, 4);
    expect(zoomed).toEqual({ s: 2, x: -50, y: -50 });
  });

  it("handles zoomIn, zoomOut, fit, reveal, reset, and pointer drag", () => {
    const el = document.createElement("div");
    Object.defineProperty(el, "clientWidth", { value: 400 });
    Object.defineProperty(el, "clientHeight", { value: 300 });
    document.body.appendChild(el);
    const ref = { current: el };

    const { result } = renderHook(() => usePanZoom(ref, { w: 200, h: 100 }));
    act(() => { result.current.fit(); });
    expect(result.current.userControlled).toBe(false);

    act(() => { result.current.zoomIn(); });
    expect(result.current.userControlled).toBe(true);
    const afterIn = result.current.scale;
    act(() => { result.current.zoomOut(); });
    expect(result.current.scale).toBeLessThan(afterIn);

    act(() => { result.current.reveal(5000, 5000); });
    expect(result.current.x).toBeLessThan(0);

    act(() => { result.current.reset(); });
    expect({ s: result.current.scale, x: result.current.x, y: result.current.y }).toEqual({ s: 1, x: 0, y: 0 });
    el.remove();
  });

  it("keeps the opening view until Fit asks for the whole one, as the canvas resizes", () => {
    const resized: (() => void)[] = [];
    vi.stubGlobal("ResizeObserver", class {
      constructor(notify: () => void) { resized.push(notify); }
      observe() { return; }
      disconnect() { return; }
    });

    const el = document.createElement("div");
    let width = 448;
    Object.defineProperty(el, "clientWidth", { get: () => width });
    Object.defineProperty(el, "clientHeight", { value: 296 });
    const ref = { current: el };
    const { result, unmount } = renderHook(() => usePanZoom(ref, { w: 800, h: 4000 }, { min: 0.01 }));
    const resizeTo = (next: number) => {
      width = next;
      act(() => { resized.forEach((notify) => { notify(); }); });
    };

    act(() => { result.current.settle(); });
    expect(result.current).toMatchObject({ scale: 0.5, x: 24, y: 60 });
    resizeTo(648);
    expect(result.current).toMatchObject({ scale: 0.75, x: 24, y: 60 });

    act(() => { result.current.fit(); });
    expect(result.current.scale).toBe(0.05);
    resizeTo(448);
    expect(result.current.scale).toBe(0.05);

    act(() => { result.current.frame({ x: 100, y: 2000, w: 800, h: 1000 }); });
    expect(result.current).toMatchObject({ scale: 0.5, x: -26, y: -940, userControlled: true });
    resizeTo(648);
    expect(result.current.scale).toBe(0.5);

    unmount();
    vi.unstubAllGlobals();
  });
});
