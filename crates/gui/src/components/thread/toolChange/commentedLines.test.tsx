import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { RefObject } from "react";
import {
  COMMENTED_LINE_ATTRIBUTE,
  COMMENT_END_ATTRIBUTE,
  COMMENTED_LINES_CSS,
  useCommentedLines,
  type CommentedRange,
} from "./commentedLines";

function renderedDiff(id: string, lines: number) {
  const element = document.createElement("div");
  const root = element.attachShadow({ mode: "open" });
  const column = document.createElement("div");
  column.setAttribute("data-code", "");
  column.setAttribute("data-unified", "");
  for (let i = 0; i < lines; i++) {
    for (const kind of ["data-column-number", "data-line"]) {
      const row = document.createElement("div");
      row.setAttribute(kind, "");
      row.setAttribute("data-line-index", `${String(i)},${String(i)}`);
      column.append(row);
    }
  }
  root.append(column);
  return {
    id,
    type: "diff" as const,
    element,
    instance: {
      getLineIndex: (line: number, side: string) =>
        side === "additions" && line >= 1 && line <= lines ? [line - 1, line - 1] : undefined,
    },
  };
}

const viewWith = (items: ReturnType<typeof renderedDiff>[]) =>
  ({ current: { getInstance: () => ({ getRenderedItems: () => items }) } }) as unknown as RefObject<never>;

function Marks({ view, ranges, onSchedule }: { view: RefObject<never>; ranges: (id: string) => readonly CommentedRange[]; onSchedule?: (s: () => void) => void }) {
  const schedule = useCommentedLines(view, ranges);
  onSchedule?.(schedule);
  return null;
}

function marks(item: ReturnType<typeof renderedDiff>): string[] {
  const root = item.element.shadowRoot;
  if (!root) throw new Error("missing shadowRoot");
  return [...root.querySelectorAll("[data-line]")].map((row) => {
    const mark = row.getAttribute(COMMENTED_LINE_ATTRIBUTE);
    expect(row.previousElementSibling?.getAttribute(COMMENTED_LINE_ATTRIBUTE)).toBe(mark);
    return mark === null ? "" : mark === "active" ? "A" : "-";
  });
}

const r = (start: number, end: number, active = false, side: CommentedRange["side"] = "additions"): CommentedRange => ({ side, start, end, active });

beforeEach(() => { vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame"] }); });
afterEach(() => { cleanup(); vi.useRealTimers(); });

describe("useCommentedLines & CSS", () => {
  it("styles end glyph without circles and preserves glyph width when active", () => {
    const endRule = COMMENTED_LINES_CSS.slice(COMMENTED_LINES_CSS.indexOf(`[${COMMENT_END_ATTRIBUTE}]::after`));
    expect(COMMENTED_LINES_CSS).not.toMatch(/border-radius:\s*50%/);
    expect(endRule).toMatch(/inset-inline-start:\s*6px/);
    expect(endRule).toMatch(/mask:/);
    expect(endRule).toMatch(/width:\s*10px/);
    expect(COMMENTED_LINES_CSS).toMatch(/--review-comment-glyph-opacity:\s*1/);
  });

  it("marks commented ranges, end line numbers, updates, and clears on unmount", () => {
    const item = renderedDiff("a", 8);
    const view = viewWith([item]);
    const initial = [r(2, 3), r(5, 6, true), r(6, 7)];
    const { rerender, unmount } = render(<Marks view={view} ranges={() => initial} />);
    act(() => { vi.runOnlyPendingTimers(); });
    expect(marks(item)).toEqual(["", "-", "-", "", "A", "A", "-", ""]);
    const root = item.element.shadowRoot;
    const ends = [...(root?.querySelectorAll("[data-column-number]") ?? [])].map((el) => el.hasAttribute(COMMENT_END_ATTRIBUTE));
    expect(ends).toEqual([false, false, true, false, false, true, true, false]);

    const next = [r(4, 4, true)];
    rerender(<Marks view={view} ranges={() => next} />);
    act(() => { vi.runOnlyPendingTimers(); });
    expect(marks(item)).toEqual(["", "", "", "A", "", "", "", ""]);

    unmount();
    expect(marks(item)).toEqual(["", "", "", "", "", "", "", ""]);
    expect(root?.querySelectorAll(`[${COMMENT_END_ATTRIBUTE}]`)).toHaveLength(0);
  });

  it("re-marks after Pierre replaces shadow rows when scheduled", () => {
    const item = renderedDiff("a", 2);
    let schedule: () => void = () => undefined;
    const ranges = [r(1, 2)];
    render(<Marks view={viewWith([item])} ranges={() => ranges} onSchedule={(s) => { schedule = s; }} />);
    act(() => { vi.runOnlyPendingTimers(); });
    const fresh = renderedDiff("a", 2);
    item.element.shadowRoot?.replaceChildren(...(fresh.element.shadowRoot?.childNodes ?? []));
    expect(marks(item)).toEqual(["", ""]);
    act(() => { schedule(); vi.runOnlyPendingTimers(); });
    expect(marks(item)).toEqual(["-", "-"]);
  });
});
