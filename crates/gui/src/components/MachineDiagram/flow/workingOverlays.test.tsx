/**
 * Live-work overlays: time is open-ended, so nothing accumulates toward an
 * end; quiet is said in dim text; the crowd status counts by state.
 */
import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { BBox } from "../ChangeMark";
import { executeStepMachine } from "../parts/executeStep";
import { inferenceStepMachine } from "../parts/inferenceStep";
import {
  QUIET_AFTER,
  conveyor,
  crowdStatusRuns,
  formatElapsed,
  magazine,
  quietFor,
  seismograph,
  type WorkingState,
} from "./workingOverlays";

const bb: BBox = [200, 105, 240, 190];
const outline = "M218 105H422V295H218Z";
const scene = { bb, outline, clock: 1.5 };

const state = (
  elapsed: number,
  activity: number[] = [],
  reduced = false
): WorkingState => ({ elapsed, activity, reduced });

// Frame clips take React ids, which differ per render.
const markup = (node: React.ReactNode) =>
  render(<svg>{node}</svg>).container.innerHTML.replace(/_r_[0-9a-z]+_/g, "id");

describe("elapsed time", () => {
  it("is written out with no end", () => {
    expect(formatElapsed(40)).toBe("40s");
    expect(formatElapsed(735)).toBe("12m");
    expect(formatElapsed(7990)).toBe("2h 13m");
    expect(formatElapsed(2 * 86400 + 3 * 3600)).toBe("2d 03h");
  });

  it("reads quiet only after the threshold, from the last activity", () => {
    expect(quietFor(state(600, [600 - QUIET_AFTER + 1]))).toBe(0);
    expect(quietFor(state(735, [480]))).toBe(255);
    expect(quietFor(state(QUIET_AFTER + 5))).toBe(QUIET_AFTER + 5);
  });

  it("the seismograph scrolls activity and draws the same an hour later", () => {
    expect(markup(seismograph(scene, state(600, [590])))).not.toBe(
      markup(seismograph(scene, state(600, [500])))
    );
    expect(markup(seismograph(scene, state(600)))).toBe(
      markup(seismograph(scene, state(4200)))
    );
  });
});

describe("many tasks on one step", () => {
  const crowd = {
    tasks: [state(735, [480]), state(300, [290]), state(20, [10])],
    queued: 7,
    failed: 1,
  };

  it("counts by state and names the oldest stay", () => {
    const runs = crowdStatusRuns(crowd);
    expect(runs.map((r) => r[0]).join("")).toBe(
      "3 working · 7 queued · 1 failed · oldest 12m"
    );
    expect(runs.map((r) => r[2])).toEqual(["ink", "amber", "red", "dim"]);
  });

  it("draws queued in amber and failed in red", () => {
    for (const w of [seismograph, conveyor]) {
      const html = markup(magazine(scene, crowd, w));
      expect(html).toContain("var(--md-amber)");
      expect(html).toContain("var(--md-red)");
    }
  });

  it("an arriving task rides into the magazine; the count changes when it lands", () => {
    const at = (arrivedAgo: number) => ({ ...crowd, queued: 2, arrivedAgo });
    const count = (c: ReturnType<typeof at>) =>
      crowdStatusRuns(c)
        .map((r) => r[0])
        .join("");
    expect(count(at(0.2))).toContain("1 queued");
    expect(count(at(0.8))).toContain("2 queued");
    // Riding: one hollow amber card on the rail and one slat; landed: two slats.
    const slats = (html: string) =>
      (html.match(/height="5"[^>]*fill="var\(--md-amber\)"/g) ?? []).length;
    expect(slats(markup(magazine(scene, at(0.2), seismograph)))).toBe(1);
    expect(slats(markup(magazine(scene, at(3), seismograph)))).toBe(2);
    expect(markup(magazine(scene, at(0.2), seismograph))).not.toBe(
      markup(magazine(scene, at(0.4), seismograph))
    );
  });

  it("draws no queue or reject bin when there is none", () => {
    const html = markup(
      magazine(scene, { tasks: [state(60)], queued: 0, failed: 0 }, conveyor)
    );
    expect(html).not.toContain("var(--md-red)");
    expect(html).not.toContain('height="72"');
  });
});

describe("the inference step's own mechanism at work", () => {
  const draw = inferenceStepMachine.draw;
  const at = (t: number, still = false, pulse = 0) => ({
    cl: [-10, 1e9] as const,
    lights: [0, 0, 0, 0, 0, 0],
    work: { t, pulse, still },
  });

  it("loops while the agent is active", () => {
    expect(markup(draw(0.4, at(0.4)))).not.toBe(markup(draw(1.1, at(1.1))));
  });

  it("holds still once quiet", () => {
    expect(markup(draw(0.4, at(0.4, true)))).toBe(
      markup(draw(1.1, at(1.1, true)))
    );
  });

  it("flashes on activity", () => {
    expect(markup(draw(0.4, at(0.4, true, 1)))).not.toBe(
      markup(draw(0.4, at(0.4, true)))
    );
  });
});

describe("steps with no activity stream at work", () => {
  it("the conveyor feeds on the shared clock and holds under reduced motion", () => {
    const at = (clock: number, elapsed: number, reduced = false) =>
      markup(conveyor({ ...scene, clock }, state(elapsed, [], reduced)));
    expect(at(0.4, 600)).not.toBe(at(1.1, 600));
    expect(at(0.4, 600, true)).toBe(at(1.1, 600, true));
    // Nothing fills: an hour later it draws the same.
    expect(at(0.4, 600)).toBe(at(0.4, 4200));
  });

  it("the execute step loops at work and holds still", () => {
    const draw = executeStepMachine.draw;
    const at = (t: number, still = false) => ({
      st: 1e9,
      crash: null,
      work: { t, pulse: 0, still },
    });
    expect(markup(draw(0.4, at(0.4)))).not.toBe(markup(draw(1.1, at(1.1))));
    expect(markup(draw(0.4, at(0.4, true)))).toBe(
      markup(draw(1.1, at(1.1, true)))
    );
  });
});
