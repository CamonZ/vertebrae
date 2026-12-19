import { describe, expect, it } from "vitest";
import {
  fileRows,
  gapEnds,
  growGap,
  hiddenLines,
  mergeRevealsByPath,
  revealGap,
  type FileContext,
} from "./diffGaps";
import { parsePatch } from "./diffLineMapper";
import { filePatch, numbered } from "./diffPatchBuilder.test.helpers";

describe("diffGaps", () => {
  const before = numbered("L", 30);
  const after = [...before.slice(0, 5), "A", ...before.slice(6, 20), "B", ...before.slice(21)];
  const file = parsePatch(filePatch({ path: "f.ts", before, after, context: 1 })).at(0);
  if (!file) throw new Error("expected file");

  const loaded = (revealed = new Map()): FileContext => ({ revealed, lines: after });

  it("emits only hunk rows without context, and gap rows with context", () => {
    expect(fileRows(file).every((r) => r.kind === "line")).toBe(true);
    const gaps = fileRows(file, loaded()).filter((r) => r.kind === "gap");
    expect(gaps.map((g) => g.gap)).toEqual([0, 1, 2]);
    expect(hiddenLines(file, loaded(), 0)).toBe(4);
    expect(hiddenLines(file, loaded(), 1)).toBe(12);
    expect(hiddenLines(file, loaded(), 2)).toBe(8);
  });

  it("computes usable ends per gap position and arrival direction", () => {
    expect(gapEnds(file, 0, 1)).toEqual({ primary: "bottom", other: null });
    expect(gapEnds(file, 1, 1)).toEqual({ primary: "top", other: "bottom" });
    expect(gapEnds(file, 1, -1)).toEqual({ primary: "bottom", other: "top" });
    expect(gapEnds(file, 2, -1)).toEqual({ primary: "top", other: null });
  });

  it("reveals and grows gaps, clamps to hidden count, and merges reveals", () => {
    expect(revealGap(file, { revealed: new Map(), lines: null }, 1, 1, "batch")).toBeNull();
    const step = revealGap(file, loaded(), 1, 1, "batch", 5);
    expect(step).toMatchObject({ reveal: { top: 5, bottom: 0 }, hidden: 7 });

    const otherEnd = revealGap(file, loaded(new Map([[1, { top: 5, bottom: 0 }]])), 1, 1, "other", 4);
    expect(otherEnd).toMatchObject({ reveal: { top: 5, bottom: 4 }, hidden: 3 });

    const split = growGap(file, loaded(), 1, ["top", "bottom"], 5);
    expect(split).toEqual({ top: 3, bottom: 2 });

    const merged = mergeRevealsByPath(
      new Map([["f.ts", new Map([[1, { top: 5, bottom: 1 }]])]]),
      new Map([["f.ts", new Map([[1, { top: 2, bottom: 4 }]])]])
    );
    expect(merged.get("f.ts")?.get(1)).toEqual({ top: 5, bottom: 4 });
  });
});
