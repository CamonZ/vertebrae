import { required } from "../../test/required";
import { act, fireEvent, render } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { ChatMessages } from "./ChatMessages";
import type { ChatMessage } from "../../stores/chatStore";

vi.mock("../ThinkingLine", async (original) => ({ ...(await original<typeof import("../ThinkingLine")>()), ThinkingLine: () => null }));

function browser(height = 1200, viewport = 100) {
  vi.useFakeTimers();
  let hidden = false, top = 0, queuedScroll = false, queuedResize = false, writes = 0;
  let messages: ChatMessage[] = [], sessionId = "scroll-session", visible = true;
  let load: (() => Promise<boolean>) | undefined;
  vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
  const observers: { deliver: () => void; targets: Element[] }[] = [];
  class ScheduledResizeObserver {
    targets: Element[] = [];
    constructor(cb: () => void) { observers.push({ deliver: cb, targets: this.targets }); }
    observe(t: Element) { this.targets.push(t); }
    disconnect() {}
  }
  vi.stubGlobal("ResizeObserver", ScheduledResizeObserver);

  const props = () => ({
    sessionId, messages, assistantLabel: "Agent", isEmpty: false, isActive: true,
    isWaiting: true, streamingAssistant: null, isVisible: visible,
    hasOlderMessages: true, onLoadOlderMessages: load,
  });
  const view = render(<ChatMessages {...props()} />);
  const container = view.getByTestId("chat-messages-scroll");
  const max = () => Math.max(0, height - viewport);
  const clamp = (v: number) => Math.max(0, Math.min(v, max()));
  Object.defineProperties(container, {
    clientHeight: { configurable: true, get: () => viewport },
    scrollHeight: { configurable: true, get: () => height },
    scrollTop: {
      configurable: true, get: () => top,
      set: (v: number) => { writes++; const next = clamp(v); if (top !== next) queuedScroll = true; top = next; },
    },
  });
  const scroll = () => { if (queuedScroll) { queuedScroll = false; fireEvent.scroll(container); } };
  const resize = () => { if (queuedResize) { queuedResize = false; act(() => observers.at(-1)?.deliver()); } };
  const tick = () => act(() => vi.advanceTimersByTime(32));
  const rerender = () => { view.rerender(<ChatMessages {...props()} />); };
  return {
    container, observers, max, tick, scroll, resize, unmount: view.unmount,
    get height() { return height; },
    get top() { return top; },
    get writes() { return writes; },
    deliverRetiredObservers: () => { act(() => { for (const o of observers) o.deliver(); }); },
    settle() { resize(); tick(); scroll(); tick(); scroll(); },
    geometry(nextH: number, nextV = viewport) {
      height = nextH; viewport = nextV;
      const next = clamp(top); if (next !== top) queuedScroll = true; top = next; queuedResize = true;
    },
    user(v: number, input: "wheel" | "touch" | "keyboard" | "scrollbar" = "wheel") {
      if (v < top) {
        if (input === "wheel") fireEvent.wheel(container, { deltaY: -1 });
        else if (input === "touch") fireEvent.touchStart(container);
        else if (input === "keyboard") fireEvent.keyDown(container, { key: "PageUp" });
        else fireEvent.pointerDown(container);
      }
      top = clamp(v); queuedScroll = true; scroll();
      fireEvent.touchEnd(container); fireEvent.pointerUp(container);
    },
    elastic(v: number) { top = v; queuedScroll = true; scroll(); },
    update() { messages = [...messages, { kind: "user", text: "t", timestamp: "now" }]; rerender(); },
    hidden(v: boolean) { hidden = v; fireEvent(document, new Event("visibilitychange")); },
    visibility(v: boolean) { visible = v; rerender(); },
    switchSession() { sessionId += "-next"; messages = []; rerender(); },
    async prepend(delta: number) {
      if (!visible || top > 240) return false;
      let resolve!: (applied: boolean) => void;
      load = () => new Promise<boolean>((done) => { resolve = done; });
      rerender(); fireEvent.wheel(container, { deltaY: -1 });
      height += delta; messages = [{ kind: "user", text: "older", timestamp: "before" }, ...messages];
      rerender(); await act(async () => { resolve(true); });
      load = undefined; rerender(); scroll(); return true;
    },
  };
}

afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

it.each(["messages", "resize"])("follows growth before a queued scroll event (%s)", (source) => {
  const b = browser(); b.settle();
  b.user(500); b.user(1080); b.tick();
  b.geometry(1400); if (source === "messages") b.update(); else b.resize();
  fireEvent.scroll(b.container); b.settle();
  expect(b.top).toBe(1300); b.unmount();
});

it("cancels follow on upward scroll, resumes near bottom, and follows elastic/shrink/reflow", () => {
  const b = browser(); b.settle();
  b.geometry(1400); b.resize(); b.user(700); b.tick(); expect(b.top).toBe(700);
  b.user(1280); b.tick(); expect(b.top).toBe(1300);
  b.elastic(1380); b.elastic(1300); b.geometry(800); b.scroll(); b.settle();
  b.geometry(1500, 250); b.settle();
  expect(b.top).toBe(1250); expect(required(b.observers[0]).targets).toContain(b.container);
  b.unmount();
});

