import { required } from "../../../../test/required";
import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { ChangedSymbols, ReviewStoryAmendment } from "../../../../bindings";
import type { WalkStep } from "../hunkWalk/walkSteps";
import {
  NEW_SINCE_STORY, NOT_IN_STORY, amendStory, declarationPaths, parseReviewStory,
  storyFromDraft, storyHunks, storyWalk, type ReviewStory, type StoryRef, type StoryWalk,
} from "./reviewStory";

const PATHS = ["a.rs", "b.rs", "c.rs"];
const SCOPES = ["", "fn a", "impl X > fn b"];
const PR = { owner: "o", repo: "r", number: 7 };
interface Hunk { path: string; content: number; scope: string }
const fp = (path: string, content: number | string) => `fp:${path}:${String(content)}`;
const scopeIn = (hunks: readonly Hunk[]) => (step: WalkStep) => required(hunks[Number(step.id.slice(1))]).scope;

const stepsOf = (hunks: readonly Hunk[]): WalkStep[] =>
  hunks.map((h, i) => ({ id: `s${String(i)}`, path: h.path, fingerprint: fp(h.path, h.content), rows: [{ kind: "add", text: `l${String(h.content)}`, oldLine: null, newLine: 10 * (i + 1), noNewline: false }] }) as unknown as WalkStep);

const drawHunks = (tc: hegel.TestCase): Hunk[] =>
  Array.from({ length: tc.draw(gs.integers({ minValue: 1, maxValue: 8 })) }, () => ({
    path: tc.draw(gs.sampledFrom(PATHS)), content: tc.draw(gs.integers({ minValue: 0, maxValue: 3 })), scope: tc.draw(gs.sampledFrom(SCOPES)),
  }));

function drawStory(tc: hegel.TestCase, hunks: readonly Hunk[]): ReviewStory {
  const made: StoryRef[] = [];
  const drawRef = (): StoryRef => {
    const kind = tc.draw(gs.sampledFrom(["exact", "changed", "unknown", "again"] as const));
    const h = required(hunks[tc.draw(gs.integers({ minValue: 0, maxValue: hunks.length - 1 }))]);
    const why = `w${String(made.length)}`;
    if (kind === "again" && made.length) return { ...required(made[tc.draw(gs.integers({ minValue: 0, maxValue: made.length - 1 }))]), why };
    if (kind === "changed") return { path: h.path, scope: h.scope, hash: fp(h.path, "old"), lines: { start: 1, end: 1 }, why };
    if (kind === "unknown") return { path: tc.draw(gs.sampledFrom([...PATHS, "gone.rs"])), scope: tc.draw(gs.sampledFrom(SCOPES)), hash: fp("gone.rs", 0), lines: { start: 1, end: 1 }, why };
    return { path: h.path, scope: h.scope, hash: fp(h.path, h.content), lines: { start: 1, end: 1 }, why };
  };
  return {
    version: 1, pr: PR, base: "base", head: tc.draw(gs.sampledFrom(["head", "old-head"])), model: "m", explanation: "It works.",
    chapters: Array.from({ length: tc.draw(gs.integers({ minValue: 0, maxValue: 4 })) }, (_, c) => ({
      title: `c${String(c)}`, summary: `s${String(c)}`,
      refs: Array.from({ length: tc.draw(gs.integers({ minValue: 0, maxValue: 4 })) }, () => { const r = drawRef(); made.push(r); return r; }),
    })),
  };
}

function expectCovers(walk: StoryWalk, steps: readonly WalkStep[]) {
  const walked = walk.order.steps.map((s) => s.id);
  expect([...walked].sort()).toEqual(steps.map((s) => s.id).sort());
  expect(walk.chapters.every((c) => c.entries.length > 0)).toBe(true);
  expect(walked).toEqual(walk.chapters.flatMap((c) => c.entries.map((e) => e.step.id)));
  const seen = new Set<string>();
  walk.order.steps.map((s) => walk.order.groupOf(s)).forEach((g, i, arr) => { if (i > 0 && arr[i - 1] !== g) expect(seen.has(g)).toBe(false); seen.add(g); });
}

test("storyWalk covers every hunk once, prefers exact over scope matches, preserves order, and places leftovers last", () => {
  hegel.test((tc) => {
    const hunks = drawHunks(tc); const steps = stepsOf(hunks); const story = drawStory(tc, hunks); const scopeOf = scopeIn(hunks);
    const walk = storyWalk(story, steps, scopeOf, "head");
    expectCovers(walk, steps);
    const refs = story.chapters.flatMap((ch, c) => ch.refs.map((ref) => ({ ref, c })));
    const byWhy = new Map(refs.map((r) => [r.ref.why, r]));
    const told = walk.chapters.filter((c) => c.kind === "story");
    expect(told.map((c) => c.number)).toEqual(told.map((_, i) => i + 1));
    let placed = 0;
    for (const ch of told) {
      const idx = ch.entries.map((e) => {
        const from = required(byWhy.get(required(e.why)));
        expect(e.step.path).toBe(from.ref.path);
        if (e.changed) { expect(scopeOf(e.step)).toBe(from.ref.scope); expect(e.step.fingerprint).not.toBe(from.ref.hash); }
        else expect(e.step.fingerprint).toBe(from.ref.hash);
        return refs.indexOf(from);
      });
      expect(idx).toEqual([...idx].sort((a, b) => a - b));
      placed += idx.length;
    }
    expect(walk.dropped).toBe(refs.length - placed);
    expect(storyWalk(walk.live, steps, scopeOf, "head").order.steps).toEqual(walk.order.steps);
    for (const hash of new Set(steps.map((s) => s.fingerprint))) {
      const exact = told.flatMap((c) => c.entries).filter((e) => !e.changed && e.step.fingerprint === hash).length;
      expect(exact).toBe(Math.min(refs.filter((r) => r.ref.hash === hash).length, steps.filter((s) => s.fingerprint === hash).length));
    }
    const app = walk.chapters.filter((c) => c.kind !== "story");
    expect(app.length).toBeLessThanOrEqual(1);
    if (app[0]) { expect(walk.chapters.at(-1)).toBe(app[0]); expect(app[0].title).toBe(story.head === "head" ? NOT_IN_STORY : NEW_SINCE_STORY); expect(app[0].entries.map((e) => e.step.id)).toEqual(walk.unplaced.map((s) => s.id)); }
  }, { testCases: 250 });
});

