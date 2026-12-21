/**
 * Orders the rails that share a channel (a gap between two parts, or a
 * gutter between two rows) into parallel lanes with few crossings.
 */

export interface Tap {
  readonly lo: number;
  readonly hi: number;
  readonly side: -1 | 1;
}

export interface Net {
  readonly id: string;
  readonly taps: readonly Tap[];
}

export interface Lanes {
  readonly laneOf: ReadonlyMap<string, number>;
  readonly count: number;
}

const OVERDRAWN = 100;
const CLEARANCE = 24;

const spanOf = (net: Net) => ({
  lo: Math.min(...net.taps.map((t) => t.lo)),
  hi: Math.max(...net.taps.map((t) => t.hi)),
});

function touching(a: Net, b: Net): boolean {
  const [p, q] = [spanOf(a), spanOf(b)];
  return p.lo < q.hi + CLEARANCE && q.lo < p.hi + CLEARANCE;
}

const middle = (tap: Tap) => (tap.lo + tap.hi) / 2;

function crossingsOf(taps: readonly Tap[], net: Net): number {
  const { lo, hi } = spanOf(net);
  return taps.filter((t) => lo < middle(t) && middle(t) < hi).length;
}

function costOf(a: Net, b: Net): number {
  const passingB = a.taps.filter((t) => t.side === 1);
  const passingA = b.taps.filter((t) => t.side === -1);

  const overdrawn = passingB.filter((t) =>
    passingA.some((u) => Math.abs(middle(t) - middle(u)) < 1)
  ).length;

  return (
    overdrawn * OVERDRAWN + crossingsOf(passingB, b) + crossingsOf(passingA, a)
  );
}

function insertedAtBest(order: readonly Net[], net: Net): Net[] {
  let cost = order.reduce((sum, other) => sum + costOf(net, other), 0);
  let best = { at: 0, cost };

  order.forEach((other, i) => {
    cost += costOf(other, net) - costOf(net, other);
    if (cost < best.cost) best = { at: i + 1, cost };
  });

  return [...order.slice(0, best.at), net, ...order.slice(best.at)];
}

function ordered(nets: readonly Net[]): Net[] {
  let order: Net[] = [];
  for (const net of nets) order = insertedAtBest(order, net);

  for (const net of nets)
    order = insertedAtBest(
      order.filter((other) => other !== net),
      net
    );

  return order;
}

export function lanesFor(nets: readonly Net[]): Lanes {
  const placed: { net: Net; lane: number }[] = [];

  for (const net of ordered(nets)) {
    const beside = placed.filter((p) => touching(p.net, net));
    placed.push({ net, lane: Math.max(-1, ...beside.map((p) => p.lane)) + 1 });
  }

  return {
    laneOf: new Map(placed.map((p) => [p.net.id, p.lane])),
    count: Math.max(-1, ...placed.map((p) => p.lane)) + 1,
  };
}