it.each(["wheel first", "scroll first"])("preserves reading position across resize (%s)", (order) => {
  const b = browser(); b.settle();
  if (order === "wheel first") fireEvent.wheel(b.container, { deltaY: -1080 });
  b.container.scrollTop = 20; b.scroll();
  if (order === "scroll first") fireEvent.wheel(b.container, { deltaY: -1080 });
  b.geometry(1400); b.settle(); expect(b.top).toBe(20);
  b.container.scrollTop = b.max(); b.scroll(); b.geometry(1500); b.settle();
  expect(b.top).toBe(b.max()); b.unmount();
});

it.each(["touch", "scrollbar"] as const)("preserves %s reading intent inside tolerance and after release", (input) => {
  const b = browser(); b.settle();
  const down = () => input === "touch" ? fireEvent.touchStart(b.container) : fireEvent.pointerDown(b.container);
  down(); b.container.scrollTop = 1090; b.scroll(); b.tick();
  b.container.scrollTop = 1050; b.scroll(); fireEvent.touchEnd(b.container); fireEvent.pointerUp(b.container);
  b.geometry(1400); b.settle(); expect(b.top).toBe(1050);
  down(); b.container.scrollTop = 500; fireEvent.touchEnd(b.container); fireEvent.pointerUp(b.container);
  b.scroll(); b.geometry(1600); b.settle(); expect(b.top).toBe(500); b.unmount();
});

it("handles viewport clamping regressions, prepend compensation, and lifecycle isolation", async () => {
  const b = browser(0, 100); b.settle();
  b.geometry(101); b.update(); b.tick(); b.user(b.max() - 0.5, "touch"); expect(b.top).toBe(0.5);
  b.geometry(101, 101); b.geometry(126, 101); b.update(); b.scroll(); b.hidden(false); b.visibility(true); b.settle();
  expect(b.top).toBe(25);
  await b.prepend(1); b.resize(); b.tick(); b.scroll(); expect(b.top).toBe(26);
  const old = required(b.observers[0]); b.switchSession(); b.settle(); b.user(0);
  const w1 = b.writes; act(() => { old.deliver(); }); b.tick(); expect(b.writes).toBe(w1);
  b.unmount(); const w2 = b.writes; b.deliverRetiredObservers(); b.tick(); expect(b.writes).toBe(w2);
});

it("generated schedules preserve following, reading positions, prepends and lifecycle isolation", () =>
  hegel.testAsync(async (tc) => {
    const events = tc.draw(gs.arrays(gs.record({
      input: gs.sampledFrom(["wheel", "touch", "keyboard", "scrollbar"] as const),
      kind: gs.sampledFrom(["text", "panel", "viewport", "shrink", "scroll", "resize", "timer", "user", "elastic", "hidden", "visible", "session", "prepend"] as const),
      size: gs.integers({ minValue: 0, maxValue: 2000 }),
      gap: gs.sampledFrom([0, 0.5, 23.5, 24, 24.5, 100, 500]),
    }), { minSize: 1, maxSize: 35 }));
    const b = browser(tc.draw(gs.sampledFrom([0, 80, 100, 1200, 4000])));
    let following = true, expected = 0;
    try {
      b.settle(); expected = b.max();
      for (const e of events) {
        const wasFollowing = following, beforeEvent = b.top;
        if (e.kind === "text") { b.geometry(b.height + e.size); b.update(); }
        else if (e.kind === "panel") b.geometry(b.height + e.size);
        else if (e.kind === "viewport") b.geometry(b.height, 50 + e.size);
        else if (e.kind === "shrink") b.geometry(e.size);
        else if (e.kind === "scroll") b.scroll();
        else if (e.kind === "resize") b.resize();
        else if (e.kind === "timer") b.tick();
        else if (e.kind === "user") {
          b.scroll(); const before = b.top, m = b.max(), target = Math.max(0, m - e.gap);
          b.user(target, e.input);
          if (m - target <= 24) { if (target > before) following = true; } else if (target < before) following = false;
        } else if (e.kind === "elastic") {
          const m = b.max(); if (following && b.top === m) { b.elastic(m + e.gap); b.elastic(m); }
        } else if (e.kind === "hidden") b.hidden(e.size % 2 === 0);
        else if (e.kind === "visible") b.visibility(e.size % 2 === 0);
        else if (e.kind === "session") {
          const retired = required(b.observers.at(-1)); b.switchSession(); following = true; act(() => { retired.deliver(); });
        } else {
          const before = b.top; if (!(await b.prepend(e.size))) continue;
          following = false; expect(b.top).toBe(Math.min(before + e.size, b.max()));
        }
        if (!wasFollowing && !following && e.kind !== "user" && e.kind !== "prepend") expect(b.top).toBe(Math.min(beforeEvent, b.max()));
        if (!following) { expected = b.top; b.resize(); b.tick(); b.scroll(); expect(b.top).toBe(expected); }
      }
      b.hidden(false); b.visibility(true); b.settle();
      expect(b.top).toBe(following ? b.max() : expected);
      b.geometry(b.height + 100); b.resize(); b.unmount();
      const writes = b.writes; b.deliverRetiredObservers(); b.tick(); expect(b.writes).toBe(writes);
    } finally { b.unmount(); vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); }
  }, { testCases: 250 }), 30_000);
