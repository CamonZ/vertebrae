/**
 * Where the channels of a snake are drawn. `columnsOf` places uprights
 * across the page and `rowsOf` stacks rows and gutters down it; both size a
 * channel by the lanes it carries.
 */
import { REGION_HEAD, REGION_PAD, type Box } from "./extent";
import { mustGet, nth } from "./fields";
import { DIAGRAM_PAD } from "./layout";
import type { Lanes } from "./lanes";
import {
  HEADER,
  TAIL_ROOM,
  channelKey,
  type Level,
  type Row,
  type Side,
  type Upright,
} from "./snakeChannels";
import type { Section, SnakeBlock } from "./snakePages";

export interface SnakePart {
  readonly extent: Box;
  readonly axis: number;
}

export type LanesByChannel = ReadonlyMap<string, Lanes>;

export interface Span {
  readonly lo: number;
  readonly hi: number;
}

export const LANE_PITCH = 20;
export const LANE_CLEAR = 20;
const MARGIN_CLEAR = 12;
export const MARGIN_SPREAD = 160;

const ROW_GAP = 80;
export const WORKFLOW_GAP = 48;
export const MARKER_GAP = 24;
const PAGE_GAP = 80;

const countIn = (lanes: LanesByChannel, channel: Upright | Level) =>
  lanes.get(channelKey(channel))?.count ?? 0;

const pitchWithin = (room: number, count: number) =>
  count > 1 ? Math.min(LANE_PITCH, room / (count - 1)) : 0;

export interface Columns {
  readonly blockX: (block: SnakeBlock) => number;
  readonly frameX: (section: Section) => Span;
  readonly laneX: (channel: Upright, lane: number) => number;
}

function gapSpan(row: Row, after: number): Span {
  const [a, b] = [nth(row.slots, after), nth(row.slots, after + 1)];
  return { lo: Math.min(a.x1, b.x1), hi: Math.max(a.x0, b.x0) };
}

export function columnsOf(
  blocks: readonly SnakeBlock[],
  lanes: LanesByChannel
): Columns {
  const spreadOf = (channel: Upright) => {
    const count = countIn(lanes, channel);
    return pitchWithin(MARGIN_SPREAD, count) * Math.max(0, count - 1);
  };
  const marginOf = (block: SnakeBlock, side: Side) => {
    const channel: Upright = { kind: "margin", block, side };
    return countIn(lanes, channel) > 0 ? MARGIN_CLEAR + spreadOf(channel) : 0;
  };

  const edges: number[] = [];
  const blockX = (block: SnakeBlock) => {
    const edge = nth(edges, block.column);
    return block.section.region
      ? edge + REGION_PAD + marginOf(block, "left")
      : edge;
  };
  const rightOfBlock = (block: SnakeBlock) =>
    blockX(block) +
    block.snake.width +
    marginOf(block, "right") +
    (block.section.region ? REGION_PAD : 0);

  const columnCount = 1 + Math.max(...blocks.map((block) => block.column));
  let reached = DIAGRAM_PAD - LANE_CLEAR;

  for (let column = 0; column < columnCount; column++) {
    const inColumn = blocks.filter((block) => block.column === column);
    const apart = column > 0 && inColumn.some((block) => block.opensPage);
    const spine = spreadOf({ kind: "spine", column });

    edges.push(reached + (apart ? PAGE_GAP : 0) + spine + 2 * LANE_CLEAR);
    reached = Math.max(...inColumn.map(rightOfBlock));
  }

  const frameX = (section: Section): Span => {
    const own = blocks.filter((block) => block.section === section);
    return {
      lo: nth(edges, nth(own, 0).column),
      hi: Math.max(...own.map(rightOfBlock)),
    };
  };

  const laneX = (channel: Upright, lane: number): number => {
    const count = countIn(lanes, channel);
    const rightOf = (edge: number, clear: number, room: number) =>
      edge + clear + lane * pitchWithin(room, count);
    const leftOf = (edge: number, clear: number, room: number) =>
      edge - clear - (count - 1 - lane) * pitchWithin(room, count);

    switch (channel.kind) {
      case "gap": {
        const { lo, hi } = gapSpan(channel.row, channel.after);
        const pitch = pitchWithin(hi - lo - 2 * LANE_CLEAR, count);
        const fromCentre = (lane - (count - 1) / 2) * pitch;
        return blockX(channel.row.block) + (lo + hi) / 2 + fromCentre;
      }

      case "tail": {
        const { block, direction, slots } = channel.row;
        const end = nth(slots, slots.length - 1);
        const x = blockX(block);
        const room = TAIL_ROOM - 2 * MARGIN_CLEAR;
        return direction === "right"
          ? rightOf(x + end.x1, MARGIN_CLEAR, room)
          : leftOf(x + end.x0, MARGIN_CLEAR, room);
      }

      case "margin": {
        const x = blockX(channel.block);
        return channel.side === "right"
          ? rightOf(x + channel.block.snake.width, MARGIN_CLEAR, MARGIN_SPREAD)
          : leftOf(x, MARGIN_CLEAR, MARGIN_SPREAD);
      }

      case "spine":
        return leftOf(nth(edges, channel.column), LANE_CLEAR, MARGIN_SPREAD);
    }
  };

  return { blockX, frameX, laneX };
}

