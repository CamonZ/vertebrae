import { describe, expect, it } from "vitest";
import {
  cursorSide,
  gapScrollPoint,
  lineCursor,
  moveCursor,
  moveToLandmark,
  selectedCode,
  switchCursorSide,
  type CursorView,
  type DiffCursor,
} from "./diffCursor";
import { parsePatch } from "./diffLineMapper";
import { filePatch, numbered } from "./diffPatchBuilder.test.helpers";

const UNIFIED: CursorView = { layout: "unified" };
const SPLIT: CursorView = { layout: "split" };

describe("diffCursor", () => {
  const before = numbered("L", 20);
  const after = [...before.slice(0, 4), "NEW1", "NEW2", ...before.slice(5, 15), "NEW16", ...before.slice(16)];
  const files = [
    ...parsePatch(filePatch({ path: "a.ts", before, after, context: 1 })),
    ...parsePatch(filePatch({ path: "b.ts", before: ["x"], after: ["y"] })),
  ];

  it("moves across rows and files, and extends selections within one file", () => {
    const start = moveCursor(files, UNIFIED, null, 1, false);
    expect(start).toEqual(lineCursor("a.ts", { side: "additions", line: 4 }));

    const next = moveCursor(files, UNIFIED, start, 1, false);
    expect(next).toEqual(lineCursor("a.ts", { side: "deletions", line: 5 }));

    const extended = moveCursor(files, UNIFIED, start, 1, true);
    expect(extended?.kind).toBe("line");
    if (extended?.kind === "line") {
      expect(extended.range).toEqual({ start: 4, side: "additions", end: 5, endSide: "deletions" });
      const fileA = files.at(0);
      expect(fileA && selectedCode(fileA, UNIFIED, extended.range)).toBe("L4\nL5");
    }

    const fromBottom = moveCursor(files, UNIFIED, null, -1, false);
    expect(fromBottom?.path).toBe("b.ts");
    const stepUp = moveCursor(files, UNIFIED, fromBottom, -1, false);
    expect(stepUp?.path).toBe("b.ts");
    const intoA = moveCursor(files, UNIFIED, stepUp, -1, false);
    expect(intoA?.path).toBe("a.ts");
  });

  it("visits gaps when context is provided and stops extend at gaps", () => {
    const view: CursorView = {
      layout: "unified",
      context: (p) => (p === "a.ts" ? { revealed: new Map(), lines: after } : undefined),
    };
    const cur: DiffCursor | null = moveCursor(files, view, null, 1, false);
    expect(cur).toEqual({ kind: "gap", path: "a.ts", gap: 0, arrival: 1, side: "additions" });
    if (!cur || cur.kind !== "gap") throw new Error("expected gap");
    expect(cursorSide(cur)).toBe("additions");
    expect(gapScrollPoint(files, view, cur)).toEqual({ side: "additions", line: 4 });
    const afterGap = moveCursor(files, view, cur, 1, false);
    expect(afterGap).toEqual(lineCursor("a.ts", { side: "additions", line: 4 }));
    const blocked = moveCursor(files, view, afterGap, -1, true);
    expect(blocked).toEqual(afterGap);
  });

  it("switches columns in split layout and stays unchanged in unified", () => {
    const at = lineCursor("a.ts", { side: "additions", line: 5 });
    expect(switchCursorSide(files, UNIFIED, at, "deletions")).toBe(at);
    expect(switchCursorSide(files, SPLIT, at, "deletions")).toEqual(
      lineCursor("a.ts", { side: "deletions", line: 5 })
    );
  });

  it("jumps between hunk/mark/file landmarks in both directions", () => {
    const first = moveToLandmark(files, UNIFIED, null, 1);
    expect(first).toEqual(lineCursor("a.ts", { side: "additions", line: 4 }));
    const secondHunk = moveToLandmark(files, UNIFIED, first, 1);
    expect(secondHunk).toEqual(lineCursor("a.ts", { side: "additions", line: 16 }));
    const fileB = moveToLandmark(files, UNIFIED, secondHunk, 1);
    expect(fileB?.path).toBe("b.ts");
    expect(moveToLandmark(files, UNIFIED, first, 1, { filesOnly: true })?.path).toBe("b.ts");
    const withMark = moveToLandmark(files, UNIFIED, first, 1, {
      marks: (p) => (p === "a.ts" ? [{ side: "additions", line: 6 }] : []),
    });
    expect(withMark).toEqual(lineCursor("a.ts", { side: "additions", line: 6 }));
  });
});
