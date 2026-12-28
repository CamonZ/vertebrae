import { describe, expect, it } from "vitest";
import * as hegel from "@hegeldev/hegel";
import {
  canonicalPath,
  captureHunk,
  chunkPatch,
  findRow,
  parsePatch,
  resolveSelection,
  rowLine,
  spanChunk,
  spanRows,
  type FilePatch,
} from "./diffLineMapper";
import { filePatch, numbered } from "./diffPatchBuilder.test.helpers";
import { drawScenario, drawSelectionPoint } from "./diffScenario.test.helpers";

function mustFile(patch: string): FilePatch {
  const f = parsePatch(patch).at(0);
  if (!f) throw new Error("expected parsed file");
  return f;
}

describe("parsePatch", () => {
  it("parses hunks, add/del/context line numbers, renames, quoted paths, and no-newline", () => {
    const raw = [
      'diff --git "a/dir/\\303\\251 file.ts" "b/dir/\\303\\251 file.ts"',
      '--- "a/dir/\\303\\251 file.ts"',
      '+++ "b/dir/\\303\\251 file.ts"',
      "@@ -1,2 +1,2 @@",
      "-old",
      "+new",
      " keep",
      "\\ No newline at end of file",
    ].join("\n");
    const file = mustFile(raw);
    expect(canonicalPath(file)).toBe("dir/é file.ts");
    const rows = file.hunks.at(0)?.rows ?? [];
    expect(rows.map((r) => [r.kind, r.oldLine, r.newLine, r.noNewline])).toEqual([
      ["del", 1, null, false],
      ["add", null, 1, false],
      ["context", 2, 2, true],
    ]);

    const renamed = mustFile(filePatch({ oldPath: "a.ts", path: "b.ts", before: ["x"], after: ["x"] }));
    expect(renamed.oldPath).toBe("a.ts");
    expect(renamed.newPath).toBe("b.ts");
    expect(canonicalPath(renamed)).toBe("b.ts");

    const added = mustFile(filePatch({ path: "new.ts", before: null, after: ["a", "b"] }));
    expect(added.oldPath).toBeNull();
    expect(added.newPath).toBe("new.ts");
    expect(added.hunks.at(0)?.newCount).toBe(2);

    const deleted = mustFile(filePatch({ path: "gone.ts", before: ["a"], after: null }));
    expect(deleted.oldPath).toBe("gone.ts");
    expect(deleted.newPath).toBeNull();
  });
});

describe("resolveSelection, captureHunk, spanRows, spanChunk, chunkPatch", () => {
  it("resolves forward/reversed selections, captures hunks, and round-trips chunkPatch", () => {
    const before = numbered("L", 10);
    const after = [...before.slice(0, 4), "NEW", ...before.slice(5)];
    const file = mustFile(filePatch({ path: "a.ts", before, after }));

    const fwd = resolveSelection(file, { side: "additions", line: 4 }, { side: "additions", line: 6 });
    const rev = resolveSelection(file, { side: "additions", line: 6 }, { side: "additions", line: 4 });
    expect(fwd).toEqual({ side: "new", startLine: 4, endLine: 6 });
    expect(rev).toEqual(fwd);
    expect(resolveSelection(file, { side: "deletions", line: 5 }, { side: "deletions", line: 5 })).toEqual({ side: "old", startLine: 5, endLine: 5 });
    expect(resolveSelection(file, { side: "additions", line: 99 }, { side: "additions", line: 100 })).toBeNull();

    const captured = captureHunk(file, "new", 5);
    expect(captured).toContain("@@");
    expect(captured).toContain("+NEW");

    if (!fwd) throw new Error("expected span");
    expect(spanRows(file, fwd)?.map((r) => r.text)).toEqual(["L4", "NEW", "L6"]);

    const chunk = spanChunk(file, { side: "new", startLine: 5, endLine: 5 }, 1);
    expect(chunk).not.toBeNull();
    if (!chunk) return;
    const reparsed = mustFile(chunkPatch(file, chunk));
    expect(reparsed.hunks.at(0)?.rows.map((r) => r.text)).toEqual(chunk.rows.map((r) => r.text));
  });

  it("resolveSelection is order-invariant and lands inside the patch", () => {
    hegel.test((tc) => {
      const sc = drawScenario(tc, false);
      const file = parsePatch(sc.worktreePatch).at(0);
      if (!file) return;
      const a = drawSelectionPoint(tc, file);
      const b = drawSelectionPoint(tc, file);
      if (!a || !b) return;
      const ab = resolveSelection(file, a.point, b.point);
      const ba = resolveSelection(file, b.point, a.point);
      expect(ab).toEqual(ba);
      if (!ab) return;
      expect(ab.startLine).toBeLessThanOrEqual(ab.endLine);
      expect(findRow(file, ab.side, ab.startLine)).not.toBeNull();
      const endLoc = findRow(file, ab.side, ab.endLine);
      expect(endLoc && rowLine(endLoc.row, ab.side)).toBe(ab.endLine);
    }, { testCases: 25 });
  });
});
