import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { WalkStep } from "../hunkWalk/walkSteps";
import { chapterWalk, type StoryEntry } from "./reviewStory";

const KINDS = ["story", "unplaced", "new"] as const;

test("a walk has every step once, in the chapters' order, without the empty chapters", () => {
  hegel.test((tc) => {
    let made = 0;
    const entry = (): StoryEntry => ({ step: { id: `s${String(made++)}` } as unknown as WalkStep, why: null, changed: false });
    const chapters = Array.from({ length: tc.draw(gs.integers({ minValue: 0, maxValue: 5 })) }, (_, i) => ({
      title: `c${String(i)}`,
      summary: "",
      kind: tc.draw(gs.sampledFrom(KINDS)),
      entries: Array.from({ length: tc.draw(gs.integers({ minValue: 0, maxValue: 3 })) }, entry),
    }));
    const walk = chapterWalk(chapters);
    const told = chapters.filter(({ entries }) => entries.length > 0);

    expect(walk.chapters.map(({ title }) => title)).toEqual(told.map(({ title }) => title));
    expect(walk.chapters.flatMap(({ kind, number }) => (kind === "story" ? [number] : []))).toEqual(
      told.filter(({ kind }) => kind === "story").map((_, i) => i + 1)
    );
    expect(walk.chapters.filter(({ kind, number }) => kind !== "story" && number !== null)).toEqual([]);
    expect(walk.order.steps).toEqual(told.flatMap(({ entries }) => entries.map(({ step }) => step)));
    told.forEach(({ entries }, chapter) => {
      entries.forEach((shown, position) => {
        expect(walk.byStep.get(shown.step.id)).toEqual({ chapter, position, entry: shown });
        expect(walk.order.groupOf(shown.step)).toBe(String(chapter));
      });
    });
  });
});
