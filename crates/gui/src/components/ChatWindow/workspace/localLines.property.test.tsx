import { act, cleanup, render } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import type { RefObject } from "react";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { LineRange, LocalLines } from "../../../bindings";
import { LOCAL_LINE_ATTRIBUTE, useLocalLines } from "./localLines";

/*
 * Local-only lines are painted on exactly the rows their file's ranges name,
 * on the right side, and nowhere once the view stops showing local work.
 *
 * Stand-in for Pierre's rendered diffs: one unified column per file whose
 * first DELETIONS rows are base lines 1.., then ADDITIONS rows worktree
 * lines 1.., each a line-number cell and a code row sharing an index.
 */

const PATHS = ["a.ts", "b.ts", "c.ts"];
const DELETIONS = 6;
const ADDITIONS = 8;

type Side = "additions" | "deletions";

function renderedDiff(path: string) {
  const element = document.createElement("div");
  const root = element.attachShadow({ mode: "open" });
  const column = document.createElement("div");
  column.setAttribute("data-code", "");
  column.setAttribute("data-unified", "");
  for (let index = 0; index < DELETIONS + ADDITIONS; index++) {
    for (const kind of ["data-column-number", "data-line"]) {
      const row = document.createElement("div");
      row.setAttribute(kind, "");
      row.setAttribute("data-line-index", `${index},${index}`);
      column.append(row);
    }
  }
  root.append(column);
  const rowOf = (line: number, side: Side) =>
    side === "deletions"
      ? line >= 1 && line <= DELETIONS
        ? line - 1
        : undefined
      : line >= 1 && line <= ADDITIONS
        ? DELETIONS + line - 1
        : undefined;
  return {
    id: `item:${path}`,
    path,
    type: "diff" as const,
    element,
    instance: {
      getLineIndex: (line: number, side: Side) => {
        const index = rowOf(line, side);
        return index === undefined ? undefined : [index, index];
      },
    },
  };
}

type Item = ReturnType<typeof renderedDiff>;

/** Every row's (side, line), and whether both of its cells are marked. */
function painted(item: Item) {
  const rows = [...item.element.shadowRoot!.querySelectorAll("[data-line]")];
  return rows.map((row, index) => {
    const value = row.getAttribute(LOCAL_LINE_ATTRIBUTE);
    const marked = value !== null;
    expect(row.previousElementSibling!.hasAttribute(LOCAL_LINE_ATTRIBUTE)).toBe(
      marked
    );
    const side: Side = index < DELETIONS ? "deletions" : "additions";
    const line = side === "deletions" ? index + 1 : index - DELETIONS + 1;
    return { side, line, marked, start: value === "start" };
  });
}

const within = (ranges: readonly LineRange[], line: number) =>
  ranges.some((range) => line >= range.start && line <= range.end);

function Marks({
  view,
  localLines,
}: {
  view: RefObject<never>;
  localLines: readonly LocalLines[] | null;
}) {
  useLocalLines(view, localLines, (id) => id.slice("item:".length));
  return null;
}

function drawRanges(tc: hegel.TestCase, lines: number): LineRange[] {
  const ranges: LineRange[] = [];
  let next = 1;
  while (next <= lines && tc.draw(gs.booleans())) {
    const start = tc.draw(gs.integers({ minValue: next, maxValue: lines }));
    const end = tc.draw(gs.integers({ minValue: start, maxValue: lines }));
    ranges.push({ start, end });
    next = end + 2;
  }
  return ranges;
}

const frame = () =>
  act(async () => {
    await new Promise((resolve) => requestAnimationFrame(resolve));
  });

afterEach(cleanup);

test("local-only rows are marked exactly where their ranges say, then cleared", async () => {
  await hegel.testAsync(
    async (tc) => {
      const items = PATHS.map(renderedDiff);
      const view = {
        current: { getInstance: () => ({ getRenderedItems: () => items }) },
      } as unknown as RefObject<never>;
      const draw = (): LocalLines[] =>
        PATHS.filter(() => tc.draw(gs.booleans())).map((path) => ({
          path,
          additions: drawRanges(tc, ADDITIONS + 2),
          deletions: drawRanges(tc, DELETIONS + 2),
        }));
      const rendered = render(<Marks view={view} localLines={draw()} />);
      try {
        for (let step = 0; step < 3; step++) {
          const localLines = step === 2 ? null : draw();
          rendered.rerender(<Marks view={view} localLines={localLines} />);
          await frame();
          for (const item of items) {
            const file = localLines?.find((entry) => entry.path === item.path);
            for (const row of painted(item)) {
              const at = `${item.path} ${row.side} ${row.line}`;
              expect(row.marked, at).toBe(
                !!file && within(file[row.side], row.line)
              );
              // Each run's first line carries the Local tag.
              expect(row.start, at).toBe(
                !!file &&
                  file[row.side].some((range) => range.start === row.line)
              );
            }
          }
        }
      } finally {
        rendered.unmount();
      }
      // Unmounting takes the marks with it.
      for (const item of items)
        expect(painted(item).some((row) => row.marked)).toBe(false);
    },
    { testCases: 60 }
  );
});
