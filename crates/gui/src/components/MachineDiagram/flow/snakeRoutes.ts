/**
 * Places snake blocks and draws every rail through the channels between
 * their parts. Rails that share a channel get lanes of their own, so they
 * run beside each other instead of over each other.
 */
import type { Point } from "../route";
import type { Box } from "./extent";
import { mustGet, nth } from "./fields";
import { lanesFor, type Net, type Tap } from "./lanes";
import { dedupe, unspiked } from "./layout";
import {
  channelKey,
  channelsBetween,
  isUpright,
  rowsOf,
  seatsOf,
  type Channel,
  type RailEnd,
  type Seat,
} from "./snakeChannels";
import {
  columnsOf,
  stackOf,
  type Columns,
  type LabelRoom,
  type LanesByChannel,
  type SnakePart,
  type Span,
  type Stack,
} from "./snakeGeometry";
import type { SnakeBlock } from "./snakePages";
import type { Position } from "./spec";

export interface SnakeRail {
  readonly id: string;
  readonly from: RailEnd;
  readonly to: RailEnd;
  readonly leaves: Point;
  readonly arrives: Point;
  readonly labelRoom: number;
}

export interface SnakeInput {
  readonly blocks: readonly SnakeBlock[];
  readonly parts: ReadonlyMap<string, SnakePart>;
  readonly rails: readonly SnakeRail[];
}

export interface SnakeRoutes {
  readonly positions: ReadonlyMap<string, Position>;
  readonly points: ReadonlyMap<string, readonly Point[]>;
  readonly regions: ReadonlyMap<string, Box>;
}

interface Path {
  readonly rail: SnakeRail;
  readonly from: Seat;
  readonly to: Seat;
  readonly channels: readonly Channel[];
}

interface Drawing {
  readonly lanes: LanesByChannel;
  readonly columns: Columns;
  readonly stack: Stack;
}

const NO_LANES: LanesByChannel = new Map();
const NO_LABELS: LabelRoom = { above: new Map(), beside: new Map() };

function netOf({ rail, channels }: Path, hop: number): string {
  return hop === 0 && nth(channels, 0).kind !== "spine"
    ? `from ${rail.from.part}.${rail.from.port}`
    : `to ${rail.to.part}.${rail.to.port}`;
}

const laneOf = (lanes: LanesByChannel, path: Path, hop: number) =>
  lanes
    .get(channelKey(nth(path.channels, hop)))
    ?.laneOf.get(netOf(path, hop)) ?? 0;

function cellOf({ row, at }: Seat, part: SnakePart, drawing: Drawing): Point {
  return [
    drawing.columns.blockX(row.block) + nth(row.slots, at).x0 - part.extent.x0,
    mustGet(drawing.stack.axisY, row.index) - part.axis,
  ];
}

class Trace {
  readonly start: Point;
  readonly end: Point;

  constructor(
    private readonly path: Path,
    private readonly drawing: Drawing,
    parts: ReadonlyMap<string, SnakePart>
  ) {
    const portAt = (seat: Seat, part: string, [dx, dy]: Point): Point => {
      const [x, y] = cellOf(seat, mustGet(parts, part), drawing);
      return [x + dx, y + dy];
    };

    const { rail, from, to } = path;
    this.start = portAt(from, rail.from.part, rail.leaves);
    this.end = portAt(to, rail.to.part, rail.arrives);
  }

  private channelAt(hop: number): Channel | undefined {
    return this.path.channels[hop];
  }

  x(hop: number): number {
    const channel = this.channelAt(hop);
    if (!channel) return hop < 0 ? this.start[0] : this.end[0];
    if (!isUpright(channel)) throw new Error("a gutter has no single x");

    const lane = laneOf(this.drawing.lanes, this.path, hop);
    return this.drawing.columns.laneX(channel, lane);
  }

  span(hop: number): Span {
    const channel = this.channelAt(hop);
    if (channel && !isUpright(channel))
      return this.drawing.stack.spanY(channel);

    const y = hop < 0 ? this.start[1] : this.end[1];
    return { lo: y, hi: y };
  }

  points(): Point[] {
    const { channels } = this.path;
    const corners: Point[] = [this.start];
    let [x, y] = this.start;

    channels.forEach((channel, hop) => {
      if (isUpright(channel)) x = this.x(hop);
      else
        y = this.drawing.stack.laneY(
          channel,
          laneOf(this.drawing.lanes, this.path, hop)
        );
      corners.push([x, y]);
    });

    if (channels.length > 0) corners.push([x, this.end[1]]);
    return unspiked(dedupe([...corners, this.end]));
  }
}

const middle = ({ lo, hi }: Span) => (lo + hi) / 2;
const towards = (delta: number): -1 | 1 => (delta < 0 ? -1 : 1);

