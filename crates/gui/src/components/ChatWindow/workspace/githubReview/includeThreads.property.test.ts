import { required } from "../../../../test/required";
/**
 * The selection box's Include thread chips (154704b4), checked against a
 * line-by-line oracle on generated PR threads: a thread is offered when it
 * shares a line with the selection on the same file and side, preset on
 * when it covers exactly those lines, and each toggle flips only its own
 * chip. Selections outside the worktree's Changes are offered nothing.
 */
import { expect, it } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { anchored, at, reviewThread } from "./fixture";
import { buildReviewModel } from "./model";
import { includableThreads, includedThreads } from "./includeThreads";

const lines = (start: number, end: number) =>
  Array.from({ length: end - start + 1 }, (_, i) => start + i);

it("offers the threads sharing a selected line, presets exact ones, and flips only toggled chips", () =>
  { hegel.test(
    (tc) => {
      const count = tc.draw(gs.integers({ minValue: 0, maxValue: 5 }));
      const drawn = Array.from({ length: count }, (_, i) => {
        const start = tc.draw(gs.integers({ minValue: 1, maxValue: 8 }));
        const end = start + tc.draw(gs.integers({ minValue: 0, maxValue: 3 }));
        return {
          id: `PRRT_${String(i)}`,
          path: tc.draw(gs.sampledFrom(["a.rs", "b.rs"])),
          side: tc.draw(gs.sampledFrom(["LEFT", "RIGHT"] as const)),
          start,
          end,
        };
      });
      const model = buildReviewModel(
        7,
        drawn.map(({ id, path, side }) => reviewThread(id, { path, side })),
        drawn.map(({ id, start, end }) => at(id, anchored(end, end, start))),
        false
      );
      const start = tc.draw(gs.integers({ minValue: 1, maxValue: 10 }));
      const anchor = {
        path: tc.draw(gs.sampledFrom(["a.rs", "b.rs"])),
        side: tc.draw(gs.sampledFrom(["old", "new"] as const)),
        startLine: start,
        endLine: start + tc.draw(gs.integers({ minValue: 0, maxValue: 3 })),
        home: { kind: "worktree" },
      };
      const offered = includableThreads(model, anchor);

      const selected = new Set(lines(anchor.startLine, anchor.endLine));
      const expected = drawn.filter(
        ({ path, side, start, end }) =>
          path === anchor.path &&
          (side === "LEFT") === (anchor.side === "old") &&
          lines(start, end).some((line) => selected.has(line))
      );
      expect(offered.map(({ placed }) => placed.thread.id)).toEqual(
        expected.map(({ id }) => id)
      );
      for (const [i, { start, end }] of expected.entries())
        expect(required(offered[i]).exact).toBe(
          start === anchor.startLine && end === anchor.endLine
        );

      const toggled = new Set(
        expected.filter(() => tc.draw(gs.booleans())).map(({ id }) => id)
      );
      expect(includedThreads(offered, toggled)).toEqual(
        offered
          .filter(({ placed, exact }) =>
            toggled.has(placed.thread.id) ? !exact : exact
          )
          .map(({ placed }) => placed.thread.id)
      );
      expect(includedThreads(offered, new Set())).toEqual(
        offered
          .filter(({ exact }) => exact)
          .map(({ placed }) => placed.thread.id)
      );

      // Outside the worktree's Changes, nothing is offered.
      expect(
        includableThreads(model, { ...anchor, home: { kind: "tool_call" } })
      ).toEqual([]);
      expect(
        includableThreads(model, { ...anchor, fullFile: { checkout: "/w" } })
      ).toEqual([]);
      expect(includableThreads(null, anchor)).toEqual([]);
    },
    { testCases: 200 }
  ); });