export interface Stack {
  readonly axisY: ReadonlyMap<number, number>;
  readonly laneY: (channel: Level, lane: number) => number;
  readonly spanY: (channel: Level) => Span;
  readonly regionY: ReadonlyMap<string, Span>;
}

export interface LabelRoom {
  readonly above: ReadonlyMap<string, ReadonlyMap<number, number>>;
  readonly beside: ReadonlyMap<number, number>;
}

interface Gutter {
  readonly height: number;
  readonly lanes: readonly number[];
}

function gutterOf(
  count: number,
  above: ReadonlyMap<number, number>,
  least: number
): Gutter {
  if (count === 0) return { height: least, lanes: [] };

  const lanes: number[] = [];
  let y = LANE_CLEAR;
  for (let lane = 0; lane < count; lane++) {
    y += (above.get(lane) ?? 0) + (lane > 0 ? LANE_PITCH : 0);
    lanes.push(y);
  }

  const height = Math.max(least, y + LANE_CLEAR);
  const spare = height - (y + LANE_CLEAR);
  return { height, lanes: lanes.map((lane) => lane + spare / 2) };
}

export function stackOf(
  rows: readonly Row[],
  parts: ReadonlyMap<string, SnakePart>,
  lanes: LanesByChannel,
  labels: LabelRoom
): Stack {
  const measured = (channel: Level): Gutter => {
    const betweenRows = channel.kind === "under" && !channel.row.last;
    const beside = betweenRows
      ? (labels.beside.get(channel.row.index) ?? 0)
      : 0;

    return gutterOf(
      countIn(lanes, channel),
      labels.above.get(channelKey(channel)) ?? new Map(),
      betweenRows ? Math.max(ROW_GAP, beside + 2 * LANE_CLEAR) : 0
    );
  };

  const widestRowGap = Math.max(
    0,
    ...rows
      .filter((row) => !row.last)
      .map((row) => measured({ kind: "under", row }).height)
  );
  const betweenWorkflows =
    WORKFLOW_GAP + Math.max(0, widestRowGap - REGION_HEAD - REGION_PAD);

  const axisY = new Map<number, number>();
  const gutters = new Map<string, Gutter & { readonly top: number }>();
  const regionY = new Map<string, Span>();
  let y = DIAGRAM_PAD;

  const place = (channel: Level) => {
    const gutter = measured(channel);
    gutters.set(channelKey(channel), { ...gutter, top: y });
    y += gutter.height;
  };

  place(HEADER);
  const pageTop = y;
  let top = y;
  let rowsTop = y;
  let rowsEnd = y;

  const openSection = (block: SnakeBlock) => {
    const { region, follows } = block.section;
    const apart = follows ? MARKER_GAP : betweenWorkflows;

    top = block.opensPage ? pageTop : y + apart;
    y = region ? top + REGION_HEAD : top;
    place({ kind: "above", block });
    rowsTop = y;
    rowsEnd = y;
  };

  const closeSection = (block: SnakeBlock) => {
    y = rowsEnd;
    if (!block.section.region) return;

    y += REGION_PAD;
    regionY.set(block.section.id, { lo: top, hi: y });
    place({ kind: "beyond", block });
  };

  for (const row of rows) {
    if (row.first && row.block.opens) openSection(row.block);
    if (row.first) y = rowsTop;

    const inRow = row.slots.map(({ id }) => mustGet(parts, id));
    const rise = Math.max(...inRow.map((p) => p.axis - p.extent.y0));
    const fall = Math.max(...inRow.map((p) => p.extent.y1 - p.axis));
    axisY.set(row.index, y + rise);
    y += rise + fall;

    place({ kind: "under", row });

    rowsEnd = Math.max(rowsEnd, y);
    if (row.last && row.block.closes) closeSection(row.block);
  }

  const gutterAt = (channel: Level) => mustGet(gutters, channelKey(channel));

  return {
    axisY,
    laneY: (channel, lane) => {
      const { top, lanes: offsets } = gutterAt(channel);
      return top + (offsets[lane] ?? 0);
    },
    spanY: (channel) => {
      const { top, height } = gutterAt(channel);
      return { lo: top, hi: top + height };
    },
    regionY,
  };
}
