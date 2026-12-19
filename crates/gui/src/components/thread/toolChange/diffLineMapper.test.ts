import { describe, expect, it } from "vitest";
import * as hegel from "@hegeldev/hegel";
import {
  canonicalPath,
  captureHunk,
  chunkPatch,
  findRow,
  parsePatch,
  projectToolRowToWorktree,
  projectWorktreeRowToToolCall,
  resolveSelection,
  rowLine,
  shiftBackward,
  shiftForward,
  shiftNewToOld,
  shiftOldToNew,
  spanChunk,
  spanRows,
  type FilePatch,
  type ToolPatch,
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

describe("shiftOldToNew / shiftNewToOld & chains", () => {
  it("shifts lines above, inside, and below a hunk and marks changed lines", () => {
    const before = numbered("L", 10);
    const after = [...before.slice(0, 3), "NEW1", "NEW2", ...before.slice(4)];
    const f = mustFile(filePatch({ path: "a.ts", before, after }));
    expect(shiftOldToNew(f, 1)).toEqual({ kind: "same", line: 1 });
    expect(shiftOldToNew(f, 4)).toEqual({ kind: "changed" });
    expect(shiftOldToNew(f, 5)).toEqual({ kind: "same", line: 6 });
    expect(shiftNewToOld(f, 4)).toEqual({ kind: "changed" });
    expect(shiftNewToOld(f, 6)).toEqual({ kind: "same", line: 5 });
    expect(shiftOldToNew(undefined, 7)).toEqual({ kind: "same", line: 7 });
  });

  it("shifts across multi-step chains with renames", () => {
    const s0 = numbered("L", 6);
    const s1 = ["TOP", ...s0];
    const s2 = s1.filter((l) => l !== "L5");
    const chain: ToolPatch[] = [
      { id: "t1", files: parsePatch(filePatch({ oldPath: "a.ts", path: "b.ts", before: s0, after: s1 })) },
      { id: "t2", files: parsePatch(filePatch({ path: "b.ts", before: s1, after: s2 })) },
    ];
    expect(shiftForward(chain, 0, "a.ts", 2)).toEqual({ ok: true, path: "b.ts", line: 3 });
    expect(shiftForward(chain, 0, "a.ts", 5)).toEqual({ ok: false, reason: "removed" });
    expect(shiftBackward(chain, 2, "b.ts", 1)).toEqual({ ok: false, reason: "added" });
    expect(shiftBackward(chain, 2, "b.ts", 3)).toEqual({ ok: true, path: "a.ts", line: 2 });
  });
});

describe("projection between tool calls and worktree", () => {
  it("projects surviving additions/deletions round-trip across calls", () => {
    const s0 = numbered("L", 8);
    const s1 = [...s0.slice(0, 2), "ADDED", ...s0.slice(3)];
    const s2 = [...s1, "TAIL"];
    const chain: ToolPatch[] = [
      { id: "t1", files: parsePatch(filePatch({ path: "f.ts", before: s0, after: s1 })) },
      { id: "t2", files: parsePatch(filePatch({ path: "f.ts", before: s1, after: s2 })) },
    ];
    const wt = parsePatch(filePatch({ path: "f.ts", before: s0, after: s2 }));
    const t1File = mustFile(filePatch({ path: "f.ts", before: s0, after: s1 }));
    const assertRoundTrip = (side: "new" | "old", line: number) => {
      const row = findRow(t1File, side, line)?.row;
      if (!row) throw new Error("expected row");
      const toWt = projectToolRowToWorktree(chain, 0, t1File, row, wt);
      expect(toWt && rowLine(toWt.location.row, side)).toBe(line);
      const back = toWt && projectWorktreeRowToToolCall(chain, toWt.file, toWt.location.row);
      expect(back?.patchIndex).toBe(0);
      expect(back && rowLine(back.location.row, side)).toBe(line);
    };
    assertRoundTrip("new", 3);
    assertRoundTrip("old", 3);
  });

  it("preserves text & round-trip invariants across generated multi-call scenarios", () => {
    hegel.test((tc) => {
      const sc = drawScenario(tc, true);
      const chain: ToolPatch[] = sc.calls.map((c, idx) => ({ id: `t${String(idx)}`, files: parsePatch(c.patch) }));
      const wt = parsePatch(sc.worktreePatch);
      const pairs = wt.flatMap((wtFile) => wtFile.hunks.flatMap((h) => h.rows.map((row) => ({ wtFile, row }))));
      for (const { wtFile, row } of pairs) {
        const target = projectWorktreeRowToToolCall(chain, wtFile, row);
        if (!target) continue;
        expect(target.location.row.text).toBe(row.text);
        const back = projectToolRowToWorktree(chain, target.patchIndex, target.file, target.location.row, wt);
        expect(back?.location.row.text).toBe(row.text);
        expect(back?.location.row.kind).toBe(row.kind);
      }
    }, { testCases: 25 });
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
