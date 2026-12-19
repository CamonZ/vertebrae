import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { GithubReviewThread, GithubThreadPlacement, GithubThreadPosition } from "../../../../bindings";
import { required } from "../../../../test/required";
import { at, reviewThread } from "./fixture";
import { buildReviewModel, driftExplanation, hunksShow, lineLabel, lineList, markerKey, sideName, stepThread, type PlacedThread } from "./model";

type Model = ReturnType<typeof buildReviewModel>;
const PATHS = ["src/lib.rs", "src/a.rs", "README.md", "Src/lib.rs"];
const [lineGen, spanGen] = [gs.integers({ minValue: 1, maxValue: 40 }), gs.integers({ minValue: 0, maxValue: 3 })];
const placementGen: gs.Generator<GithubThreadPlacement> = gs.oneOf<GithubThreadPlacement>(
  gs.tuples(lineGen, spanGen, lineGen).map(([line, span, publishedLine]) => ({ kind: "anchored", startLine: Math.max(1, line - span), line, publishedLine })),
  gs.tuples(lineGen, spanGen, gs.integers({ minValue: 0, maxValue: 15 })).map(([line, span, mask]) => { const startLine = Math.max(1, line - span); return { kind: "edited", startLine, line, published: [], publishedCommit: "1".repeat(40), editedLines: Array.from({ length: line - startLine + 1 }, (_, i) => startLine + i).filter((_, i) => (mask >> i) & 1) }; }),
  gs.tuples(lineGen, spanGen).map(([line, span]) => ({ kind: "unverified", startLine: Math.max(1, line - span), line })),
  gs.optional(lineGen).map((line) => ({ kind: "outdated", originalStartLine: line, originalLine: line, original: [], originalCommit: null })),
  gs.sampledFrom<GithubThreadPlacement>([{ kind: "file_level" }, { kind: "not_shown" }, { kind: "unplaceable", reason: "invalid_anchor" }, { kind: "unplaceable", reason: "unreadable" }])
);
const reviewGen = gs.arrays(gs.tuples(gs.sampledFrom(PATHS), gs.sampledFrom(["LEFT", "RIGHT"] as const), gs.booleans(), gs.optional(placementGen)), { maxSize: 12 }).map((rows) => {
  const [threads, positions]: [GithubReviewThread[], GithubThreadPosition[]] = [[], []];
  rows.forEach(([path, side, resolved, placement], i) => { const id = `t${String(i)}`; threads.push(reviewThread(id, { path, side, resolved })); if (placement) positions.push(at(id, placement)); });
  return { threads, positions };
});
const shownGen = gs.arrays(gs.tuples(gs.sampledFrom(PATHS), lineGen), { maxSize: 20 }).map((p) => new Set(p.map(([path, line]) => `${path}:${String(line)}`)));
const keyOf = (p: PlacedThread): [string, number] => [p.thread.anchor.path, p.kind === "line" ? p.line : p.kind === "outdated" ? (p.originalLine ?? 0) : 0];
const cmpKey = ([pa, la]: [string, number], [pb, lb]: [string, number]) => pa.localeCompare(pb) || la - lb;
const isLine = (p: GithubThreadPlacement | undefined): p is Extract<GithubThreadPlacement, { kind: "anchored" | "edited" | "unverified" }> =>
  p?.kind === "anchored" || p?.kind === "edited" || p?.kind === "unverified";

function expectModelDetails(model: Model, positions: GithubThreadPosition[]) {
  for (let i = 1; i < model.files.length; i++) expect(required(model.files[i - 1]).path.localeCompare(required(model.files[i]).path)).toBeLessThan(0);
  for (const file of model.files)
    file.threads.forEach((cur, i) => { expect(cur.thread.anchor.path).toBe(file.path); if (i > 0) expect(keyOf(required(file.threads[i - 1]))[1]).toBeLessThanOrEqual(keyOf(cur)[1]); });
  for (const { threadId, placement: p } of positions) {
    const placed = required(model.byThread.get(threadId));
    if (isLine(p)) expect(lineLabel(placed)).toBe(p.startLine < p.line ? `lines ${String(p.startLine)}–${String(p.line)}` : `line ${String(p.line)}`);
    if (p.kind === "edited" && placed.kind === "line" && p.startLine < p.line) {
      const [note, named] = [required(driftExplanation(placed)), lineList(p.editedLines)];
      if (named) expect(note.toLowerCase()).toContain(named); else expect(note).toMatch(/lines (added|inside)/);
    }
  }
}

