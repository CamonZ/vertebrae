import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { commands } from "../../bindings";
import { ThreadFindContext } from "../thread/find";
import type { ChatMessage } from "../../stores/chatStore";
import { ChatMessages } from "./ChatMessages";

const ROW = 40;
const VIEW = 400;
const TOTAL = 200;
const at = "2026-01-01T00:00:00Z";
const message = (n: number): ChatMessage =>
  n % 2
    ? {
        kind: "assistant",
        itemId: `item-${String(n)}`,
        text: `Row ${String(n)}.`,
        timestamp: at,
      }
    : {
        kind: "user",
        inputId: `input-${String(n)}`,
        text: `Row ${String(n)}.`,
        timestamp: at,
      };
const history = (count = TOTAL) =>
  Array.from({ length: count }, (_, n) => message(n));

/** jsdom has no layout: every mounted row is ROW tall, stacked from the top. */
let top = 0;
const mounted = () => [
  ...document.querySelectorAll<HTMLElement>("[data-history-key]"),
];
const height = () => mounted().length * ROW;
const rect = (y: number, size: number) => ({
  top: y,
  bottom: y + size,
  left: 0,
  right: 100,
  width: 100,
  height: size,
  x: 0,
  y,
  toJSON: () => ({}),
});
const isViewport = (element: Element) =>
  element.getAttribute("data-testid") === "chat-messages-scroll";

let session = 0;
beforeEach(() => {
  top = 0;
  session++;
  vi.useFakeTimers();
  vi.spyOn(commands, "getLocalFileRoots").mockResolvedValue({
    status: "ok",
    data: [],
  });
  vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockImplementation(
    height
  );
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(VIEW);
  vi.spyOn(Element.prototype, "scrollTop", "get").mockImplementation(() => top);
  vi.spyOn(Element.prototype, "scrollTop", "set").mockImplementation(
    (next: number) => {
      top = Math.max(0, Math.min(next, height() - VIEW));
    }
  );
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(
    function (this: Element) {
      if (isViewport(this)) return rect(0, VIEW);
      const row = mounted().indexOf(this as HTMLElement);
      return row >= 0 ? rect(row * ROW - top, ROW) : rect(-top, height());
    }
  );
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const chat = (
  messages: ChatMessage[],
  find = "",
  activeCommentId: string | null = null
) => (
  <ThreadFindContext.Provider value={find}>
    <ChatMessages
      sessionId={`window-${String(session)}`}
      messages={messages}
      assistantLabel="Agent"
      isEmpty={false}
      isActive={false}
      isWaiting={false}
      activeCommentId={activeCommentId}
      streamingAssistant={null}
    />
  </ThreadFindContext.Provider>
);
const numbers = () =>
  mounted().map((row) => Number(/Row (\d+)\./.exec(row.textContent)?.[1]));
const run = (from: number, to: number) =>
  Array.from({ length: to - from + 1 }, (_, n) => from + n);
/** Where a row is in the view, whatever is mounted around it. */
const offset = (n: number) => numbers().indexOf(n) * ROW - top;
const step = (ms = 32) => {
  act(() => {
    vi.advanceTimersByTime(ms);
  });
};
const viewport = () => screen.getByTestId("chat-messages-scroll");
function fill() {
  for (let n = 0; n < 40 && mounted().length < TOTAL; n++) step(150);
}
/** Leave a chat with this row at the top of the view. */
function leaveAt(n: number) {
  const view = render(chat(history()));
  fill();
  fireEvent.wheel(viewport(), { deltaY: -1 });
  top = n * ROW - 10;
  fireEvent.scroll(viewport());
  view.unmount();
  top = 0;
}

it("opens a long chat at its end with few rows, then mounts the rest without moving them", () => {
  render(chat(history()));
  expect(numbers().length).toBeLessThan(TOTAL / 4);
  expect(offset(TOTAL - 1)).toBe(VIEW - ROW);
  let previous = mounted().length;
  while (mounted().length < TOTAL) {
    step(150);
    expect(mounted().length).toBeGreaterThan(previous);
    previous = mounted().length;
    expect(offset(TOTAL - 1)).toBe(VIEW - ROW);
  }
  expect(numbers()).toEqual(run(0, TOTAL - 1));
});

it("returns to the row the user was reading, and keeps it still while filling both sides", () => {
  leaveAt(90);
  render(chat(history()));
  expect(numbers().length).toBeLessThan(TOTAL / 2);
  while (mounted().length < TOTAL) {
    expect(offset(90)).toBe(10);
    step(150);
  }
  expect(offset(90)).toBe(10);
  expect(numbers()).toEqual(run(0, TOTAL - 1));
});

it("keeps the reading position when the user leaves again before the rest is mounted", () => {
  leaveAt(90);
  render(chat(history())).unmount();
  top = 0;
  render(chat(history()));
  expect(offset(90)).toBe(10);
});

it("shows live rows that arrive while the history is still being mounted", () => {
  const view = render(chat(history()));
  view.rerender(chat(history(TOTAL + 3)));
  expect(numbers().slice(-3)).toEqual([TOTAL, TOTAL + 1, TOTAL + 2]);
  fill();
  step(150);
  expect(numbers()).toEqual(run(0, TOTAL + 2));
});

it("shows the end of a transcript that a refresh shortened", () => {
  const view = render(chat(history()));
  view.rerender(chat(history(40)));
  expect(numbers()).toContain(39);
  fill();
  expect(numbers()).toEqual(run(0, 39));
});

it("mounts everything at once for find, Home and select all", () => {
  const view = render(chat(history()));
  view.rerender(chat(history(), "row 3"));
  expect(mounted()).toHaveLength(TOTAL);
  view.unmount();
  for (const key of [{ key: "Home" }, { key: "a", metaKey: true }]) {
    session++;
    const other = render(chat(history()));
    expect(mounted().length).toBeLessThan(TOTAL);
    fireEvent.keyDown(viewport(), key);
    expect(mounted()).toHaveLength(TOTAL);
    other.unmount();
  }
});

it("keeps every row and the position reached in find when find closes early", () => {
  const view = render(chat(history()));
  view.rerender(chat(history(), "row 3"));
  fireEvent.wheel(viewport(), { deltaY: -1 });
  top = 3 * ROW - 10;
  fireEvent.scroll(viewport());
  view.rerender(chat(history()));
  expect(mounted()).toHaveLength(TOTAL);
  expect(offset(3)).toBe(10);
  step(150);
  expect(mounted()).toHaveLength(TOTAL);
  expect(offset(3)).toBe(10);
});

it.each(["on mount", "while filling"])(
  "keeps every row and the position when a comment active %s is dismissed",
  (when) => {
    const view = render(
      chat(history(), "", when === "on mount" ? "comment" : null)
    );
    view.rerender(chat(history(), "", "comment"));
    expect(mounted()).toHaveLength(TOTAL);
    fireEvent.wheel(viewport(), { deltaY: -1 });
    top = 50 * ROW - 10;
    fireEvent.scroll(viewport());
    view.rerender(chat(history()));
    expect(mounted()).toHaveLength(TOTAL);
    expect(offset(50)).toBe(10);
    step(150);
    expect(mounted()).toHaveLength(TOTAL);
    expect(offset(50)).toBe(10);
  }
);

it("mounts a short chat whole", () => {
  render(chat(history(20)));
  expect(numbers()).toEqual(run(0, 19));
});
