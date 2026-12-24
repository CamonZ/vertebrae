/**
 * Layout for flows made of regions (the Atlas machine graph: one region per
 * workflow, with handoffs between them).
 *
 * Every region is a snake: its parts fill a row left to right up to a fixed
 * width and continue on the row below right to left, so any factory reads
 * from top to bottom. A region taller than a page continues in a column to
 * its right. Regions stack in spec order down a page, and on to the next
 * page to the right. A part outside every region (an entry marker, a stub)
 * stays at the left edge beside the region it is listed next to.
 */
import type {
  CompiledFlow,
  DiagramRail,
  DiagramTimeline,
  LevelLayout,
  RailRoute,
} from "./compile";
import { crossingJumps } from "./crossings";
import {
  CROSS_LABEL_SIZE,
  RAIL_LABEL_SIZE,
  textWidth,
  type Box,
} from "./extent";
import { mustGet, nth } from "./fields";
import { LABEL_PAD_X, labelHeight } from "./labelPlacement";
import {
  LAYER_GAP,
  cachedLevel,
  layoutFlow,
  levelKey,
  type FlowLayout,
  type FlowLayoutOptions,
} from "./layout";
import { Measures } from "./snakeMeasures";
import { snakeColumns, type RowDirection, type SnakeItem } from "./snake";
import { LANE_CLEAR, LANE_PITCH, MARKER_GAP, WORKFLOW_GAP } from "./snakeGeometry";
import { placedRailLabels, type RailLabel } from "./snakeLabels";
import { pagedBlocks, type Section, type SnakeBlock } from "./snakePages";
import { routeSnake, type SnakeRail } from "./snakeRoutes";

/** Bump when the composition below changes its output. */
const COMPOSITE_VERSION = 11;

export const MAX_ROW_WIDTH = 1250;

export const MAX_PAGE_HEIGHT = 3000;

const LABEL_CLEAR = 10;

export async function layoutFlowComposite(
  flow: CompiledFlow,
  options: FlowLayoutOptions & { onDraft?: (draft: FlowLayout) => void } = {}
): Promise<FlowLayout> {
  const { arrangements } = flow;
  const first = nth(arrangements, 0);
  // A flat Atlas level (stations, no regions) packs its unconnected pieces.
  if (!composable(first)) return layoutFlow(flow, { ...options, pack: true });

  const compose = () => Promise.resolve(layoutSnakes(arrangements, options.onDraft));
  const level =
    options.cache === false
      ? await compose()
      : await cachedLevel(
          `composite:${String(COMPOSITE_VERSION)}:${levelKey(arrangements)}`,
          compose
        );

  const drills: Record<string, FlowLayout> = {};
  for (const p of first.parts)
    if (p.drill?.kind === "inline")
      drills[p.id] = await layoutFlow(p.drill.flow, options);
  return Object.keys(drills).length ? { ...level, drills } : level;
}

function composable(d: DiagramTimeline): boolean {
  if (d.regions.length === 0) return false;
  if (d.parts.some((p) => p.positioned === "given")) return false;

  const members = d.regions.flatMap((g) => g.parts);
  return new Set(members).size === members.length;
}

function gapAfter(
  id: string,
  next: string | undefined,
  rails: readonly DiagramRail[],
  measures: Measures
): number {
  const leaving = rails.filter((r) => r.from.part === id);
  const ports = new Set(leaving.map((r) => r.from.port));

  const labels = leaving
    .filter((r) => r.to.part === next)
    .map((r) => textWidth(measures.labelOf(r.id) ?? "", RAIL_LABEL_SIZE));
  const label = Math.max(0, ...labels);

  const lanes = 2 * LANE_CLEAR + LANE_PITCH * ports.size;
  const beside = label > 0 ? label + LABEL_PAD_X + LABEL_CLEAR : 0;
  return Math.max(
    LAYER_GAP,
    lanes + beside,
    measures.overhang(id) + LANE_CLEAR
  );
}

const mostRowsIn = ({ columns }: Section) =>
  Math.max(...columns.map((snake) => snake.rows.length));

function regionSection(
  region: DiagramTimeline["regions"][number],
  rails: readonly DiagramRail[],
  measures: Measures,
  follows: boolean
): Section {
  const items = region.parts.map(
    (id, i): SnakeItem => ({
      id,
      width: measures.width(id),
      gap: gapAfter(id, region.parts[i + 1], rails, measures),
      tail: measures.overhang(id),
      attached: measures.part(id).scale < 1,
    })
  );

  const holding = (maxRows: number): Section => {
    const columns = snakeColumns(items, MAX_ROW_WIDTH, maxRows);
    const section = {
      id: region.id,
      columns,
      height: 0,
      region: true,
      follows,
    };

    const alone = drawSnakes(pagedBlocks([section], Infinity), rails, measures);
    const { y0, y1 } = mustGet(alone.routed.regions, region.id);
    return { ...section, height: y1 - y0 };
  };

  let section = holding(items.length);
  let rows = mostRowsIn(section);

  while (section.height > MAX_PAGE_HEIGHT && rows > 1) {
    const fitting = Math.floor((rows * MAX_PAGE_HEIGHT) / section.height);
    rows = Math.max(1, fitting);
    section = holding(rows);
  }

  return section;
}

