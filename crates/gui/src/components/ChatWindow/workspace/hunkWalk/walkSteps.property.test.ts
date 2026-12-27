import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { LineSpan, WorktreeChange } from "../../../../bindings";
import { required } from "../../../../test/required";
import { parsePatch, type HunkRow } from "../../../thread/toolChange/diffLineMapper";
import { stepAt, stepFocus, stepStart, walkSteps, type WalkStep } from "./walkSteps";

type Kind = HunkRow["kind"];
interface ModelHunk { oldStart: number; newStart: number; rows: { kind: Kind; text: string }[]; }
interface ModelFile { path: string; status: WorktreeChange["status"]; hunks: ModelHunk[]; blocks: LineSpan[] | null; }
const WORDS = ["alpha", "beta", "gamma", "delta", "", "  end"];
const SIGN: Record<Kind, string> = { context: " ", add: "+", del: "-" };
const int = (minValue: number, maxValue: number) => gs.integers({ minValue, maxValue });

function drawFile(tc: hegel.TestCase, index: number): ModelFile {
  const word = () => `${tc.draw(gs.sampledFrom(WORDS))} ${String(index)}`;
  const path = `src/file${String(index)}.ts`;
  if (!tc.draw(gs.booleans())) {
    const hunks: ModelHunk[] = [];
    let [oldLine, newLine] = [1, 1];
    for (let i = 0; i < tc.draw(int(1, 4)); i++) {
      const gap = tc.draw(int(i === 0 ? 0 : 1, 9));
      oldLine += gap; newLine += gap;
      const del = tc.draw(int(0, 4));
      const add = tc.draw(int(del ? 0 : 1, 4));
      const mk = (kind: Kind, n: number) => Array.from({ length: n }, () => ({ kind, text: word() }));
      const rows = [...mk("context", tc.draw(int(0, 3))), ...mk("del", del), ...mk("add", add), ...mk("context", tc.draw(int(0, 3)))];
      hunks.push({ oldStart: oldLine, newStart: newLine, rows });
      oldLine += rows.filter((r) => r.kind !== "add").length;
      newLine += rows.filter((r) => r.kind !== "del").length;
    }
    return { path, status: "modified", hunks, blocks: null };
  }
  const size = tc.draw(int(1, 30));
  const rows = Array.from({ length: size }, () => ({ kind: "add" as const, text: word() }));
  const starts = [1, ...new Set(Array.from({ length: tc.draw(int(0, 5)) }, () => tc.draw(int(2, Math.max(2, size)))))].filter((s) => s <= size).sort((a, b) => a - b);
  return { path, status: "added", hunks: [{ oldStart: 1, newStart: 1, rows }], blocks: tc.draw(gs.booleans()) ? null : starts.map((start, i) => ({ start, end: (starts[i + 1] ?? size + 1) - 1 })) };
}

function render(file: ModelFile): WorktreeChange {
  const lines = [`diff --git a/${file.path} b/${file.path}`, `--- ${file.status === "added" ? "/dev/null" : `a/${file.path}`}`, `+++ b/${file.path}`];
  for (const h of file.hunks) {
    const [oc, nc] = [h.rows.filter((r) => r.kind !== "add").length, h.rows.filter((r) => r.kind !== "del").length];
    lines.push(`@@ -${String(oc ? h.oldStart : h.oldStart - 1)},${String(oc)} +${String(nc ? h.newStart : h.newStart - 1)},${String(nc)} @@`, ...h.rows.map((r) => SIGN[r.kind] + r.text));
  }
  const all = file.hunks.flatMap((h) => h.rows);
  return { path: file.path, old_path: null, status: file.status, patch: `${lines.join("\n")}\n`, marker: null, totals: { files: 1, additions: all.filter((r) => r.kind === "add").length, deletions: all.filter((r) => r.kind === "del").length, binary_files: 0 } } as WorktreeChange;
}

const drawModel = (tc: hegel.TestCase) => Array.from({ length: tc.draw(int(1, 4)) }, (_, i) => drawFile(tc, i));
const stepsOf = (model: ModelFile[]) => { const files = model.map(render); const blocks = new Map(model.map((f) => [f.path, f.blocks])); return walkSteps(files, files.map((f) => parsePatch(f.patch)[0]), (p) => blocks.get(p) ?? null); };
const linesOf = (step: WalkStep, col: "additions" | "deletions") => step.rows.flatMap((r) => { const l = col === "additions" ? r.newLine : r.oldLine; return l === null ? [] : [l]; });

