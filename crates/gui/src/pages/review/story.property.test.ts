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
      explanation: "", model: null, written_at: "",
      placement: { chapters: [chapter(), chapter()], left_out: some(), new: some(), gone: 0 },
    };

    const { order, chapters, byStep } = toldStory(story, chunks, steps);

    expect(order.steps.map((step) => step.id).sort()).toEqual(steps.map((step) => step.id).sort());
    expect(byStep.size).toBe(steps.length);
    expect(chapters.every((each) => each.entries.length > 0)).toBe(true);
    expect(chapters.flatMap((each) => each.number ?? [])).toEqual(chapters.filter((each) => each.kind === "story").map((_, i) => i + 1));
  });
});
