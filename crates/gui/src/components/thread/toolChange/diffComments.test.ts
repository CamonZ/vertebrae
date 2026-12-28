import { describe, expect, it } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import {
  buildToolChain,
  computePlacements,
  createDiffComment,
  worktreeHome,
} from "./diffComments";
import { canonicalPath, parsePatch, type ToolPatch } from "./diffLineMapper";
import { filePatch } from "./diffPatchBuilder.test.helpers";
import { drawScenario } from "./diffScenario.test.helpers";

describe("diffComments", () => {
  it("builds tool chains in chronological order and skips empty patches", () => {
    const p1 = filePatch({ path: "a.ts", before: ["1"], after: ["2"] });
    const p2 = filePatch({ path: "a.ts", before: ["2"], after: ["3"] });
    const ann = (toolId: string, at: string, patch: string, files: { path: string; status: string }[]) => ({
      worktree_delta: { session_id: "s1", tool_id: toolId, kind: "worktree_delta" as const, recorded_at: at, payload: { patch, files } },
    });
    const chain = buildToolChain({
      second: ann("second", "2026-01-01T00:00:02Z", p2, [{ path: "a.ts", status: "modified" }]),
      empty: ann("empty", "2026-01-01T00:00:03Z", "", []),
      first: ann("first", "2026-01-01T00:00:01Z", p1, [{ path: "a.ts", status: "modified" }]),
    });
    expect(chain.map((t) => t.id)).toEqual(["first", "second"]);
  });

  it("places a comment on the tool call it was written on, and nowhere else", () => {
    hegel.test((tc) => {
      const sc = drawScenario(tc, true);
      const chain: ToolPatch[] = sc.calls.map((c, i) => ({ id: `t${String(i)}`, files: parsePatch(c.patch) }));
      const points = chain.flatMap(({ id, files }) => files.flatMap((file) => file.hunks.flatMap((h) => h.rows.flatMap((r) => (r.kind === "add" && r.newLine !== null ? [{ id, file, line: r.newLine }] : [])))));
      if (points.length === 0) return;
      const { id, file, line } = tc.draw(gs.sampledFrom(points));
      const span = { side: "new" as const, startLine: line, endLine: line };
      const onCall = createDiffComment({ id: "call", body: "note", home: { kind: "tool_call", toolUseId: id }, file, span });
      const onFile = createDiffComment({ id: "file", body: "note", home: worktreeHome(null), file, span });
      if (!onCall || !onFile) throw new Error("expected comments");

      expect(computePlacements([onFile, onCall], chain)).toEqual([
        { commentId: "call", surface: { kind: "tool_call", toolUseId: id }, path: canonicalPath(file), ...span, home: true },
      ]);
      expect(computePlacements([onCall], chain.filter((call) => call.id !== id))).toEqual([]);
      expect(computePlacements([{ ...onCall, startLine: 999, endLine: 999 }], chain)).toMatchObject([{ startLine: 0, endLine: 0 }]);
    }, { testCases: 50 });
  });
});