function markerSection(
  id: string,
  direction: RowDirection,
  measures: Measures,
  follows: boolean
): Section {
  const { x0, y0, x1, y1 } = measures.extent(id, direction);
  const width = x1 - x0;
  const row = { direction, slots: [{ id, x0: 0, x1: width }] };

  return {
    id,
    columns: [{ rows: [row], width }],
    height: y1 - y0,
    region: false,
    follows,
  };
}

function sectionsOf(d: DiagramTimeline, measures: Measures): Section[] {
  const regionOf = new Map(
    d.regions.flatMap((g) => g.parts.map((id) => [id, g] as const))
  );
  const sources = new Set(d.rails.map((r) => r.from.part));

  const sections: Section[] = [];
  const placed = new Set<string>();
  let leading = false;

  for (const { id } of d.parts) {
    const region = regionOf.get(id);
    const section = region?.id ?? id;
    if (placed.has(section)) continue;
    placed.add(section);

    if (region) {
      sections.push(regionSection(region, d.rails, measures, leading));
      leading = false;
      continue;
    }

    const leads = sources.has(id);
    const direction = leads ? "left" : "right";
    sections.push(markerSection(id, direction, measures, leading || !leads));
    leading = leads;
  }

  return sections.map((section) => ({
    ...section,
    gapBefore: section.follows ? MARKER_GAP : WORKFLOW_GAP,
  }));
}

function seatingOf(blocks: readonly SnakeBlock[]) {
  const directions = new Map<string, RowDirection>();
  const sectionOf = new Map<string, string>();

  for (const { section, snake } of blocks)
    for (const { direction, slots } of snake.rows)
      for (const slot of slots) {
        directions.set(slot.id, direction);
        sectionOf.set(slot.id, section.id);
      }

  return { directions, sectionOf };
}

function labelsOf(
  rails: readonly DiagramRail[],
  sectionOf: ReadonlyMap<string, string>,
  measures: Measures
): RailLabel[] {
  return rails.flatMap(({ id, from, to }): RailLabel[] => {
    const text = measures.labelOf(id);
    if (!text) return [];

    const source = mustGet(sectionOf, from.part);
    const crosses = mustGet(sectionOf, to.part) !== source;
    const size = crosses ? CROSS_LABEL_SIZE : RAIL_LABEL_SIZE;
    return [{ id, text, size, source, crosses }];
  });
}

function drawSnakes(
  blocks: readonly SnakeBlock[],
  rails: readonly DiagramRail[],
  measures: Measures
) {
  const { directions, sectionOf } = seatingOf(blocks);
  const seated = rails.filter(
    ({ from, to }) => directions.has(from.part) && directions.has(to.part)
  );

  const labels = labelsOf(seated, sectionOf, measures);
  const labelRoom = new Map(
    labels.map(({ id, size }) => [id, labelHeight(size) + LABEL_CLEAR])
  );
  const portAt = (end: DiagramRail["from"]) =>
    measures.portAt(end, mustGet(directions, end.part));

  const routed = routeSnake({
    blocks,
    parts: new Map(
      [...directions].map(([id, direction]) => [
        id,
        measures.snakePart(id, direction),
      ])
    ),
    rails: seated.map(
      ({ id, from, to }): SnakeRail => ({
        id,
        from,
        to,
        leaves: portAt(from),
        arrives: portAt(to),
        labelRoom: labelRoom.get(id) ?? 0,
      })
    ),
  });

  return { directions, labels, routed };
}

function layoutSnakes(
  arrangements: readonly DiagramTimeline[],
  onDraft?: (draft: FlowLayout) => void
): LevelLayout {
  const first = nth(arrangements, 0);
  const measures = new Measures(arrangements);
  const blocks = pagedBlocks(sectionsOf(first, measures), MAX_PAGE_HEIGHT);
  const { directions, labels, routed } = drawSnakes(
    blocks,
    first.rails,
    measures
  );

  const placement = {
    positions: Object.fromEntries(routed.positions),
    directions: Object.fromEntries(directions),
    regions: Object.fromEntries(routed.regions),
  };

  onDraft?.({
    ...placement,
    routes: Object.fromEntries([...routed.points].map(([id, points]) => [id, { points }])),
  });

  const extents = [...directions].map(([id, direction]): Box => {
    const { x, y } = mustGet(routed.positions, id);
    const { x0, y0, x1, y1 } = measures.extent(id, direction);
    return { x0: x0 + x, y0: y0 + y, x1: x1 + x, y1: y1 + y };
  });
  const labelAt = placedRailLabels(labels, routed, extents, MAX_ROW_WIDTH);

  const drawn = first.rails.map((r) => mustGet(routed.points, r.id));
  const jumps = crossingJumps(drawn);
  const routes = first.rails.map(({ id }, i): [string, RailRoute] => {
    const at = labelAt.get(id);
    const hops = nth(jumps, i);

    return [
      id,
      {
        points: nth(drawn, i),
        ...(at ? { labelAt: at } : {}),
        ...(hops.length > 0 ? { jumps: hops } : {}),
      },
    ];
  });

  return { ...placement, routes: Object.fromEntries(routes) };
}
