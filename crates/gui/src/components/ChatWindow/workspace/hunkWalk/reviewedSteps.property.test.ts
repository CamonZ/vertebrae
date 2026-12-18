import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { beforeEach, expect, test } from "vitest";
import { required } from "../../../../test/required";
import { MAX_SAVED_SCOPES, STORAGE_KEY, parseSavedMarks, reviewScope, savedState, useReviewedStore } from "./reviewedSteps";
import type { WalkStep } from "./walkSteps";

const SCOPES = [
  reviewScope("https://github.com/o/r/pull/1", "octo", "q1"),
  reviewScope("https://github.com/o/r/pull/2", "octo", "q2"),
  reviewScope("https://github.com/o/r/pull/1", "other", "q1"),
  reviewScope("https://github.com/o/r/pull/3", null, "q3"),
  reviewScope(null, "octo", "q4"),
];
const CORRUPT = ["{", "[]", "null", '"marks"', '{"pr:x@y":5}', '{"pr:x@y":[1,"a"]}'];
const step = (id: number, c: number): WalkStep => ({ id: `s-${String(id)}`, fingerprint: `fp-${String(id)}-${String(c)}` }) as WalkStep;
const restart = () => { useReviewedStore.setState(savedState()); };
beforeEach(() => { localStorage.clear(); restart(); });

test("marks follow content, survive restarts for a PR's reader, and drop corrupt storage", () => {
  hegel.test((tc) => {
    localStorage.clear(); restart();
    const stepsByScope = SCOPES.map(() => Array.from({ length: tc.draw(gs.integers({ minValue: 1, maxValue: 5 })) }, () => 0));
    let marked = SCOPES.map(() => new Set<string>());
    for (let i = 0, ops = tc.draw(gs.integers({ minValue: 1, maxValue: 25 })); i < ops; i++) {
      const s = tc.draw(gs.integers({ minValue: 0, maxValue: SCOPES.length - 1 }));
      const versions = required(stepsByScope[s]);
      const id = tc.draw(gs.integers({ minValue: 0, maxValue: versions.length - 1 }));
      const op = tc.draw(gs.sampledFrom(["mark", "unmark", "push", "restart", "corrupt"] as const));
      if (op === "mark" || op === "unmark") {
        const steps = versions.map((c, idx) => step(idx, c));
        const on = op === "mark";
        useReviewedStore.getState().setReviewed(required(SCOPES[s]), steps, required(steps[id]), on);
        const present = new Set(steps.map((x) => x.fingerprint));
        marked[s] = new Set([...required(marked[s])].filter((m) => present.has(m)));
        if (on) marked[s].add(required(steps[id]).fingerprint); else marked[s].delete(required(steps[id]).fingerprint);
      } else if (op === "push") { versions[id] = required(versions[id]) + 1; }
      else if (op === "restart") { restart(); SCOPES.forEach((sc, idx) => { if (!sc.saved) marked[idx] = new Set(); }); }
      else { localStorage.setItem(STORAGE_KEY, tc.draw(gs.sampledFrom(CORRUPT))); restart(); marked = SCOPES.map(() => new Set()); }
      SCOPES.forEach((sc, idx) => {
        const steps = required(stepsByScope[idx]).map((c, k) => step(k, c));
        const storeMarks = new Set(useReviewedStore.getState().marks[sc.key] ?? []);
        expect(steps.filter((x) => storeMarks.has(x.fingerprint)).map((x) => x.id))
          .toEqual(steps.filter((x) => required(marked[idx]).has(x.fingerprint)).map((x) => x.id));
      });
    }
  }, { testCases: 300 });
});

test("storage keeps the PRs reviewed most recently, and no other comparison", () => {
  const steps = [step(0, 0)];
  const prs = Array.from({ length: MAX_SAVED_SCOPES + 6 }, (_, i) => reviewScope(`https://github.com/o/r/pull/${String(i)}`, "octo", `q${String(i)}`));
  for (const sc of prs) useReviewedStore.getState().setReviewed(sc, steps, required(steps[0]), true);
  useReviewedStore.getState().setReviewed(required(prs[0]), steps, required(steps[0]), true);
  useReviewedStore.getState().setReviewed(reviewScope(null, "octo", "local"), steps, required(steps[0]), true);
  expect(Object.keys(parseSavedMarks(localStorage.getItem(STORAGE_KEY)))).toEqual([...prs.slice(7), prs[0]].map((sc) => required(sc).key));
});
