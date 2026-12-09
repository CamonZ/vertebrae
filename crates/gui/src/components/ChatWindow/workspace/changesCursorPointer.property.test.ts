import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { DIFFS_TAG_NAME } from "@pierre/diffs";
import { expect, test } from "vitest";
import { selectInShadowTreeLikeWebKit } from "../../../test/composedRanges";
import { clickedCodeLine, type DiffLine } from "./changesCursorPointer";

type View = Parameters<typeof clickedCodeLine>[1];
type Point = { row: number; offset: number };

function renderFile(lines: readonly string[]) {
  const host = document.createElement(DIFFS_TAG_NAME);
  document.body.append(host);

  const root = host.shadowRoot ?? host.attachShadow({ mode: "open" });
  const column = document.createElement("div");
  column.setAttribute("data-code", "");
  column.setAttribute("data-additions", "");

  const rows = lines.map((line, index) => {
    const element = document.createElement("div");
    const text = document.createTextNode(line);
    element.setAttribute("data-line", String(index + 1));
    element.append(text);
    column.append(element);
    return { element, text };
  });
  root.append(column);

  const view = {
    getInstance: () => ({
      getRenderedItems: () => [{ id: "f.ts", type: "diff", element: host }],
    }),
  } as unknown as View;

  return { host, rows, view };
}

function click(target: HTMLElement, view: View) {
  let clicked: DiffLine | null = null;
  const listener = (event: MouseEvent) => {
    clicked = clickedCodeLine(event, view);
  };

  document.addEventListener("click", listener);
  target.dispatchEvent(
    new MouseEvent("click", { bubbles: true, composed: true, button: 0 })
  );
  document.removeEventListener("click", listener);

  return clicked;
}

function at<T>(items: readonly T[], index: number): T {
  const item = items[index];
  if (item === undefined) throw new Error(`no item at ${String(index)}`);

  return item;
}

const before = (a: Point, b: Point) =>
  a.row < b.row || (a.row === b.row && a.offset <= b.offset);

test("a click ending a drag inside a diff file never places the line cursor", () => {
  hegel.test(
    (tc) => {
      const lines = tc.draw(
        gs.arrays(gs.text({ minSize: 1, maxSize: 12 }), {
          minSize: 1,
          maxSize: 12,
        })
      );
      const point = (): Point => {
        const row = tc.draw(
          gs.integers({ minValue: 0, maxValue: lines.length - 1 })
        );
        const offset = tc.draw(
          gs.integers({ minValue: 0, maxValue: at(lines, row).length })
        );
        return { row, offset };
      };
      const anchor = point();
      const focus = point();
      const clickedRow = tc.draw(
        gs.integers({ minValue: 0, maxValue: lines.length - 1 })
      );

      const { host, rows, view } = renderFile(lines);
      const [start, end] = before(anchor, focus)
        ? [anchor, focus]
        : [focus, anchor];
      const range = document.createRange();
      range.setStart(at(rows, start.row).text, start.offset);
      range.setEnd(at(rows, end.row).text, end.offset);
      const selection = selectInShadowTreeLikeWebKit(range);

      try {
        const clicked = click(at(rows, clickedRow).element, view);

        if (range.collapsed) {
          expect(clicked).toEqual({
            id: "f.ts",
            line: clickedRow + 1,
            side: "additions",
          });
        } else {
          expect(clicked).toBeNull();
        }
      } finally {
        selection.mockRestore();
        host.remove();
      }
    },
    { testCases: 200 }
  );
});
