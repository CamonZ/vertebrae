import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { DIFFS_TAG_NAME } from "@pierre/diffs";
import { expect, test } from "vitest";
import { selectInShadowTreeLikeWebKit } from "../../../test/composedRanges";
import { required } from "../../../test/required";
import { clickedCodeLine, type DiffLine } from "./changesCursorPointer";

type View = Parameters<typeof clickedCodeLine>[1];

function renderFile(lines: readonly string[]) {
  const host = document.createElement(DIFFS_TAG_NAME);
  document.body.append(host);
  const col = document.createElement("div");
  col.setAttribute("data-code", ""); col.setAttribute("data-additions", "");
  const rows = lines.map((line, i) => {
    const element = document.createElement("div"), text = document.createTextNode(line);
    element.setAttribute("data-line", String(i + 1)); element.append(text); col.append(element);
    return { element, text };
  });
  (host.shadowRoot ?? host.attachShadow({ mode: "open" })).append(col);
  const view = { getInstance: () => ({ getRenderedItems: () => [{ id: "f.ts", type: "diff", element: host }] }) } as unknown as View;
  return { host, rows, view };
}

test("a click ending a drag inside a diff file never places the line cursor", () => {
  hegel.test((tc) => {
    const lines = tc.draw(gs.arrays(gs.text({ minSize: 1, maxSize: 12 }), { minSize: 1, maxSize: 12 }));
    const point = () => {
      const row = tc.draw(gs.integers({ minValue: 0, maxValue: lines.length - 1 }));
      return { row, offset: tc.draw(gs.integers({ minValue: 0, maxValue: required(lines[row]).length })) };
    };
    const [a, b] = [point(), point()];
    const [start, end] = a.row < b.row || (a.row === b.row && a.offset <= b.offset) ? [a, b] : [b, a];
    const clickedRow = tc.draw(gs.integers({ minValue: 0, maxValue: lines.length - 1 }));
    const { host, rows, view } = renderFile(lines);
    const range = document.createRange();
    range.setStart(required(rows[start.row]).text, start.offset);
    range.setEnd(required(rows[end.row]).text, end.offset);
    const selection = selectInShadowTreeLikeWebKit(range);
    try {
      let clicked: DiffLine | null = null;
      const onClick = (e: MouseEvent) => { clicked = clickedCodeLine(e, view); };
      document.addEventListener("click", onClick);
      required(rows[clickedRow]).element.dispatchEvent(new MouseEvent("click", { bubbles: true, composed: true, button: 0 }));
      document.removeEventListener("click", onClick);
      expect(clicked).toEqual(range.collapsed ? { id: "f.ts", line: clickedRow + 1, side: "additions" } : null);
    } finally { selection.mockRestore(); host.remove(); }
  }, { testCases: 200 });
});
