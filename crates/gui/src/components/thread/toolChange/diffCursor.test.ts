import { describe, expect, it } from "vitest";
import {
  cursorPast,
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

  it.each([UNIFIED, SPLIT])("reaches the last line of the last file, whatever is on the way ($layout)", (view) => {
    const link = (mode: string, sign: string, text: string) =>
      `diff --git a/link b/link\n${mode} file mode\n--- ${sign === "-" ? "a/link" : "/dev/null"}\n+++ ${sign === "+" ? "b/link" : "/dev/null"}\n@@ -${sign === "-" ? "1,2 +0,0" : "0,0 +1,2"} @@\n${sign}${text}\n${sign}${text}\n`;
    const all = [
      ...files,
      // A file that became a link is two patches of one path.
      ...parsePatch(link("deleted", "-", "code")),
      ...parsePatch(link("new", "+", "target")),
      ...parsePatch(filePatch({ path: "gone.ts", before: ["x", "y"], after: [] })),
    ];
    const folded = (path: string) => path === "b.ts";
    let cursor: DiffCursor | null = null;
    const seen: string[] = [];
    for (let press = 0; press < 40; press++) {
      cursor = moveCursor(all, { ...view, folded }, cursor, 1, false);
      if (cursor) seen.push(cursor.path);
    }
    expect(new Set(seen)).toEqual(new Set(["a.ts", "link", "gone.ts"]));
    expect(cursor).toEqual(lineCursor("gone.ts", { side: "deletions", line: 2 }));
  });

  it("goes on from around a line that is not drawn", () => {
    const hidden = lineCursor("a.ts", { side: "additions", line: 10 });
    expect(moveCursor(files, UNIFIED, hidden, 1, false)).toEqual(lineCursor("a.ts", { side: "additions", line: 16 }));
    expect(moveCursor(files, UNIFIED, hidden, -1, false)).toEqual(lineCursor("a.ts", { side: "additions", line: 7 }));
  });

  it("leaves a file that folds for the one below, else the one above", () => {
    const inA = lineCursor("a.ts", { side: "additions", line: 5 });
    const inB = lineCursor("b.ts", { side: "additions", line: 1 });
    expect(cursorPast(files, UNIFIED, inA)).toEqual(lineCursor("b.ts", { side: "deletions", line: 1 }));
    expect(cursorPast(files, UNIFIED, inB)?.path).toBe("a.ts");
    expect(cursorPast(files, { ...UNIFIED, folded: (path) => path === "b.ts" }, inA)).toBeNull();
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
