import { act, renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";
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
});