function tapsOf(path: Path, hop: number, trace: Trace): Tap[] {
  if (isUpright(nth(path.channels, hop))) {
    const x = trace.x(hop);
    return ([-1, 1] as const).map((step) => ({
      ...trace.span(hop + step),
      side: towards(trace.x(hop + 2 * step) - x),
    }));
  }

  const y = middle(trace.span(hop));
  return ([-1, 1] as const).map((step) => {
    const x = trace.x(hop + step);
    return {
      lo: x,
      hi: x,
      side: towards(middle(trace.span(hop + 2 * step)) - y),
    };
  });
}

function lanesAlong(
  paths: readonly Path[],
  traceOf: (path: Path) => Trace,
  included: (channel: Channel) => boolean
): LanesByChannel {
  const channels = new Map<string, Map<string, Net>>();

  for (const path of paths) {
    const trace = traceOf(path);

    path.channels.forEach((channel, hop) => {
      if (!included(channel)) return;

      const key = channelKey(channel);
      const nets = channels.get(key) ?? new Map<string, Net>();
      channels.set(key, nets);

      const id = netOf(path, hop);
      const known = nets.get(id);
      nets.set(id, {
        id,
        taps: [...(known?.taps ?? []), ...tapsOf(path, hop, trace)],
      });
    });
  }

  return new Map(
    [...channels].map(([key, nets]) => [key, lanesFor([...nets.values()])])
  );
}

function labelRoomFor(
  paths: readonly Path[],
  lanes: LanesByChannel
): LabelRoom {
  const above = new Map<string, Map<number, number>>();
  const beside = new Map<number, number>();

  for (const path of paths) {
    const { rail, channels, from, to } = path;
    const hop = channels.findIndex((channel) => !isUpright(channel));

    if (hop >= 0) {
      const key = channelKey(nth(channels, hop));
      const lane = laneOf(lanes, path, hop);
      const room = above.get(key) ?? new Map<number, number>();
      const taken = room.get(lane) ?? 0;

      const sideBySide = nth(channels, hop).kind === "header";
      room.set(
        lane,
        sideBySide ? Math.max(taken, rail.labelRoom) : taken + rail.labelRoom
      );
      above.set(key, room);
    } else {
      const row = Math.min(from.row.index, to.row.index);
      beside.set(row, Math.max(beside.get(row) ?? 0, rail.labelRoom));
    }
  }

  return { above, beside };
}

export function routeSnake({ blocks, parts, rails }: SnakeInput): SnakeRoutes {
  const rows = rowsOf(blocks);
  const seats = seatsOf(rows);

  const paths = rails.map((rail): Path => {
    const from = mustGet(seats, rail.from.part);
    const to = mustGet(seats, rail.to.part);
    const heightOf = (part: string, port: Point) =>
      port[1] - mustGet(parts, part).axis;
    const straight =
      from.row === to.row &&
      to.at === from.at + 1 &&
      heightOf(rail.from.part, rail.leaves) ===
        heightOf(rail.to.part, rail.arrives);

    return {
      rail,
      from,
      to,
      channels: straight ? [] : channelsBetween(rows, from, to),
    };
  });
  const tracing = (drawing: Drawing) => (path: Path) =>
    new Trace(path, drawing, parts);

  const bare: Drawing = {
    lanes: NO_LANES,
    columns: columnsOf(blocks, NO_LANES),
    stack: stackOf(rows, parts, NO_LANES, NO_LABELS),
  };
  const uprights = lanesAlong(paths, tracing(bare), isUpright);
  const columns = columnsOf(blocks, uprights);

  const gutters = lanesAlong(
    paths,
    tracing({ lanes: uprights, columns, stack: bare.stack }),
    (channel) => !isUpright(channel)
  );
  const drawing: Drawing = {
    lanes: new Map([...uprights, ...gutters]),
    columns,
    stack: stackOf(rows, parts, gutters, labelRoomFor(paths, gutters)),
  };

  const positions = [...seats].map(([id, seat]) => {
    const [x, y] = cellOf(seat, mustGet(parts, id), drawing);
    return [id, { x, y }] as const;
  });
  const sections = new Set(blocks.map((block) => block.section));
  const regions = [...sections].flatMap((section) => {
    const down = drawing.stack.regionY.get(section.id);
    if (!down) return [];

    const across = columns.frameX(section);
    return [
      [
        section.id,
        { x0: across.lo, y0: down.lo, x1: across.hi, y1: down.hi },
      ] as const,
    ];
  });
  const points = paths.map(
    (path) => [path.rail.id, tracing(drawing)(path).points()] as const
  );

  return {
    positions: new Map(positions),
    points: new Map(points),
    regions: new Map(regions),
  };
}
