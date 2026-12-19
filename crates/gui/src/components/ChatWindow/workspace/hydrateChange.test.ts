import { DiffHunksRenderer, getSharedHighlighter, hydratePartialDiff, parsePatchFiles, type FileDiffMetadata } from "@pierre/diffs";
import { beforeAll, describe, expect, it } from "vitest";
import { required } from "../../../test/required";
import { fileRows, type GapReveal } from "../../thread/toolChange/diffGaps";
import { parsePatch } from "../../thread/toolChange/diffLineMapper";
import { filePatch } from "../../thread/toolChange/diffPatchBuilder.test.helpers";
import { hydrateChange } from "./hydrateChange";

function random(seed: number) {
  let s = seed >>> 0;
  return (b: number) => { s = (s + 0x6d2b79f5) >>> 0; let t = Math.imul(s ^ (s >>> 15), s | 1); t ^= t + Math.imul(t ^ (t >>> 7), t | 61); return ((t ^ (t >>> 14)) >>> 0) % b; };
}
function edited(next: (b: number) => number, seed: number) {
  const before = Array.from({ length: 20 + next(60) }, (_, i) => `l${String(i + 1)}`), after = [...before];
  for (let e = 1 + next(4); e > 0; e--) {
    const at = next(after.length), k = next(3);
    if (k === 0) after[at] = `${after[at]}'`;
    else if (k === 1) after.splice(at, 0, ...Array.from({ length: 1 + next(4) }, (_, i) => `n${String(seed)}.${String(e)}.${String(i)}`));
    else after.splice(at, 1 + next(3));
  }
  return { before, after };
}
const text = (ls: readonly string[]) => ls.map((l) => `${l}\n`).join(""), strip = (ls: readonly string[]) => ls.map((l) => l.replace(/\n$/, ""));
const parsed = (p: string): FileDiffMetadata => parsePatchFiles(p).flatMap((f) => f.files)[0];
const linesBefore = (s: number, c: number) => (c === 0 ? s : s - 1);
const narrowed = (patch: string, i: number) => {
  const ls = patch.split("\n"), s = ls.flatMap((l, k) => (l.startsWith("@@") ? [k] : []));
  return [...ls.slice(0, s[0]), ...ls.slice(s[i], s[i + 1] ?? ls.length)].join("\n");
};
type El = { properties?: Record<string, unknown>; children?: El[]; value?: string };
type Drawn = [side: "old" | "new", line: number, text: string];

function pierreLines(diff: FileDiffMetadata, revealed: ReadonlyMap<number, GapReveal>): Drawn[] {
  const run = (diffStyle: "split" | "unified") => {
    const r = new DiffHunksRenderer({ theme: "pierre-dark", diffStyle } as never);
    for (const [g, { top, bottom }] of revealed) { if (top > 0) r.expandHunk(g, "up", top); if (bottom > 0) r.expandHunk(g, "down", bottom); }
    return required(r.renderDiff(diff));
  };
  run("unified");
  const res = run("split"), textOf = (n: El): string => n.value ?? (n.children ?? []).map(textOf).join(""), drawn: Drawn[] = [];
  const read = (side: "old" | "new", nodes?: readonly El[]) => {
    for (const n of nodes ?? []) { const l = n.properties?.["data-line"]; if (l !== undefined) drawn.push([side, Number(l), textOf(n).replace(/\n$/, "")]); else read(side, n.children); }
  };
  read("old", res.deletionsContentAST as never); read("new", res.additionsContentAST as never);
  return drawn.sort();
}
function cursorLines(step: string, ctx: { above: number; newLines: readonly string[]; oldLines: readonly string[] }, revealed: ReadonlyMap<number, GapReveal>): Drawn[] {
  const [oldL, newL] = [strip(ctx.oldLines), strip(ctx.newLines)];
  return fileRows(required(parsePatch(step)[0]), { revealed, lines: ctx.newLines, above: ctx.above }).flatMap((r) => (r.kind === "line" ? [r.row] : []))
    .flatMap((r): Drawn[] => [...(r.oldLine ? [["old", r.oldLine, required(oldL[r.oldLine - 1])] as Drawn] : []), ...(r.newLine ? [["new", r.newLine, required(newL[r.newLine - 1])] as Drawn] : [])]).sort();
}
function checkStep(step: string, before: string[], after: string[], contents: { oldFile: { name: string; contents: string }; newFile: { name: string; contents: string } }, next: (b: number) => number) {
  const ch = required(hydrateChange(parsed(step), contents));
  expect([strip(ch.oldLines), strip(ch.newLines)]).toEqual([before.slice(0, ch.oldLines.length), after.slice(0, ch.newLines.length)]);
  for (const rev of [new Map<number, GapReveal>(), new Map([[0, { top: next(4), bottom: next(4) }], [1, { top: next(4), bottom: next(4) }]]), new Map([[0, { top: 1e6, bottom: 1e6 }], [1, { top: 1e6, bottom: 1e6 }]])])
    expect(pierreLines(ch.diff, rev)).toEqual(cursorLines(step, ch, rev));
  const [h] = required(parsePatch(step)[0]).hunks;
  const oldA = linesBefore(required(h).oldStart, required(h).oldCount) - ch.above, newA = linesBefore(required(h).newStart, required(h).newCount) - ch.above;
  if (oldA > 0 && newA > 0) expect(before[oldA - 1]).not.toBe(after[newA - 1]);
  if (ch.oldLines.length < before.length && ch.newLines.length < after.length) expect(before[ch.oldLines.length]).not.toBe(after[ch.newLines.length]);
}
beforeAll(async () => { await getSharedHighlighter({ themes: ["pierre-dark"], langs: ["text"] } as never); });
describe("hydrateChange", () => {
  it("matches Pierre on whole files and aligns narrowed walk steps with cursorLines", () => {
    let steps = 0;
    for (let seed = 1; seed <= 50; seed++) {
      const next = random(seed), { before, after } = edited(next, seed), patch = filePatch({ path: "f.txt", before, after });
      const contents = { oldFile: { name: "f.txt", contents: text(before) }, newFile: { name: "f.txt", contents: text(after) } }, whole = parsed(patch);
      if (!whole?.hunks.length) continue;
      expect(hydrateChange(whole, contents)?.diff).toEqual(hydratePartialDiff("clone", whole, contents));
      for (let i = 0; i < patch.split("\n").filter((l) => l.startsWith("@@")).length; i++) { checkStep(narrowed(patch, i), before, after, contents, next); steps++; }
    }
    expect(steps).toBeGreaterThan(50);
  });
});
