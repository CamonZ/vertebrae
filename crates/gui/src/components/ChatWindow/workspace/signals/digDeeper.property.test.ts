import { test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { parsePatch } from "../../../thread/toolChange/diffLineMapper";
import { signalLines } from "./digDeeper";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

const ROW = gs.sampledFrom([" ", "+", "-"] as const);

test("Dig deeper anchors to the first hunk's new lines inside the scope, a whole file to its first", () =>
  hegel.test((tc) => {
    // Hunks separated by gaps, each with generated context, added and removed rows.
    const hunks = tc.draw(
      gs.arrays(
        gs.record({
          gap: gs.integers({ minValue: 0, maxValue: 4 }),
          rows: gs.arrays(ROW, { minSize: 1, maxSize: 6 }),
        }),
        { minSize: 1, maxSize: 3 }
      )
    );
    let oldLine = 1;
    let newLine = 1;
    const shown: number[][] = [];
    const text = hunks.map(({ gap, rows }) => {
      oldLine += gap;
      newLine += gap;
      const olds = rows.filter((row) => row !== "+").length;
      const news = rows.filter((row) => row !== "-").length;
      const header = `@@ -${oldLine},${olds} +${newLine},${news} @@\n`;
      shown.push(Array.from({ length: news }, (_, i) => newLine + i));
      oldLine += olds;
      newLine += news;
      return header + rows.map((row) => row + "x\n").join("");
    });
    const [file] = parsePatch(
      "diff --git a/a b/a\n--- a/a\n+++ b/a\n" + text.join("")
    );
    const start = tc.draw(gs.integers({ minValue: 0, maxValue: newLine + 1 }));
    const whole = tc.draw(gs.booleans());
    const end = whole
      ? undefined
      : start + tc.draw(gs.integers({ minValue: -1, maxValue: 8 }));

    // Reference: the first hunk with a new line in the scope, clipped to it.
    const inScope = shown
      .map((lines) =>
        lines.filter(
          (line) => line >= start && (end === undefined || line <= end)
        )
      )
      .find((lines) => lines.length);
    const range = signalLines(file, { start, end });
    if (!inScope) {
      check(range === null, "anchored a scope the diff does not show");
      return;
    }
    check(
      range !== null &&
        range.side === "additions" &&
        range.start === inScope[0] &&
        range.end === (whole ? inScope[0] : inScope[inScope.length - 1]),
      `expected ${inScope[0]}–${whole ? inScope[0] : inScope.at(-1)}, got ${JSON.stringify(range)}`
    );
  }));
