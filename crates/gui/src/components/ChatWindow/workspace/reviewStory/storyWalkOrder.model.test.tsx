import { act, renderHook } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { useState } from "react";
import type { PublishedPr, WorktreeChange } from "../../../../bindings";
import { preparePatches } from "../../../thread/toolChange/preparePatches";
import { useWalkSteps } from "../hunkWalk/useHunkWalk";
import {
  reviewScope,
  savedState,
  useReviewedStore,
} from "../hunkWalk/reviewedSteps";
import {
  stepStart,
  type WalkPlace,
  type WalkStep,
} from "../hunkWalk/walkSteps";
import type { ReviewStory } from "./reviewStory";
import { saveLocalStory } from "./storyStorage";

// The story kept in this app, in memory: the last saved.
vi.mock("./storyStorage", async (original) => {
  let kept: ReviewStory | null = null;
  return {
    ...(await original<typeof import("./storyStorage")>()),
    loadLocalStory: async () => kept,
    saveLocalStory: async (story: ReviewStory) => {
      kept = story;
    },
  };
});
import { useStoryWalk } from "./useStoryWalk";

/*
 * Changes' walk with a PR's story (kept in this app) against a model: the
 * steps in the story's order and in source order, the groups (chapters,
 * files), the current step and the reviewed ones. Generated comparisons,
 * stories over a shuffle of their hunks (some left out), and sequences of
 * ⌥↑/↓, ⌥⇧↑/↓, v and order switches must leave the walk where the model
 * says:
 *
 * - the story's order is the default once its story is read;
 * - switching order keeps the current step (moved or not) and every mark;
 * - ⌥↑/↓ go to the neighbouring step in the current order, stopping at
 *   the ends;
 * - ⌥⇧↓ goes to the next group's first step (a chapter's in story order,
 *   a file's in source order), ⌥⇧↑ to the current group's first, or the
 *   previous group's when already there;
 * - v marks the step reviewed and goes on, or unmarks it in place;
 * - the sidebar's queue follows the order: in the story's, its chapters
 *   hold exactly the order's steps, grouped as the order is; in source
 *   order it is the file list, the steps in source order.
 */

const SCOPE = reviewScope(null, null, "story-walk-model");
const PR: PublishedPr = { repo: "o/r", number: 1, headOid: "h", baseOid: "b" };
const PATHS = ["a.rs", "b.rs", "c.rs"];

/** A modified file with `hunks` one-line edits, far enough apart to stay apart. */
function change(path: string, hunks: number): WorktreeChange {
  const body = Array.from({ length: hunks }, (_, i) => [
    `@@ -${20 * i + 1},1 +${20 * i + 1},1 @@`,
    `-old ${path} ${i}`,
    `+new ${path} ${i}`,
  ]).flat();
  return {
    path,
    old_path: null,
    status: "modified",
    marker: null,
    totals: { files: 1, additions: hunks, deletions: hunks, binary_files: 0 },
    patch: [
      `diff --git a/${path} b/${path}`,
      `--- a/${path}`,
      `+++ b/${path}`,
      ...body,
      "",
    ].join("\n"),
  } as WorktreeChange;
}

function drawStory(
  tc: hegel.TestCase,
  steps: readonly WalkStep[]
): ReviewStory {
  const shuffled = [...steps];
  for (let i = shuffled.length - 1; i > 0; i--) {
    const j = tc.draw(gs.integers({ minValue: 0, maxValue: i }));
    [shuffled[i], shuffled[j]] = [shuffled[j], shuffled[i]];
  }
  const chapters: ReviewStory["chapters"] = [];
  for (const step of shuffled) {
    if (tc.draw(gs.integers({ minValue: 0, maxValue: 5 })) === 0) continue;
    if (!chapters.length || tc.draw(gs.booleans()))
      chapters.push({ title: `c${chapters.length}`, summary: "", refs: [] });
    chapters.at(-1)!.refs.push({
      path: step.path,
      scope: "",
      hash: step.fingerprint,
      lines: null,
      why: step.id,
    });
  }
  return {
    version: 1,
    pr: { owner: "o", repo: "r", number: 1 },
    base: "b",
    head: "h",
    model: "m",
    explanation: "",
    chapters,
  };
}

/** The story's order and chapters, as the app lays them: told hunks, then the rest. */
function storyOrder(story: ReviewStory, steps: readonly WalkStep[]) {
  const told = story.chapters.map((chapter) =>
    chapter.refs.map((ref) => steps.find((s) => s.fingerprint === ref.hash)!)
  );
  const rest = steps.filter((s) => !told.flat().includes(s));
  const groups = [...told, rest].filter((g) => g.length);
  const chapterOf = new Map(groups.flatMap((g, c) => g.map((s) => [s.id, c])));
  return { steps: groups.flat(), group: (s: WalkStep) => chapterOf.get(s.id) };
}