test("buildReviewModel places threads, markers, outdated lists, labels and drift notes", () => {
  hegel.test((tc) => {
    const { threads, positions } = tc.draw(reviewGen);
    const shownLines = tc.draw(shownGen);
    const model = buildReviewModel(7, threads, positions, false, (p, _s, l) => shownLines.has(`${p}:${String(l)}`));
    const placements = new Map(positions.map((p) => [p.threadId, p.placement]));
    const placedIds = threads.filter((t) => placements.has(t.id)).map((t) => t.id).sort();
    expect([...model.byThread.keys()].sort()).toEqual(placedIds);
    expect(model.files.flatMap((f) => f.threads.map(({ thread }) => thread.id)).sort()).toEqual(placedIds);
    expect(model.openCount).toBe(threads.filter((t) => !t.resolved).length);
    expectModelDetails(model, positions);
    const expectedMarked = threads.filter((t) => { const p = placements.get(t.id); return isLine(p) && shownLines.has(`${t.anchor.path}:${String(p.line)}`); }).map((t) => t.id).sort();
    expect([...model.markerByKey.values()].flatMap((m) => m.threads.map(({ thread }) => thread.id)).sort()).toEqual(expectedMarked);
    for (const m of model.markerByKey.values()) {
      expect(m.key).toBe(markerKey(m.path, m.side, m.line));
      for (const p of m.threads) expect([p.inDiff, p.side, p.line, p.thread.anchor.path]).toEqual([true, sideName(p.thread.anchor.side), m.line, m.path]);
    }
    expect([...model.outdatedByPath.entries()].flatMap(([path, list]) => list.map(({ thread }) => { expect(thread.anchor.path).toBe(path); return thread.id; })).sort())
      .toEqual(threads.filter((t) => placements.get(t.id)?.kind === "outdated").map((t) => t.id).sort());
  });
});

test("hunksShow checks membership in hunk spans on the asked side", () => {
  hegel.test((tc) => {
    const hunks = tc.draw(gs.arrays(gs.tuples(lineGen, gs.integers({ minValue: 0, maxValue: 8 }), lineGen, gs.integers({ minValue: 0, maxValue: 8 }))
      .map(([additionStart, additionCount, deletionStart, deletionCount]) => ({ additionStart, additionCount, deletionStart, deletionCount })), { maxSize: 4 }));
    const [side, line] = [tc.draw(gs.sampledFrom(["additions", "deletions"] as const)), tc.draw(gs.integers({ minValue: 0, maxValue: 60 }))];
    const rows = new Set(hunks.flatMap((h) => Array.from({ length: side === "additions" ? h.additionCount : h.deletionCount }, (_, i) => (side === "additions" ? h.additionStart : h.deletionStart) + i)));
    expect(hunksShow(hunks, side, line)).toBe(rows.has(line));
  });
});

test("stepThread walks every thread once in key order and jumps strictly past lines", () => {
  hegel.test((tc) => {
    const { threads, positions } = tc.draw(reviewGen);
    const model = buildReviewModel(7, threads, positions, false);
    const placed = [...model.byThread.values()];
    for (const dir of [1, -1] as const) {
      const visited: PlacedThread[] = [];
      for (let cur = stepThread(model, null, dir); cur; cur = stepThread(model, { kind: "thread", id: cur.thread.id }, dir)) visited.push(cur);
      expect(visited.map(({ thread }) => thread.id).sort()).toEqual(placed.map(({ thread }) => thread.id).sort());
      for (let i = 1; i < visited.length; i++) expect(dir * cmpKey(keyOf(required(visited[i - 1])), keyOf(required(visited[i])))).toBeLessThanOrEqual(0);
    }
    expect(stepThread(model, { kind: "thread", id: "gone" }, 1)).toBe(stepThread(model, null, 1));
    const from: [string, number] = [tc.draw(gs.sampledFrom(PATHS)), tc.draw(gs.integers({ minValue: 0, maxValue: 42 }))];
    const dir = tc.draw(gs.sampledFrom([1, -1] as const));
    const past = (p: PlacedThread) => dir * cmpKey(keyOf(p), from) > 0;
    const next = stepThread(model, { kind: "line", path: from[0], line: from[1] }, dir);
    if (!placed.some(past)) { expect(next).toBeNull(); return; }
    expect(past(required(next))).toBe(true);
    for (const other of placed.filter(past)) expect(dir * cmpKey(keyOf(other), keyOf(required(next)))).toBeGreaterThanOrEqual(0);
  });
});

test("lineList round-trips exact sorted unique lines with runs collapsed", () => {
  hegel.test((tc) => {
    const lines = [...new Set(tc.draw(gs.arrays(lineGen, { maxSize: 12 })))].sort((a, b) => a - b);
    const text = lineList(lines);
    if (lines.length === 0) { expect(text).toBeNull(); return; }
    const parts = required(text).replace(/^lines? /, "").split(/, | and /).map((p) => p.split("–").map(Number));
    expect(parts.flatMap(([a, b = a]) => Array.from({ length: required(b) - required(a) + 1 }, (_, i) => required(a) + i))).toEqual(lines);
    expect(required(text).startsWith(lines.length === 1 ? "line " : "lines ")).toBe(true);
    for (let i = 1; i < parts.length; i++) expect(required(parts[i])[0]).toBeGreaterThan(required(required(parts[i - 1]).at(-1)) + 1);
  });
});
