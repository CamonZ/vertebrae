import { beforeEach, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import {
  MAX_SAVED_SCOPES,
  STORAGE_KEY,
  parseSavedMarks,
  reviewScope,
  savedState,
  useReviewedStore,
  type ReviewScope,
} from "./reviewedSteps";
import type { WalkStep } from "./walkSteps";

/*
 * Reviewed marks against a model: per scope, the set of step contents
 * (fingerprints) marked reviewed. Generated sequences of marking and
 * unmarking, pushes that rewrite a hunk, restarts and corrupted storage:
 *
 * - a step reads reviewed exactly when the model has its content marked;
 * - a PR's marks (saved for its reader) survive a restart, any other
 *   comparison's do not;
 * - a hunk a push rewrote is no longer reviewed, and its mark is dropped;
 * - storage that is not marks reads as none.
 */

const SCOPES: readonly ReviewScope[] = [
  reviewScope("https://github.com/o/r/pull/1", "octo", "q1"),
  reviewScope("https://github.com/o/r/pull/2", "octo", "q2"),
  reviewScope("https://github.com/o/r/pull/1", "other", "q1"),
  // No viewer known: the comparison's, for this run only.
  reviewScope("https://github.com/o/r/pull/3", null, "q3"),
  reviewScope(null, "octo", "q4"),
];
const CORRUPT = [
  "{",
  "[]",
  "null",
  '"marks"',
  '{"pr:x@y":5}',
  '{"pr:x@y":[1,"a"]}',
];

const step = (id: number, content: number): WalkStep =>
  ({ id: `step-${id}`, fingerprint: `fp-${id}-${content}` }) as WalkStep;

interface Model {
  /** Each scope's steps now: content numbers by step. */
  steps: number[][];
  marked: Set<string>[];
}

const stepsOf = (m: Model, scope: number) =>
  m.steps[scope].map((content, id) => step(id, content));

/** The step ids the store reads as reviewed, the way the walk reads them. */
function reviewedIds(scope: number, steps: readonly WalkStep[]) {
  const marks = new Set(
    useReviewedStore.getState().marks[SCOPES[scope].key] ?? []
  );
  return steps
    .filter((each) => marks.has(each.fingerprint))
    .map((each) => each.id);
}

function expectModel(m: Model) {
  SCOPES.forEach((_, scope) => {
    const steps = stepsOf(m, scope);
    expect(reviewedIds(scope, steps)).toEqual(
      steps
        .filter((each) => m.marked[scope].has(each.fingerprint))
        .map((each) => each.id)
    );
  });
}

const restart = () => useReviewedStore.setState(savedState());

beforeEach(() => {
  localStorage.clear();
  restart();
});

test("marks follow content, survive restarts for a PR's reader, and drop corrupt storage", () =>
  hegel.test(
    (tc) => {
      localStorage.clear();
      restart();
      const m: Model = {
        steps: SCOPES.map(() =>
          Array.from(
            { length: tc.draw(gs.integers({ minValue: 1, maxValue: 5 })) },
            () => 0
          )
        ),
        marked: SCOPES.map(() => new Set()),
      };
      const operations = tc.draw(gs.integers({ minValue: 1, maxValue: 25 }));
      for (let i = 0; i < operations; i++) {
        const scope = tc.draw(
          gs.integers({ minValue: 0, maxValue: SCOPES.length - 1 })
        );
        const id = tc.draw(
          gs.integers({ minValue: 0, maxValue: m.steps[scope].length - 1 })
        );
        const operation = tc.draw(
          gs.sampledFrom([
            "mark",
            "unmark",
            "push",
            "restart",
            "corrupt",
          ] as const)
        );
        if (operation === "mark" || operation === "unmark") {
          const steps = stepsOf(m, scope);
          const on = operation === "mark";
          useReviewedStore
            .getState()
            .setReviewed(SCOPES[scope], steps, steps[id], on);
          // Marking keeps only marks of the steps there are now.
          const present = new Set(steps.map((each) => each.fingerprint));
          m.marked[scope] = new Set(
            [...m.marked[scope]].filter((mark) => present.has(mark))
          );
          if (on) m.marked[scope].add(steps[id].fingerprint);
          else m.marked[scope].delete(steps[id].fingerprint);
        } else if (operation === "push") {
          // The hunk's lines change: its old content's mark no longer applies.
          m.steps[scope][id] += 1;
        } else if (operation === "restart") {
          restart();
          SCOPES.forEach((each, s) => {
            if (!each.saved) m.marked[s] = new Set();
          });
        } else {
          localStorage.setItem(STORAGE_KEY, tc.draw(gs.sampledFrom(CORRUPT)));
          restart();
          m.marked = SCOPES.map(() => new Set());
        }
        expectModel(m);
      }
    },
    { testCases: 300 }
  ));

test("storage keeps the PRs reviewed most recently, and no other comparison", () => {
  const steps = [step(0, 0)];
  const prs = Array.from({ length: MAX_SAVED_SCOPES + 6 }, (_, i) =>
    reviewScope(`https://github.com/o/r/pull/${i}`, "octo", `q${i}`)
  );
  for (const scope of prs)
    useReviewedStore.getState().setReviewed(scope, steps, steps[0], true);
  // Reviewing an old PR again makes it recent.
  useReviewedStore.getState().setReviewed(prs[0], steps, steps[0], true);
  useReviewedStore
    .getState()
    .setReviewed(reviewScope(null, "octo", "local"), steps, steps[0], true);
  const stored = Object.keys(
    parseSavedMarks(localStorage.getItem(STORAGE_KEY))
  );
  expect(stored).toEqual([...prs.slice(7), prs[0]].map((scope) => scope.key));
});
