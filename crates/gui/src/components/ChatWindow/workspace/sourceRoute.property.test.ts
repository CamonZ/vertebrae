import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { parseDiffFromFile } from "@pierre/diffs";
import { expect, test } from "vitest";
import type { WorktreeChange } from "../../../bindings";
import { required } from "../../../test/required";
import { routeSource } from "./sourceRoute";

const OP = gs.integers({ minValue: 0, maxValue: 4 });
const INSERTS = gs.integers({ minValue: 0, maxValue: 6 }).map((n) => (n > 3 ? 0 : n));
const span = (a: number, b: number) => Array.from({ length: b - a + 1 }, (_, i) => a + i);

function drawEdit(tc: hegel.TestCase) {
  const length = tc.draw(gs.integers({ minValue: 1, maxValue: 30 }));
  const before = Array.from({ length }, (_, i) => `old ${String(i + 1)}`);
  const after: string[] = [], oldToNew: (number | null)[] = [], newToOld: (number | null)[] = [];
  let fresh = 0;
  const insert = (n: number) => { for (let i = 0; i < n; i++) { after.push(`new ${String(++fresh)}`); newToOld.push(null); } };
  for (let line = 1; line <= length; line++) {
    insert(tc.draw(INSERTS));
    const op = tc.draw(OP);
    if (op <= 2) { after.push(required(before[line - 1])); newToOld.push(line); oldToNew.push(after.length); }
    else { oldToNew.push(null); if (op === 4) insert(1); }
  }
  insert(tc.draw(INSERTS));
  return { before, after, oldToNew, newToOld };
}

function isolated(map: (number | null)[], line: number, endLine: number, otherLen: number) {
  const mapped = span(Math.max(1, line - 1), Math.min(map.length, endLine + 1)).map((i) => map[i - 1]);
  if (mapped.some((v) => v == null)) return false;
  const vals = mapped as number[];
  return !vals.some((v, i) => i > 0 && v !== required(vals[i - 1]) + 1) && (line !== 1 || vals[0] === 1) && (endLine !== map.length || vals.at(-1) === otherLen);
}

test("generated references route to the diff exactly when their lines changed", () => {
  hegel.test((tc) => {
    const edit = drawEdit(tc);
    const { before, after } = edit;
    tc.assume(after.length > 0);
    const changed = before.join() !== after.join();
    const renamed = changed && tc.draw(gs.booleans());
    const path = renamed ? "next.ts" : "f.ts";
    const side = tc.draw(gs.sampledFrom(["old", "new"] as const));
    const count = side === "old" ? before.length : after.length;
    const line = tc.draw(gs.integers({ minValue: 1, maxValue: count }));
    const endLine = tc.draw(gs.integers({ minValue: line, maxValue: count }));
    const target = { path: side === "old" && renamed ? "prev.ts" : path, line, endLine, side, nonce: 7 };
    const text = (ls: string[]) => `${ls.join("\n")}\n`;
    const files: WorktreeChange[] = changed ? [{ path, old_path: renamed ? "prev.ts" : null, status: renamed ? "renamed" : "modified", marker: null, totals: { additions: 0, deletions: 0, binary_files: 0 }, patch: "" }] : [];
    const parsed = changed ? [{ files: [parseDiffFromFile({ name: renamed ? "prev.ts" : path, contents: text(before) }, { name: path, contents: text(after) })] }] : [];
    const route = routeSource(target, files, parsed);
    const map = side === "old" ? edit.oldToNew : edit.newToOld;
    if (!changed) { expect(route).toEqual({ view: "file", path: target.path, reveal: { path: target.path, line, endLine, nonce: 7 } }); return; }
    if (span(line, endLine).some((i) => map[i - 1] == null)) expect(route.view).toBe("diff");
    if (isolated(map, line, endLine, side === "old" ? after.length : before.length)) expect(route.view).toBe("file");
    if (route.view === "diff") { expect(route.target).toEqual({ ...target, path }); return; }
    const reveal = required(route.reveal);
    expect(route.path).toBe(path);
    expect(after.slice(reveal.line - 1, reveal.endLine)).toEqual((side === "old" ? before : after).slice(line - 1, endLine));
  }, { testCases: 500 });
});
