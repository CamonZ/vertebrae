import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { ReviewStory } from "../../bindings";
import type { WalkStep } from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import { toldStory } from "./story";

const int = (minValue: number, maxValue: number) => gs.integers({ minValue, maxValue });

test("a told walk has every step once, whatever the placement names", () => {
  hegel.test((tc) => {
    const steps = Array.from({ length: tc.draw(int(0, 8)) }, (_, i) => ({
      id: `s${String(i)}`,
      path: tc.draw(gs.sampledFrom(["a.rs", "b.rs"])),
      fingerprint: String(tc.draw(int(0, 2))),
    })) as unknown as WalkStep[];
    // The daemon's chunks, and now and then one this page has no step for.
    const chunks = steps.map(({ path, fingerprint }) => ({ path, fingerprint, scope: "", lines: null }));
    if (tc.draw(gs.booleans())) chunks.push({ path: "c.rs", fingerprint: "9", scope: "", lines: null });
    const some = () => Array.from({ length: tc.draw(int(0, 5)) }, () => tc.draw(int(0, 9)));
    const chapter = () => ({ title: "T", summary: "", chunks: some().map((chunk) => ({ chunk, why: "w", changed: false })) });
    const story: ReviewStory = {
      explanation: "", unverified: [], model: null, written_at: "",
      placement: {
        chapters: [chapter(), chapter()], left_out: some(), new: some(), gone: 0,
        // What the diagrams name is there or not.
        diagrams: Array.from({ length: tc.draw(int(0, 3)) }, (_, i) => ({
          title: String(i), source: "",
          shows: { chapter: tc.draw(gs.booleans()) ? tc.draw(int(0, 4)) : null, beats: some().map((at) => ({ beat: String(at), chapter: tc.draw(int(0, 4)) })) },
          parts: some().map((code) => ({ part: String(code), code })),
        })),
      },
    };

    const { order, chapters, byStep, diagrams } = toldStory(story, chunks, steps);

    expect(diagrams.map(({ title }) => title)).toEqual(story.placement.diagrams.map(({ title }) => title));
    for (const { chapter: shown, beats, parts } of diagrams) {
      for (const at of [shown ?? [], ...beats.values()].flat()) expect(chapters.at(at)?.kind).toBe("story");
      for (const step of parts.values()) expect(steps).toContain(step);
    }

    expect(order.steps.map((step) => step.id).sort()).toEqual(steps.map((step) => step.id).sort());
    expect(byStep.size).toBe(steps.length);
    expect(chapters.every((each) => each.entries.length > 0)).toBe(true);
    expect(chapters.flatMap((each) => each.number ?? [])).toEqual(chapters.filter((each) => each.kind === "story").map((_, i) => i + 1));
  });
});
