import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { drawDesk, placedPanes } from "../test/paneDesk";
import { intersection, paneInDirection, visibleBox, type Box, type Direction, type PlacedPane } from "./paneGeometry";

const DIRECTIONS = ["left", "right", "up", "down"] as const;
const PIXEL = 1;

const isBeyond: Record<Direction, (from: Box, to: Box) => boolean> = {
  left: (from, to) => to.right <= from.left + 2 * PIXEL,
  right: (from, to) => to.left >= from.right - 2 * PIXEL,
  up: (from, to) => to.bottom <= from.top + 2 * PIXEL,
  down: (from, to) => to.top >= from.bottom - 2 * PIXEL,
};

function drawBox(tc: hegel.TestCase): Box {
  const left = tc.draw(gs.integers({ minValue: 0, maxValue: 900 }));
  const top = tc.draw(gs.integers({ minValue: 0, maxValue: 900 }));

  return {
    left,
    top,
    right: left + tc.draw(gs.integers({ minValue: 24, maxValue: 500 })),
    bottom: top + tc.draw(gs.integers({ minValue: 24, maxValue: 500 })),
  };
}

function reachableFrom(start: PlacedPane, panes: readonly PlacedPane[], recent: readonly string[]): Set<string> {
  const reached = new Set([start.id]);
  const queue = [start];

  for (let pane = queue.pop(); pane; pane = queue.pop()) {
    const { id: from, box } = pane;
    const others = panes.filter(({ id }) => id !== from);

    for (const direction of DIRECTIONS) {
      const next = others.find(({ id }) => id === paneInDirection(others, box, direction, recent));
      if (next && !reached.has(next.id)) {
        reached.add(next.id);
        queue.push(next);
      }
    }
  }

  return reached;
}

test("a move lands on a pane lying in that direction, or stays when none does", () => {
  hegel.test(
    (tc) => {
      const from = drawBox(tc);
      const panes = Array.from({ length: tc.draw(gs.integers({ minValue: 0, maxValue: 6 })) }, (_, index) => ({
        id: String(index),
        box: drawBox(tc),
      }));
      const direction = tc.draw(gs.sampledFrom(DIRECTIONS));
      const ahead = panes.filter(({ box }) => isBeyond[direction](from, box)).map(({ id }) => id);

      const target = paneInDirection(panes, from, direction);

      if (ahead.length === 0) expect(target).toBeNull();
      else expect(ahead).toContain(target);
    },
    { testCases: 500 }
  );
});

test("every visible pane can be reached from every other in the layouts the app produces", () => {
  hegel.test(
    (tc) => {
      const panes = placedPanes(drawDesk(tc));
      const recent = panes.map(({ id }) => id).filter(() => tc.draw(gs.booleans()));

      for (const start of panes) {
        expect([...reachableFrom(start, panes, recent)].sort()).toEqual(panes.map(({ id }) => id).sort());
      }
    },
    { testCases: 2000 }
  );
});

test("the visible part of a pane lies inside it and under none of its covers", () => {
  hegel.test(
    (tc) => {
      const whole = drawBox(tc);
      const covers = Array.from({ length: tc.draw(gs.integers({ minValue: 0, maxValue: 4 })) }, () => drawBox(tc));

      const shown = visibleBox(whole, covers);

      if (!shown) return;
      expect(intersection(shown, whole)).toEqual(shown);
      for (const cover of covers) expect(intersection(shown, cover)).toBeNull();
    },
    { testCases: 500 }
  );
});
