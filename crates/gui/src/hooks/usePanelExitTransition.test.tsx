import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { renderHook, act } from "@testing-library/react";
import { usePanelExitTransition } from "./usePanelExitTransition";

const mount = (open: boolean) => renderHook(({ o }) => usePanelExitTransition(o, 180), { initialProps: { o: open } });
const fakeAnimEnd = () => { const node = {} as EventTarget; return { target: node, currentTarget: node }; };

describe("usePanelExitTransition", () => {
  beforeEach(() => { vi.useFakeTimers(); });
  afterEach(() => { vi.useRealTimers(); });

  it("handles initial states, child vs root animationend, fallback timer, and mid-close reopen", () => {
    const closed = mount(false);
    expect([closed.result.current.mounted, vi.getTimerCount()]).toEqual([false, 0]);
    closed.unmount();

    const { result, rerender } = mount(true);
    expect(result.current).toMatchObject({ mounted: true, closing: false });

    act(() => { rerender({ o: false }); });
    expect(result.current).toMatchObject({ mounted: true, closing: true });

    act(() => { result.current.onAnimationEnd({ target: {} as EventTarget, currentTarget: {} as EventTarget }); vi.advanceTimersByTime(180); });
    expect(result.current.mounted).toBe(true);

    act(() => { result.current.onAnimationEnd(fakeAnimEnd()); });
    expect(result.current).toMatchObject({ mounted: false, closing: false });

    act(() => { rerender({ o: true }); });
    act(() => { rerender({ o: false }); });
    act(() => { vi.advanceTimersByTime(90); rerender({ o: true }); });
    expect(result.current).toMatchObject({ mounted: true, closing: false });
    act(() => { vi.advanceTimersByTime(400); });
    expect(result.current).toMatchObject({ mounted: true, closing: false });

    act(() => { rerender({ o: false }); });
    act(() => { vi.advanceTimersByTime(180 + 80); });
    expect(result.current.mounted).toBe(false);
  });
});