test("storyFromDraft and amendStory deduplicate, preserve chapters, cover all hunks, and round-trip JSON", () => {
  hegel.test((tc) => {
    const hunks = drawHunks(tc); const steps = stepsOf(hunks); const scopeOf = scopeIn(hunks);
    const sent = storyHunks(steps, scopeOf); const ids = [...sent.map((h) => h.id), "h0", "nope"];
    const draft = {
      title: "Title",
      explanation: " Summary ",
      chapters: Array.from({ length: tc.draw(gs.integers({ minValue: 0, maxValue: 3 })) }, (_, c) => ({
        title: `c${String(c)}`, summary: "s",
        refs: Array.from({ length: tc.draw(gs.integers({ minValue: 0, maxValue: 5 })) }, () => ({ hunk: tc.draw(gs.sampledFrom(ids)), why: "w" })),
      })),
    };
    const { story, dropped } = storyFromDraft(draft, steps, scopeOf, { pr: PR, base: "b", head: "h", model: "m" });
    const named = draft.chapters.flatMap((c) => c.refs);
    const validDraft = new Set(named.map((r) => r.hunk).filter((id) => sent.some((h) => h.id === id)));
    expect(dropped).toBe(named.length - validDraft.size);
    const walk1 = storyWalk(story, steps, scopeOf, "h"); expectCovers(walk1, steps);
    expect(walk1.unplaced.length).toBe(steps.length - validDraft.size);

    const placing = walk1.unplaced; const fresh = tc.draw(gs.integers({ minValue: 0, maxValue: 2 }));
    const amendIds = [...storyHunks(placing, scopeOf).map((h) => h.id), "nope"];
    const amendment: ReviewStoryAmendment = {
      chapters: Array.from({ length: fresh }, (_, i) => ({ title: `n${String(i)}`, summary: "s" })),
      refs: Array.from({ length: tc.draw(gs.integers({ minValue: 0, maxValue: 5 })) }, () => ({ hunk: tc.draw(gs.sampledFrom(amendIds)), chapter: tc.draw(gs.integers({ minValue: 0, maxValue: story.chapters.length + fresh })), why: "p" })),
    };
    const { story: amended, dropped: amendDropped } = amendStory(story, amendment, placing, scopeOf, { base: "b2", head: "h2" });
    const used = new Set<string>();
    const validAmend = amendment.refs.filter((r) => { const ok = r.hunk !== "nope" && !used.has(r.hunk) && r.chapter < story.chapters.length + fresh; if (ok) used.add(r.hunk); return ok; });
    expect(amendDropped).toBe(amendment.refs.length - validAmend.length);
    const walk2 = storyWalk(amended, steps, scopeOf, "h2"); expectCovers(walk2, steps);
    expect(walk2.unplaced.length).toBe(placing.length - validAmend.length);
    expect(parseReviewStory(JSON.stringify(amended))).toEqual(amended);
  }, { testCases: 200 });
});

test("parseReviewStory rejects malformed inputs and declarationPaths resolves innermost scope", () => {
  for (const bad of ["{", "[]", "null", JSON.stringify({ version: 2, pr: PR })]) expect(parseReviewStory(bad)).toBeNull();
  const seg = (keyword: string, name: string) => ({ kind: "function" as never, keyword, name, old_line: 1, new_line: 1 });
  const symbols = {
    symbols: [{
      edits: [
        { path: "src/a.rs", declaration: { scope: [seg("impl", "A")], subject: seg("fn", "f"), change: { kind: "modified" }, parts: [{ kind: "changed", old: { start: 8, end: 9 }, new: { start: 10, end: 12 } }] } },
        { path: "src/a.rs", declaration: { scope: [], subject: seg("impl", "A"), change: { kind: "modified" }, parts: [{ kind: "added", new: { start: 2, end: 30 } }] } },
        { path: "src/a.rs", declaration: { scope: [], subject: seg("fn", "gone"), change: { kind: "removed", old: { start: 40, end: 44 }, head: 40 }, parts: [] } },
      ],
    }],
  } as unknown as ChangedSymbols;
  const scopeOf = declarationPaths(symbols);
  const at = (kind: "add" | "del", line: number) => ({ path: "src/a.rs", rows: [{ kind, text: "", oldLine: kind === "del" ? line : null, newLine: kind === "add" ? line : null, noNewline: false }] }) as unknown as WalkStep;
  expect([scopeOf(at("add", 11)), scopeOf(at("add", 3)), scopeOf(at("del", 42)), scopeOf(at("add", 99)), declarationPaths(null)(at("add", 11))]).toEqual(["impl A > fn f", "impl A", "fn gone", "", ""]);
});