test("walkSteps partitions changed lines, round-trips patches, and aligns anchors/starts/focus", () => {
  hegel.test((tc) => {
    const model = drawModel(tc);
    const steps = stepsOf(model);
    const expectedLines = model.flatMap((f) => f.hunks.flatMap((h) => {
      let [ol, nl] = [h.oldStart, h.newStart];
      return h.rows.flatMap((r) => { const k = r.kind === "add" ? [`${f.path} new ${String(nl)}`] : r.kind === "del" ? [`${f.path} old ${String(ol)}`] : []; if (r.kind !== "add") ol++; if (r.kind !== "del") nl++; return k; });
    }));
    expect(steps.flatMap((s) => s.rows.flatMap((r) => r.kind === "add" ? [`${s.path} new ${String(r.newLine)}`] : r.kind === "del" ? [`${s.path} old ${String(r.oldLine)}`] : []))).toEqual(expectedLines);
    expect(new Set(steps.map((s) => s.id)).size).toBe(steps.length);
    for (const f of model) expect(steps.filter((s) => s.path === f.path).length).toBe((f.status === "added" ? f.blocks?.length : 0) || f.hunks.length);
    steps.forEach((step, idx) => {
      expect(required(required(parsePatch(step.change.patch)[0]).hunks[0]).rows).toEqual(step.rows);
      expect([stepAt(steps, step.anchor), stepAt(steps, stepStart(step))]).toEqual([idx, idx]);
      const focus = stepFocus(step);
      expect(focus.path).toBe(step.path);
      for (const col of ["additions", "deletions"] as const) {
        const focused = focus.lines.filter((l) => l.side === col).flatMap(({ start: a, end: b }) => Array.from({ length: b - a + 1 }, (_, i) => a + i));
        expect(focused).toEqual(linesOf(step, col));
        for (const other of steps) if (other !== step && other.path === step.path) expect(linesOf(other, col).filter((l) => focused.includes(l))).toEqual([]);
      }
    });
  }, { testCases: 200 });
});

test("step fingerprints follow changed content, not line offsets", () => {
  hegel.test((tc) => {
    const model = drawModel(tc).filter((f) => f.status === "modified");
    tc.assume(model.length > 0);
    const before = stepsOf(model);
    const shift = tc.draw(int(1, 5));
    const moved = model.map((f, i) => i === 0 ? { ...f, hunks: f.hunks.map((h) => ({ ...h, oldStart: h.oldStart + shift, newStart: h.newStart + shift })) } : f);
    expect(stepsOf(moved).map((s) => s.fingerprint)).toEqual(before.map((s) => s.fingerprint));
    const target = tc.draw(int(0, required(model[0]).hunks.length - 1));
    const edited = model.map((f, i) => i === 0 ? { ...f, hunks: f.hunks.map((h, hi) => hi === target ? { ...h, rows: h.rows.map((r, ri) => ri === h.rows.findIndex((x) => x.kind !== "context") ? { ...r, text: `${r.text} edited` } : r) } : h) } : f);
    const after = stepsOf(edited);
    before.forEach((s, i) => { expect(required(after[i]).fingerprint === s.fingerprint).toBe(!(s.path === required(model[0]).path && i === target)); });
  }, { testCases: 150 });
});

test("a whole file's step follows what its contents are named, as the daemon's does", () => {
  const file = (content?: string): WorktreeChange => ({
    path: "logo.png", old_path: null, status: "modified", patch: "", marker: "binary",
    totals: { additions: 0, deletions: 0, binary_files: 1 }, ...(content && { content }),
  });
  const fingerprint = (content?: string) => required(walkSteps([file(content)], [undefined], () => null)[0]).fingerprint;

  // The same two values as `a_named_whole_file_is_the_guis_step` in worktree-changes.
  expect(fingerprint()).toBe("b2c915b17eed8ffe");
  expect(fingerprint("aa..bb")).toBe("b23cfa544fd2c252");
});
