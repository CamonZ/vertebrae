import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { syncGutterDots, type GutterDot } from "./scoreDot";

const HANDLERS = { toggle: () => {}, close: () => {} };

function gutter(rows: number) {
  const host = document.createElement("div");
  const root = host.attachShadow({ mode: "open" });
  const column = document.createElement("div");
  column.setAttribute("data-code", "");
  column.setAttribute("data-unified", "");
  for (let index = 0; index < rows; index++) {
    const cell = document.createElement("div");
    cell.setAttribute("data-column-number", "");
    cell.setAttribute("data-line-index", [index, index].join(","));
    column.append(cell);
  }
  root.append(column);
  document.body.append(host);
  return { host, root };
}

const diffAt = (rowOf: (line: number) => number) => ({
  getLineIndex: (line: number) => [rowOf(line), rowOf(line)],
});

test("a focused dot keeps the focus when a recycled row moves it to another cell", async () => {
  await hegel.testAsync(
    (tc) => {
      const rows = tc.draw(gs.integers({ minValue: 2, maxValue: 12 }));
      const lines = tc.draw(
        gs.arrays(gs.integers({ minValue: 0, maxValue: rows - 1 }), {
          minSize: 1,
          maxSize: rows,
          unique: true,
        })
      );
      const dots: GutterDot[] = lines.map((line) => ({
        key: `additions:${String(line)}`,
        side: "additions",
        line,
        label: `dot ${String(line)}`,
      }));
      const shift = tc.draw(gs.integers({ minValue: 0, maxValue: rows - 1 }));
      const focusedDot = tc.draw(gs.sampledFrom(dots));
      const { host, root } = gutter(rows);

      syncGutterDots(
        root,
        diffAt((line) => line),
        dots,
        undefined,
        HANDLERS
      );
      root
        .querySelector<HTMLButtonElement>(`[aria-label="${focusedDot.label}"]`)
        ?.focus();
      syncGutterDots(
        root,
        diffAt((line) => (line + shift) % rows),
        dots,
        undefined,
        HANDLERS
      );

      const active = root.activeElement as HTMLElement | null;
      expect(active?.getAttribute("aria-label")).toBe(focusedDot.label);
      expect(active?.parentElement?.getAttribute("data-line-index")).toBe(
        [
          (focusedDot.line + shift) % rows,
          (focusedDot.line + shift) % rows,
        ].join(",")
      );
      expect(root.querySelectorAll("[data-score-dot]")).toHaveLength(
        dots.length
      );
      host.remove();
    },
    { testCases: 100 }
  );
});
