import { act, renderHook } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { useState } from "react";
import type { PublishedPr, WorktreeChange } from "../../../../bindings";
import { required } from "../../../../test/required";
import { preparePatches } from "../../../thread/toolChange/preparePatches";
import { reviewScope, savedState, useReviewedStore } from "../hunkWalk/reviewedSteps";
import { useWalkSteps } from "../hunkWalk/useHunkWalk";
import { stepStart, type WalkPlace, type WalkStep } from "../hunkWalk/walkSteps";
import type { ReviewStory } from "./reviewStory";
import { saveLocalStory } from "./storyStorage";

vi.mock("./storyStorage", async (orig) => {
  let kept: ReviewStory | null = null;
  return { ...(await orig<typeof import("./storyStorage")>()), loadLocalStory: async () => kept, saveLocalStory: async (s: ReviewStory) => { kept = s; } };
});
import { useStoryWalk } from "./useStoryWalk";

const SCOPE = reviewScope(null, null, "story-walk-model"), PR: PublishedPr = { repo: "o/r", number: 1, headOid: "h", baseOid: "b" }, PATHS = ["a.rs", "b.rs", "c.rs"];
const change = (path: string, hunks: number): WorktreeChange => ({
  path, old_path: null, status: "modified", marker: null, totals: { files: 1, additions: hunks, deletions: hunks, binary_files: 0 },
  patch: [`diff --git a/${path} b/${path}`, `--- a/${path}`, `+++ b/${path}`,
    ...Array.from({ length: hunks }, (_, i) => [`@@ -${String(20 * i + 1)},1 +${String(20 * i + 1)},1 @@`, `-old ${path} ${String(i)}`, `+new ${path} ${String(i)}`]).flat(), ""].join("\n"),
}) as WorktreeChange;
function drawStory(tc: hegel.TestCase, steps: readonly WalkStep[]): ReviewStory {
  const shuffled = [...steps];
  for (let i = shuffled.length - 1; i > 0; i--) { const j = tc.draw(gs.integers({ minValue: 0, maxValue: i })); [shuffled[i], shuffled[j]] = [shuffled[j], shuffled[i]]; }
  const chapters: ReviewStory["chapters"] = [];
  for (const s of shuffled) {
    if (tc.draw(gs.integers({ minValue: 0, maxValue: 5 })) === 0) continue;
    if (!chapters.length || tc.draw(gs.booleans())) chapters.push({ title: `c${String(chapters.length)}`, summary: "", refs: [] });
    required(chapters.at(-1)).refs.push({ path: s.path, scope: "", hash: s.fingerprint, lines: null, why: s.id });
  }
  return { version: 1, pr: { owner: "o", repo: "r", number: 1 }, base: "b", head: "h", model: "m", explanation: "", chapters };
}
function storyOrder(story: ReviewStory, steps: readonly WalkStep[]) {
  const told = story.chapters.map((c) => c.refs.map((r) => required(steps.find((s) => s.fingerprint === r.hash))));
  const groups = [...told, steps.filter((s) => !told.flat().includes(s))].filter((g) => g.length);
  const chapterOf = new Map(groups.flatMap((g, c) => g.map((s) => [s.id, c])));
  return { steps: groups.flat(), group: (s: WalkStep) => chapterOf.get(s.id) };
}
afterEach(() => { localStorage.clear(); useReviewedStore.setState(savedState()); });

test("orders keep the step and its marks; moves follow the order's groups", () => hegel.testAsync(async (tc) => {
  localStorage.clear(); act(() => { useReviewedStore.setState(savedState()); });
  const counts = PATHS.map(() => tc.draw(gs.integers({ minValue: 0, maxValue: 3 })));
  if (!counts.some((n) => n > 0)) counts[0] = 1;
  const files = PATHS.flatMap((p, i) => (counts[i] ? [change(p, counts[i])] : []));
  const cut = renderHook(() => useWalkSteps(files, preparePatches({ kind: "patch", patches: files.map((f) => f.patch), review: true })));
  const steps = required(cut.result.current); cut.unmount();
  const story = drawStory(tc, steps); await saveLocalStory(story);
  const { result, unmount } = renderHook(() => {
    const [place, setPlace] = useState<WalkPlace | null>(null);
    return useStoryWalk({ steps, pr: PR, title: null, ticket: null, worktreePath: "/tmp", symbols: undefined, place, goTo: (s) => { setPlace(stepStart(s)); }, scope: SCOPE });
  });
  try {
    await act(async () => {});
    const orders = { story: storyOrder(story, steps), source: { steps, group: (s: WalkStep) => s.path } };
    const m = { key: "story" as "story" | "source", current: required(orders.story.steps[0]).id, reviewed: new Set<string>() };
    expect(result.current.story?.orderKey).toBe("story");
    for (let n = tc.draw(gs.integers({ minValue: 1, maxValue: 20 })); n > 0; n--) {
      const { steps: order, group } = orders[m.key], at = order.findIndex((s) => s.id === m.current);
      const groupStart = (i: number) => { let s = i; while (s > 0 && group(required(order[s - 1])) === group(required(order[i]))) s--; return s; };
      const op = tc.draw(gs.sampledFrom(["up", "down", "groupUp", "groupDown", "review", "switch"] as const));
      act(() => {
        const { walk, story: told } = result.current;
        if (op === "up") walk.move(-1); else if (op === "down") walk.move(1); else if (op === "groupUp") walk.moveGroup(-1);
        else if (op === "groupDown") walk.moveGroup(1); else if (op === "review") walk.toggleReviewed(); else required(told).setOrder(m.key === "story" ? "source" : "story");
      });
      if (op === "up") m.current = required(order[Math.max(at - 1, 0)]).id;
      else if (op === "down") m.current = required(order[Math.min(at + 1, order.length - 1)]).id;
      else if (op === "groupUp") { const s = groupStart(at); m.current = required(order[s < at ? s : groupStart(Math.max(s - 1, 0))]).id; }
      else if (op === "groupDown") { let next = at; while (next < order.length && group(required(order[next])) === group(required(order[at]))) next++; if (next < order.length) m.current = required(order[next]).id; }
      else if (op === "review") { if (m.reviewed.has(m.current)) m.reviewed.delete(m.current); else { m.reviewed.add(m.current); m.current = required(order[Math.min(at + 1, order.length - 1)]).id; } }
      else m.key = m.key === "story" ? "source" : "story";
      const { walk, queue } = result.current;
      expect([result.current.story?.orderKey, walk.step?.id, walk.index]).toEqual([m.key, m.current, orders[m.key].steps.findIndex((s) => s.id === m.current)]);
      expect([walk.steps?.map((s) => s.id), [...walk.reviewed].sort()]).toEqual([orders[m.key].steps.map((s) => s.id), [...m.reviewed].sort()]);
      if (m.key === "source") expect(queue.chapters).toBeNull();
      else expect(required(queue.chapters).flatMap((c) => c.entries.map((e) => e.step.id))).toEqual(orders.story.steps.map((s) => s.id));
    }
  } finally { unmount(); }
}, { testCases: 50 }));
