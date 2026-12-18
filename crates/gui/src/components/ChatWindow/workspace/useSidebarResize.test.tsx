import { act, fireEvent, render, screen } from "@testing-library/react";
import { StrictMode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { required } from "../../../test/required";
import { SIDEBAR_EASE_MS, SIDEBAR_FOLLOW_MS, useSidebarResize } from "./useSidebarResize";

interface Obs { node?: Element; notify: (w: number) => void; disconnect: ReturnType<typeof vi.fn<() => void>>; }
function stubEnv() {
  const records: Obs[] = [];
  vi.stubGlobal("PointerEvent", MouseEvent);
  vi.stubGlobal("ResizeObserver", class {
    r: Obs;
    constructor(cb: ResizeObserverCallback) {
      this.r = { notify: (width) => { cb([{ contentRect: { width } } as ResizeObserverEntry], this as unknown as ResizeObserver); }, disconnect: vi.fn() };
      records.push(this.r);
    }
    observe(node: Element) { this.r.node = node; }
    disconnect() { this.r.disconnect(); }
  });
  return records;
}
function Fixture({ id = "", ...opts }: Parameters<typeof useSidebarResize>[0] & { id?: string }) {
  const { containerRef, handleProps, resizeBy, cycleWidth, motion } = useSidebarResize(opts);
  return (
    <div key={id} ref={containerRef} data-resize={motion ?? "none"}>
      <div {...handleProps} />
      <button onClick={() => { resizeBy(1); }}>grow</button>
      <button onClick={() => { resizeBy(-1); }}>shrink</button>
      <button onClick={cycleWidth}>cycle</button>
    </div>
  );
}
const withCapture = (el: HTMLElement) => Object.assign(el, { setPointerCapture: vi.fn(), releasePointerCapture: vi.fn() });
beforeEach(() => { vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ width: 800 } as DOMRect); });
afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });

it("clamps pointer drags on resize, cancels cleanly, and supports right-side keyboard/wide grow", () => {
  const obs = stubEnv();
  const { unmount } = render(<Fixture />);
  const h = withCapture(screen.getByRole("separator"));
  fireEvent.pointerDown(h, { button: 0, clientX: 240 }); fireEvent.pointerMove(h, { clientX: 340 }); fireEvent.pointerUp(h);
  expect(h).toHaveFocus(); expect(h).toHaveAttribute("aria-valuenow", "340");
  act(() => { required(obs.at(-1)).notify(400); }); expect(h).toHaveAttribute("aria-valuenow", "220");
  act(() => { required(obs.at(-1)).notify(800); }); expect(h).toHaveAttribute("aria-valuenow", "340");
  fireEvent.pointerDown(h, { button: 0, clientX: 340 }); fireEvent.pointerCancel(h); fireEvent.pointerMove(h, { clientX: 700 });
  expect(h).toHaveAttribute("aria-valuenow", "340");
  unmount(); expect(required(obs.at(-1)).disconnect).toHaveBeenCalledOnce();

  render(<Fixture initial={560} side="right" label="Resize Changes panel" />);
  const r = withCapture(screen.getByRole("separator", { name: "Resize Changes panel" }));
  act(() => { required(obs.at(-1)).notify(2400); });
  fireEvent.pointerDown(r, { button: 0, clientX: 800 }); fireEvent.pointerMove(r, { clientX: -600 }); fireEvent.pointerUp(r);
  expect(r).toHaveAttribute("aria-valuenow", "1960");
  fireEvent.keyDown(r, { key: "End" }); expect(r).toHaveAttribute("aria-valuenow", "2218");
  fireEvent.keyDown(r, { key: "Home" }); fireEvent.keyDown(r, { key: "ArrowLeft" });
  expect(r).toHaveAttribute("aria-valuenow", "190");
});

it("tracks replacement containers in StrictMode and ignores retired observations", () => {
  const obs = stubEnv();
  const { rerender, unmount } = render(<StrictMode><Fixture id="" initial={560} side="right" /></StrictMode>);
  const retired = required(obs.at(-1));
  act(() => { retired.notify(320); }); expect(screen.getByRole("separator")).toHaveAttribute("aria-valuemax", "180");

  rerender(<StrictMode><Fixture id="/wt" initial={560} side="right" /></StrictMode>);
  const current = required(obs.at(-1));
  expect(current.node).not.toBe(retired.node); expect(retired.disconnect).toHaveBeenCalledOnce();
  const h = screen.getByRole("separator");
  expect(h).toHaveAttribute("aria-valuenow", "560");
  act(() => { retired.notify(0); }); expect(h).toHaveAttribute("aria-valuemax", "618");
  act(() => { current.notify(0); }); expect(h).toHaveAttribute("aria-valuenow", "180");
  act(() => { current.notify(1000); }); expect(h).toHaveAttribute("aria-valuenow", "560");
  unmount(); for (const o of obs) expect(o.disconnect).toHaveBeenCalledOnce();
});

it("resizes by tenths, cycles presets, and transitions ease/follow motion states", () => {
  vi.useFakeTimers(); stubEnv();
  try {
    const { container } = render(<Fixture initial={400} side="right" />);
    const [root, h] = [required(container.firstElementChild), withCapture(screen.getByRole("separator"))];
    const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
    press("grow"); expect(h).toHaveAttribute("aria-valuenow", "480"); expect(root).toHaveAttribute("data-resize", "ease");
    act(() => { vi.advanceTimersByTime(SIDEBAR_EASE_MS + 40); }); expect(root).toHaveAttribute("data-resize", "none");
    press("shrink"); press("shrink"); expect(h).toHaveAttribute("aria-valuenow", "320");
    for (const w of ["400", "533", "267"]) { press("cycle"); expect(h).toHaveAttribute("aria-valuenow", w); }
    fireEvent.pointerDown(h, { button: 0, clientX: 300, pointerId: 1 }); expect(root).toHaveAttribute("data-resize", "follow");
    fireEvent.pointerUp(h, { clientX: 250, pointerId: 1 });
    act(() => { vi.advanceTimersByTime(SIDEBAR_FOLLOW_MS + 40); }); expect(root).toHaveAttribute("data-resize", "none");
  } finally { vi.useRealTimers(); }
});