afterEach(() => {
  localStorage.clear();
  useReviewedStore.setState(savedState());
});

test("orders keep the step and its marks; moves follow the order's groups", () =>
  hegel.testAsync(
    async (tc) => {
      localStorage.clear();
      act(() => useReviewedStore.setState(savedState()));
      const counts = PATHS.map((): number =>
        tc.draw(gs.integers({ minValue: 0, maxValue: 3 }))
      );
      if (!counts.some((n) => n > 0)) counts[0] = 1;
      const files = PATHS.flatMap((path, p) =>
        counts[p] ? [change(path, counts[p])] : []
      );
      const parsed = preparePatches({
        kind: "patch",
        patches: files.map((file) => file.patch),
        review: true,
      });
      const cut = renderHook(() => useWalkSteps(files, parsed));
      const steps = cut.result.current!;
      cut.unmount();
      const story = drawStory(tc, steps);
      await saveLocalStory(story);

      const { result, unmount } = renderHook(() => {
        const [place, setPlace] = useState<WalkPlace | null>(null);
        return useStoryWalk({
          steps,
          pr: PR,
          title: null,
          ticket: null,
          worktreePath: "/tmp",
          symbols: undefined,
          place,
          goTo: (step) => {
            setPlace(stepStart(step));
          },
          scope: SCOPE,
        });
      });
      try {
        await act(async () => {});
        const orders = {
          story: storyOrder(story, steps),
          source: { steps, group: (s: WalkStep) => s.path },
        };
        expect(result.current.story?.orderKey).toBe("story");
        const m = {
          key: "story" as "story" | "source",
          current: orders.story.steps[0].id,
          reviewed: new Set<string>(),
        };
        const operations = tc.draw(gs.integers({ minValue: 1, maxValue: 30 }));
        for (let n = 0; n < operations; n++) {
          const { steps: order, group } = orders[m.key];
          const at = order.findIndex((s) => s.id === m.current);
          const groupStart = (i: number) => {
            let start = i;
            while (start > 0 && group(order[start - 1]) === group(order[i]))
              start--;
            return start;
          };
          const op = tc.draw(
            gs.sampledFrom([
              "up",
              "down",
              "groupUp",
              "groupDown",
              "review",
              "switch",
            ] as const)
          );
          act(() => {
            const { walk, story: told } = result.current;
            if (op === "up") walk.move(-1);
            else if (op === "down") walk.move(1);
            else if (op === "groupUp") walk.moveGroup(-1);
            else if (op === "groupDown") walk.moveGroup(1);
            else if (op === "review") walk.toggleReviewed();
            else told!.setOrder(m.key === "story" ? "source" : "story");
          });
          if (op === "up") m.current = order[Math.max(at - 1, 0)].id;
          else if (op === "down")
            m.current = order[Math.min(at + 1, order.length - 1)].id;
          else if (op === "groupUp") {
            const start = groupStart(at);
            m.current =
              order[start < at ? start : groupStart(Math.max(start - 1, 0))].id;
          } else if (op === "groupDown") {
            let next = at;
            while (
              next < order.length &&
              group(order[next]) === group(order[at])
            )
              next++;
            if (next < order.length) m.current = order[next].id;
          } else if (op === "review") {
            if (m.reviewed.has(m.current)) m.reviewed.delete(m.current);
            else {
              m.reviewed.add(m.current);
              m.current = order[Math.min(at + 1, order.length - 1)].id;
            }
          } else m.key = m.key === "story" ? "source" : "story";

          const { walk } = result.current;
          expect(result.current.story?.orderKey).toBe(m.key);
          expect(walk.steps?.map((s) => s.id)).toEqual(
            orders[m.key].steps.map((s) => s.id)
          );
          expect(walk.step?.id).toBe(m.current);
          expect(walk.index).toBe(
            orders[m.key].steps.findIndex((s) => s.id === m.current)
          );
          expect([...walk.reviewed].sort()).toEqual([...m.reviewed].sort());
          expect(walk.source?.map((s) => s.id)).toEqual(steps.map((s) => s.id));
          const { queue } = result.current;
          if (m.key === "source") expect(queue.chapters).toBeNull();
          else {
            const chapters = queue.chapters!.map((chapter) =>
              chapter.entries.map((entry) => entry.step.id)
            );
            expect(chapters.flat()).toEqual(
              orders.story.steps.map((s) => s.id)
            );
            for (const ids of chapters) {
              expect(ids.length).toBeGreaterThan(0);
              const groups = new Set(
                ids.map((id) =>
                  orders.story.group(steps.find((s) => s.id === id)!)
                )
              );
              expect(groups.size).toBe(1);
            }
            expect(
              new Set(
                chapters.map((ids) =>
                  orders.story.group(steps.find((s) => s.id === ids[0])!)
                )
              ).size
            ).toBe(chapters.length);
          }
        }
      } finally {
        unmount();
      }
    },
    { testCases: 100 }
  ));
