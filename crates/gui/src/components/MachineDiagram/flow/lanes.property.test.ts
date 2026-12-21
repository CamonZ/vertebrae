import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { test } from "vitest";
import { nth } from "./fields";
import { lanesFor, type Lanes, type Net, type Tap } from "./lanes";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

const tap = gs.composite((tc): Tap => {
  const at = tc.draw(gs.integers({ minValue: 0, maxValue: 60 })) * 20;
  return { lo: at, hi: at, side: tc.draw(gs.sampledFrom([-1, 1] as const)) };
});

const nets = (maxSize: number) =>
  gs.composite((tc): Net[] => {
    const taps = tc.draw(
      gs.arrays(gs.arrays(tap, { minSize: 2, maxSize: 4 }), {
        minSize: 1,
        maxSize,
      })
    );
    return taps.map((drawn, i) => ({ id: `net${String(i)}`, taps: drawn }));
  });

const reach = (net: Net) => ({
  lo: Math.min(...net.taps.map((t) => t.lo)),
  hi: Math.max(...net.taps.map((t) => t.hi)),
});

const overlap = (a: Net, b: Net) =>
  reach(a).lo < reach(b).hi && reach(b).lo < reach(a).hi;

const laneOf = (lanes: Lanes, net: Net) => lanes.laneOf.get(net.id) ?? -1;

function drawnCrossings(order: readonly Net[]): number {
  return order
    .flatMap((net, lane) =>
      net.taps.map(
        ({ lo, side }) =>
          order.filter((other, otherLane) => {
            const { lo: from, hi: to } = reach(other);
            const passed = side === 1 ? otherLane > lane : otherLane < lane;
            return passed && from < lo && lo < to;
          }).length
      )
    )
    .reduce((sum, count) => sum + count, 0);
}

function overdrawn(order: readonly Net[]): number {
  const [low, high] = [nth(order, 0), nth(order, 1)];

  return low.taps.filter(
    (t) => t.side === 1 && high.taps.some((u) => u.side === -1 && u.lo === t.lo)
  ).length;
}

test("every net has a lane and nets that run beside each other never share one", () => {
  hegel.test((tc) => {
    const drawn = tc.draw(nets(10));
    const lanes = lanesFor(drawn);

    for (const [i, net] of drawn.entries()) {
      const lane = laneOf(lanes, net);
      check(lane >= 0 && lane < lanes.count, `${net.id} has no lane`);

      for (const other of drawn.slice(i + 1))
        check(
          !overlap(net, other) || lane !== laneOf(lanes, other),
          `${net.id} is drawn over ${other.id}`
        );
    }
  });
});

test("two nets cross as little as either order allows", () => {
  hegel.test((tc) => {
    const drawn = tc.draw(nets(2));
    if (drawn.length < 2 || !overlap(nth(drawn, 0), nth(drawn, 1))) return;

    const lanes = lanesFor(drawn);
    const chosen = [...drawn].sort(
      (a, b) => laneOf(lanes, a) - laneOf(lanes, b)
    );
    const orders = [drawn, [...drawn].reverse()];

    const fewestOverdrawn = Math.min(...orders.map(overdrawn));
    const fewestCrossings = Math.min(
      ...orders
        .filter((order) => overdrawn(order) === fewestOverdrawn)
        .map(drawnCrossings)
    );

    check(
      overdrawn(chosen) === fewestOverdrawn,
      "a rail is drawn over another without need"
    );
    check(
      drawnCrossings(chosen) === fewestCrossings,
      "the other order crosses less"
    );
  });
});
