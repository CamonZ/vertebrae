import { act, render, screen } from "@testing-library/react";
import { useRef } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FAR_VIEWPORT_MARGIN_PX, NEAR_VIEWPORT_DWELL_MS, NEAR_VIEWPORT_MARGIN_PX, useNearViewport } from "./useNearViewport";

interface Instance { callback: IntersectionObserverCallback; margin: number; root: Element | Document | null | undefined; targets: Set<Element>; disconnected: boolean }
let instances: Instance[] = [];

function stubObserver() {
  instances = [];
  vi.stubGlobal("IntersectionObserver", class {
    instance: Instance;
    constructor(callback: IntersectionObserverCallback, options: IntersectionObserverInit) {
      this.instance = { callback, margin: parseInt(options.rootMargin ?? "0", 10), root: options.root, targets: new Set(), disconnected: false };
      instances.push(this.instance);
    }
    observe(target: Element) { this.instance.targets.add(target); }
    unobserve(target: Element) { this.instance.targets.delete(target); }
    disconnect() { this.instance.disconnected = true; }
  });
}

function fire(margin: number, isIntersecting: boolean) {
  const inst = instances.find((i) => i.margin === margin);
  if (!inst) throw new Error(`missing observer for margin ${String(margin)}`);
  act(() => {
    inst.callback([...inst.targets].map((target) => ({ target, isIntersecting }) as IntersectionObserverEntry), {} as IntersectionObserver);
  });
}

function Probe({ top = 0 }: { top?: number }) {
  const ref = useRef<HTMLDivElement>(null);
  const near = useNearViewport(ref);
  return (
    <div style={{ overflowY: "auto" }} data-testid="scroller">
      <div ref={(el) => { ref.current = el; if (el) el.getBoundingClientRect = () => ({ top, bottom: top + 100 }) as DOMRect; }}>{near ? "near" : "far"}</div>
    </div>
  );
}

afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

describe("useNearViewport", () => {
  it("falls back without IntersectionObserver, shares/disconnects observers, and enforces dwell + hysteresis", () => {
    vi.stubGlobal("IntersectionObserver", undefined);
    const fallback = render(<Probe top={100_000} />);
    expect(screen.getByText("near")).toBeInTheDocument();
    fallback.unmount();

    stubObserver();
    const nearView = render(<Probe />);
    expect(screen.getByText("near")).toBeInTheDocument();
    expect(instances).toHaveLength(2);
    expect(instances[0]?.root).toBe(screen.getByTestId("scroller"));
    nearView.unmount();
    expect(instances.every((i) => i.disconnected)).toBe(true);

    vi.useFakeTimers();
    stubObserver();
    render(<Probe top={100_000} />);
    expect(screen.getByText("far")).toBeInTheDocument();

    fire(NEAR_VIEWPORT_MARGIN_PX, true);
    act(() => { vi.advanceTimersByTime(NEAR_VIEWPORT_DWELL_MS - 1); });
    fire(NEAR_VIEWPORT_MARGIN_PX, false);
    act(() => { vi.advanceTimersByTime(NEAR_VIEWPORT_DWELL_MS); });
    expect(screen.getByText("far")).toBeInTheDocument();

    fire(NEAR_VIEWPORT_MARGIN_PX, true);
    expect(screen.getByText("far")).toBeInTheDocument();
    act(() => { vi.advanceTimersByTime(NEAR_VIEWPORT_DWELL_MS); });
    expect(screen.getByText("near")).toBeInTheDocument();

    fire(NEAR_VIEWPORT_MARGIN_PX, false);
    fire(FAR_VIEWPORT_MARGIN_PX, true);
    expect(screen.getByText("near")).toBeInTheDocument();
    fire(FAR_VIEWPORT_MARGIN_PX, false);
    expect(screen.getByText("far")).toBeInTheDocument();
  });
});
