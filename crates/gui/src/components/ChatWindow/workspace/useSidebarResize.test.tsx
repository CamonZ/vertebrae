import { act, fireEvent, render, screen } from "@testing-library/react";
import { StrictMode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  SIDEBAR_EASE_MS,
  SIDEBAR_FOLLOW_MS,
  useSidebarResize,
} from "./useSidebarResize";

beforeEach(() => {
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
    width: 800,
  } as DOMRect);
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it("clamps captured pointer drags on window shrink and restores the preferred width", () => {
  let observe!: (width: number) => void;
  const disconnect = vi.fn();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: ResizeObserverCallback) {
        observe = (width) =>
          callback(
            [{ contentRect: { width } } as ResizeObserverEntry],
            this as unknown as ResizeObserver
          );
      }
      observe() {}
      disconnect = disconnect;
    }
  );
  vi.stubGlobal("PointerEvent", MouseEvent);

  function Fixture() {
    const { containerRef, handleProps } = useSidebarResize();
    return (
      <div ref={containerRef}>
        <div {...handleProps} />
      </div>
    );
  }

  const { unmount } = render(<Fixture />);
  const handle = screen.getByRole("separator");
  handle.setPointerCapture = vi.fn();
  handle.releasePointerCapture = vi.fn();

  fireEvent.pointerDown(handle, { button: 0, clientX: 240 });

  expect(handle).toHaveFocus();

  fireEvent.pointerMove(handle, { clientX: 340 });

  expect(handle).toHaveAttribute("aria-valuenow", "340");
  fireEvent.pointerUp(handle);

  act(() => observe(400));
  expect(handle).toHaveAttribute("aria-valuenow", "220");
  act(() => observe(800));
  expect(handle).toHaveAttribute("aria-valuenow", "340");

  fireEvent.pointerDown(handle, { button: 0, clientX: 340 });
  fireEvent.pointerCancel(handle);
  fireEvent.pointerMove(handle, { clientX: 700 });
  expect(handle).toHaveAttribute("aria-valuenow", "340");
  unmount();

  expect(disconnect).toHaveBeenCalledOnce();
});

it("resizes the right Changes panel with keyboard direction and a usable minimum", () => {
  function Fixture() {
    const { containerRef, handleProps } = useSidebarResize({
      initial: 450,
      side: "right",
      label: "Resize Changes panel",
    });

    return (
      <div ref={containerRef}>
        <div {...handleProps} />
      </div>
    );
  }

  render(<Fixture />);

  const handle = screen.getByRole("separator", {
    name: "Resize Changes panel",
  });

  fireEvent.keyDown(handle, { key: "ArrowLeft" });

  expect(handle).toHaveAttribute("aria-valuenow", "460");

  fireEvent.keyDown(handle, { key: "Home" });

  expect(handle).toHaveAttribute("aria-valuenow", "180");

  fireEvent.keyDown(handle, { key: "ArrowRight" });

  expect(handle).toHaveAttribute("aria-valuenow", "180");
});

it("lets the Changes splitter grow beyond fixed pixel and percentage caps", () => {
  let observe!: (width: number) => void;

  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: ResizeObserverCallback) {
        observe = (width) =>
          callback(
            [{ contentRect: { width } } as ResizeObserverEntry],
            this as unknown as ResizeObserver
          );
      }
      observe() {}
      disconnect() {}
    }
  );
  vi.stubGlobal("PointerEvent", MouseEvent);

  function Fixture() {
    const { containerRef, handleProps } = useSidebarResize({
      initial: 560,
      side: "right",
    });

    return (
      <div ref={containerRef}>
        <div {...handleProps} />
      </div>
    );
  }

  render(<Fixture />);

  const handle = screen.getByRole("separator");

  handle.setPointerCapture = vi.fn();
  handle.releasePointerCapture = vi.fn();
  act(() => observe(2400));

  fireEvent.pointerDown(handle, { button: 0, clientX: 800 });
  fireEvent.pointerMove(handle, { clientX: -600 });

  expect(handle).toHaveAttribute("aria-valuenow", "1960");

  fireEvent.pointerUp(handle);
  fireEvent.keyDown(handle, { key: "End" });

  expect(handle).toHaveAttribute("aria-valuenow", "2218");

  act(() => observe(800));

  expect(handle).toHaveAttribute("aria-valuenow", "618");

  act(() => observe(2400));

  expect(handle).toHaveAttribute("aria-valuenow", "2218");
});

