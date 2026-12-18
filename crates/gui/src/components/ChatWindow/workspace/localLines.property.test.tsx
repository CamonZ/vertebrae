import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { act, cleanup, render } from "@testing-library/react";
import type { RefObject } from "react";
import { afterEach, expect, test } from "vitest";
import type { LineRange, LocalLines } from "../../../bindings";
import { required } from "../../../test/required";
import { LOCAL_LINE_ATTRIBUTE, useLocalLines } from "./localLines";

const PATHS = ["a.ts", "b.ts", "c.ts"], DEL = 6, ADD = 8;
type Side = "additions" | "deletions";
function renderedDiff(path: string) {
  const element = document.createElement("div"), col = document.createElement("div");
  col.setAttribute("data-code", ""); col.setAttribute("data-unified", "");
  for (let i = 0; i < DEL + ADD; i++) for (const k of ["data-column-number", "data-line"]) {
    const row = document.createElement("div");
    row.setAttribute(k, ""); row.setAttribute("data-line-index", `${String(i)},${String(i)}`); col.append(row);
  }
  element.attachShadow({ mode: "open" }).append(col);
  const rowOf = (l: number, s: Side) => (s === "deletions" ? (l >= 1 && l <= DEL ? l - 1 : undefined) : l >= 1 && l <= ADD ? DEL + l - 1 : undefined);
  return { id: `item:${path}`, path, type: "diff" as const, element, instance: { getLineIndex: (l: number, s: Side) => { const i = rowOf(l, s); return i === undefined ? undefined : [i, i]; } } };
}
const painted = (item: ReturnType<typeof renderedDiff>) => [...required(item.element.shadowRoot).querySelectorAll("[data-line]")].map((row, i) => {
  const val = row.getAttribute(LOCAL_LINE_ATTRIBUTE), side: Side = i < DEL ? "deletions" : "additions";
  expect(required(row.previousElementSibling).hasAttribute(LOCAL_LINE_ATTRIBUTE)).toBe(val !== null);
  return { side, line: side === "deletions" ? i + 1 : i - DEL + 1, marked: val !== null, start: val === "start" };
});
function drawRanges(tc: hegel.TestCase, max: number): LineRange[] {
  const out: LineRange[] = [];
  for (let next = 1; next <= max && tc.draw(gs.booleans());) {
    const start = tc.draw(gs.integers({ minValue: next, maxValue: max })), end = tc.draw(gs.integers({ minValue: start, maxValue: max }));
    out.push({ start, end }); next = end + 2;
  }
  return out;
}

const Marks = ({ view, localLines }: { view: RefObject<never>; localLines: readonly LocalLines[] | null }) => { useLocalLines(view, localLines, (id) => id.slice("item:".length)); return null; };
afterEach(cleanup);

test("local-only rows are marked exactly where their ranges say, then cleared", async () => {
  await hegel.testAsync(async (tc) => {
    const items = PATHS.map(renderedDiff);
    const view = { current: { getInstance: () => ({ getRenderedItems: () => items }) } } as unknown as RefObject<never>;
    const draw = (): LocalLines[] => PATHS.filter(() => tc.draw(gs.booleans())).map((path) => ({ path, additions: drawRanges(tc, ADD + 2), deletions: drawRanges(tc, DEL + 2) }));
    const rendered = render(<Marks view={view} localLines={draw()} />);
    try {
      for (let step = 0; step < 3; step++) {
        const localLines = step === 2 ? null : draw();
        rendered.rerender(<Marks view={view} localLines={localLines} />);
        await act(async () => { await new Promise((r) => requestAnimationFrame(r)); });
        for (const item of items) {
          const file = localLines?.find((e) => e.path === item.path);
          for (const row of painted(item)) { expect(row.marked).toBe(!!file && file[row.side].some((r) => row.line >= r.start && row.line <= r.end)); expect(row.start).toBe(!!file && file[row.side].some((r) => r.start === row.line)); }
        }
      }
    } finally { rendered.unmount(); }
    for (const item of items) expect(painted(item).some((r) => r.marked)).toBe(false);
  }, { testCases: 60 });
});
