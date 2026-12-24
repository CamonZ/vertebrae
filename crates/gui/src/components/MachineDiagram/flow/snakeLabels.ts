import type { Point } from "../route";
import { REGION_NAME, textWidth, type Box } from "./extent";
import { mustGet, nth } from "./fields";
import { labelBox, labelOnRoute, segmentBox, segments } from "./labelPlacement";
import type { SnakeRoutes } from "./snakeRoutes";

export interface RailLabel {
  readonly id: string;
  readonly text: string;
  readonly size: number;
  readonly source: string;
  readonly crosses: boolean;
}

const CAPTION = 18;

const NEAR_START = 700;

function startOf(route: readonly Point[], length: number): Point[] {
  const kept: Point[] = [nth(route, 0)];
  let left = length;

  for (const [a, b] of segments(route)) {
    const run = Math.abs(b[0] - a[0]) + Math.abs(b[1] - a[1]);
    const share = Math.min(1, left / run);
    kept.push([a[0] + (b[0] - a[0]) * share, a[1] + (b[1] - a[1]) * share]);

    left -= run;
    if (left <= 0) break;
  }

  return kept;
}

const outside = ({ x0, x1 }: Pick<Box, "x0" | "x1">): Box[] => [
  { x0: -Infinity, x1: x0, y0: -Infinity, y1: Infinity },
  { x0: x1, x1: Infinity, y0: -Infinity, y1: Infinity },
];

export function placedRailLabels(
  labels: readonly RailLabel[],
  { points, regions }: SnakeRoutes,
  extents: readonly Box[],
  pageWidth: number
): Map<string, Point> {
  const longestFirst = [...labels].sort(
    (a, b) => textWidth(b.text, b.size) - textWidth(a.text, a.size)
  );
  const frames = [...regions.values()];
  const names = frames.map((f) => ({ ...f, y1: f.y0 + REGION_NAME }));
  const left = Math.min(...frames.map((f) => f.x0));
  const page = {
    x0: left,
    x1: Math.max(left + pageWidth, ...frames.map((f) => f.x1)),
  };

  const placed = new Map<string, Point>();
  const taken: Box[] = [
    // The canvas can grow downwards, but its top edge is fixed at zero.
    { x0: -Infinity, x1: Infinity, y0: -Infinity, y1: 0 },
    ...extents.map((e) => ({ ...e, y1: e.y1 + CAPTION })),
    ...names,
  ];

  for (const { id, text, size, source, crosses } of longestFirst) {
    const others = [...points].flatMap(([rail, route]) =>
      rail === id ? [] : segments(route).map(segmentBox)
    );
    const bounds = crosses ? page : mustGet(regions, source);
    const foreign = [...regions].flatMap(([region, frame]) =>
      region === source ? [] : [frame]
    );
    const solid = [...taken, ...outside(bounds), ...foreign];
    const clear = [...solid, ...others];

    const start = startOf(mustGet(points, id), NEAR_START);
    const at =
      labelOnRoute(start, text, clear, size, 0) ??
      labelOnRoute(start, text, solid, size) ??
      labelOnRoute(mustGet(points, id), text, clear, size, Infinity);
    if (!at) continue;

    placed.set(id, at);
    taken.push(labelBox(at, text, size));
  }

  return placed;
}