it("tracks replacement containers, ignores retired observations, and restores resizing", () => {
  const observations: {
    node?: Element;
    notify: (width: number) => void;
    disconnect: () => void;
  }[] = [];
  vi.stubGlobal(
    "ResizeObserver",
    class {
      record: (typeof observations)[number];
      constructor(callback: ResizeObserverCallback) {
        this.record = {
          notify: (width) =>
            callback(
              [{ contentRect: { width } } as ResizeObserverEntry],
              this as unknown as ResizeObserver
            ),
          disconnect: vi.fn(),
        };
        observations.push(this.record);
      }
      observe(node: Element) {
        this.record.node = node;
      }
      disconnect() {
        this.record.disconnect();
      }
    }
  );
  vi.stubGlobal("PointerEvent", MouseEvent);
  function Fixture({ association }: { association: string }) {
    const { containerRef, handleProps } = useSidebarResize({
      initial: 560,
      side: "right",
    });
    return (
      <div key={association} ref={containerRef}>
        <div {...handleProps} />
      </div>
    );
  }
  const { rerender, unmount } = render(
    <StrictMode>
      <Fixture association="" />
    </StrictMode>
  );
  const retired = observations.at(-1)!;
  act(() => retired.notify(320));
  expect(screen.getByRole("separator")).toHaveAttribute("aria-valuemax", "180");

  rerender(
    <StrictMode>
      <Fixture association="/worktree" />
    </StrictMode>
  );
  const current = observations.at(-1)!;
  expect(current.node).not.toBe(retired.node);
  expect(retired.node?.isConnected).toBe(false);
  expect(retired.disconnect).toHaveBeenCalledOnce();
  const handle = screen.getByRole("separator");
  // Replacement is measured immediately, without waiting for its first observation.
  expect(handle).toHaveAttribute("aria-valuenow", "560");
  act(() => retired.notify(0));
  expect(handle).toHaveAttribute("aria-valuemax", "618");
  fireEvent.keyDown(handle, { key: "ArrowLeft" });
  expect(handle).toHaveAttribute("aria-valuenow", "570");
  handle.setPointerCapture = vi.fn();
  handle.releasePointerCapture = vi.fn();
  fireEvent.pointerDown(handle, { button: 0, clientX: 600 });
  fireEvent.pointerMove(handle, { clientX: 580 });
  fireEvent.pointerUp(handle);
  expect(handle).toHaveAttribute("aria-valuenow", "590");

  act(() => current.notify(0));
  expect(handle).toHaveAttribute("aria-valuenow", "180");
  act(() => current.notify(362));
  expect(handle).toHaveAttribute("aria-valuemin", "180");
  expect(handle).toHaveAttribute("aria-valuemax", "180");
  act(() => current.notify(1000));
  expect(handle).toHaveAttribute("aria-valuenow", "590");
  unmount();
  for (const observation of observations) {
    expect(observation.disconnect).toHaveBeenCalledOnce();
  }
});

it("resizes the Changes panel by tenths and cycles preset widths", () => {
  function Fixture() {
    const { containerRef, handleProps, resizeBy, cycleWidth } =
      useSidebarResize({ initial: 400, side: "right" });
    return (
      <div ref={containerRef}>
        <div {...handleProps} />
        <button onClick={() => resizeBy(1)}>grow</button>
        <button onClick={() => resizeBy(-1)}>shrink</button>
        <button onClick={cycleWidth}>cycle</button>
      </div>
    );
  }
  render(<Fixture />);
  const handle = screen.getByRole("separator");
  const press = (name: string) =>
    fireEvent.click(screen.getByRole("button", { name }));

  press("grow");
  expect(handle).toHaveAttribute("aria-valuenow", "480");
  press("shrink");
  press("shrink");
  expect(handle).toHaveAttribute("aria-valuenow", "320");
  // ⅓, ½, ⅔ of 800px, then back to ⅓.
  press("cycle");
  expect(handle).toHaveAttribute("aria-valuenow", "400");
  press("cycle");
  expect(handle).toHaveAttribute("aria-valuenow", "533");
  press("cycle");
  expect(handle).toHaveAttribute("aria-valuenow", "267");
});

it("eases keyboard jumps and trails drags, settling once each ends", () => {
  vi.useFakeTimers();
  vi.stubGlobal("PointerEvent", MouseEvent);
  function Fixture() {
    const { containerRef, handleProps, resizeBy, cycleWidth, motion } =
      useSidebarResize({ initial: 400, side: "right" });
    return (
      <div ref={containerRef} data-resize={motion ?? "none"}>
        <div {...handleProps} />
        <button onClick={() => resizeBy(1)}>grow</button>
        <button onClick={cycleWidth}>cycle</button>
      </div>
    );
  }
  const { container } = render(<Fixture />);
  const root = container.firstElementChild!;
  const handle = screen.getByRole("separator");
  handle.setPointerCapture = vi.fn();
  handle.releasePointerCapture = vi.fn();
  const elapse = (ms: number) => {
    act(() => {
      vi.advanceTimersByTime(ms);
    });
  };

  try {
    expect(root).toHaveAttribute("data-resize", "none");
    fireEvent.click(screen.getByRole("button", { name: "grow" }));
    expect(root).toHaveAttribute("data-resize", "ease");
    elapse(SIDEBAR_EASE_MS + 40);
    expect(root).toHaveAttribute("data-resize", "none");

    fireEvent.click(screen.getByRole("button", { name: "cycle" }));
    expect(root).toHaveAttribute("data-resize", "ease");
    fireEvent.pointerDown(handle, { button: 0, clientX: 300, pointerId: 1 });
    expect(root).toHaveAttribute("data-resize", "follow");
    elapse(SIDEBAR_EASE_MS + 40);
    fireEvent.pointerMove(handle, { clientX: 250, pointerId: 1 });
    expect(root).toHaveAttribute("data-resize", "follow");

    fireEvent.pointerUp(handle, { clientX: 250, pointerId: 1 });
    expect(root).toHaveAttribute("data-resize", "follow");
    elapse(SIDEBAR_FOLLOW_MS + 40);
    expect(root).toHaveAttribute("data-resize", "none");

    fireEvent.keyDown(handle, { key: "End" });
    expect(root).toHaveAttribute("data-resize", "ease");
    elapse(SIDEBAR_EASE_MS + 40);
    fireEvent.keyDown(handle, { key: "ArrowLeft" });
    expect(root).toHaveAttribute("data-resize", "none");
  } finally {
    vi.useRealTimers();
  }
});
