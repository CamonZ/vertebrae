import { describe, expect, it } from "vitest";
import * as hegel from "@hegeldev/hegel";
import {
  buildToolChain,
  computePlacements,
  createDiffComment,
  parseWorktreeSnapshot,
  reconcileWorktreeComments,
  worktreeHome,
} from "./diffComments";
import { canonicalPath, findRow, parsePatch, type ToolPatch } from "./diffLineMapper";
import { filePatch, numbered } from "./diffPatchBuilder.test.helpers";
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

  it("projects comments between tool calls and worktree snapshot and handles outdated reconciliation", () => {
    const s0 = numbered("L", 6);
    const s1 = [...s0.slice(0, 2), "ADDED", ...s0.slice(3)];
    const s2 = ["TOP", ...s1];
    const p1 = filePatch({ path: "f.ts", before: s0, after: s1 });
    const p2 = filePatch({ path: "f.ts", before: s1, after: s2 });
    const wtPatch = filePatch({ path: "f.ts", before: s0, after: s2 });

    const chain: ToolPatch[] = [
      { id: "t1", files: parsePatch(p1) },
      { id: "t2", files: parsePatch(p2) },
    ];
    const wt = { ...parseWorktreeSnapshot(false, [wtPatch]), comparisonIdentity: "head-1" };
    const t1File = chain.at(0)?.files.at(0);
    const wtFile = wt.files.at(0);
    if (!t1File || !wtFile) throw new Error("expected files");

    const toolComment = createDiffComment({
      id: "c1",
      body: "check",
      home: { kind: "tool_call", toolUseId: "t1" },
      file: t1File,
      span: { side: "new", startLine: 3, endLine: 3 },
    });
    const wtComment = createDiffComment({
      id: "c2",
      body: "wt note",
      home: worktreeHome(wt),
      file: wtFile,
      span: { side: "new", startLine: 4, endLine: 4 },
    });
    if (!toolComment || !wtComment) throw new Error("expected comments");

    const placements = computePlacements([toolComment, wtComment], chain, wt);
    expect(placements).toContainEqual(expect.objectContaining({ commentId: "c1", surface: { kind: "tool_call", toolUseId: "t1" }, startLine: 3, home: true }));
    expect(placements).toContainEqual(expect.objectContaining({ commentId: "c1", surface: { kind: "worktree" }, startLine: 4, home: false }));
    expect(placements).toContainEqual(expect.objectContaining({ commentId: "c2", surface: { kind: "worktree" }, startLine: 4, home: true }));
    expect(placements).toContainEqual(expect.objectContaining({ commentId: "c2", surface: { kind: "tool_call", toolUseId: "t1" }, startLine: 3, home: false }));

    expect(reconcileWorktreeComments([wtComment], wt)).toBeInstanceOf(Array);
    const same = reconcileWorktreeComments([wtComment], wt);
    expect(same.at(0)).toMatchObject({ outdated: false });

    const moved = reconcileWorktreeComments([wtComment], { ...wt, comparisonIdentity: "head-2" });
    expect(moved.at(0)).toMatchObject({ outdated: true });

    const outdatedPlacements = computePlacements(moved, chain, wt);
    expect(outdatedPlacements.filter((p) => !p.home)).toHaveLength(0);
  });

  it("places every generated comment at its home and only valid lines on projected surfaces", () => {
    const checkProjected = (chain: readonly ToolPatch[], p: ReturnType<typeof computePlacements>[number]) => {
      if (p.home || p.surface.kind !== "tool_call") return;
      const toolId = p.surface.toolUseId;
      const target = chain.find((c) => c.id === toolId)?.files.find((f) => canonicalPath(f) === p.path);
      expect(target && findRow(target, p.side, p.startLine)).not.toBeNull();
    };
    hegel.test((tc) => {
      const sc = drawScenario(tc, true);
      const chain: ToolPatch[] = sc.calls.map((c, i) => ({ id: `t${String(i)}`, files: parsePatch(c.patch) }));
      const wt = parseWorktreeSnapshot(false, [sc.worktreePatch]);
      const wtFile = wt.files.at(0);
      const row = wtFile?.hunks.at(0)?.rows.find((r) => r.kind === "add" && r.newLine !== null);
      if (!wtFile || row?.newLine == null) return;
      const comment = createDiffComment({
        id: "c", body: "note", home: worktreeHome(wt), file: wtFile,
        span: { side: "new", startLine: row.newLine, endLine: row.newLine },
      });
      if (!comment) return;
      const placements = computePlacements([comment], chain, wt);
      expect(placements.some((p) => p.home && p.path === canonicalPath(wtFile))).toBe(true);
      for (const p of placements) checkProjected(chain, p);
    }, { testCases: 20 });
  });
});
