/**
 * Which channels a rail runs through. A channel never holds a part: it is
 * the gap between two parts of a row, the gutter above or below a row, the
 * margin beside a block, a spine to the left of every column, which carries
 * the rails between blocks, or the header above every page, which joins
 * spines further apart. A rail alternates upright channels (gaps, margins,
 * spines) and level ones (gutters, the header).
 */
import { nth } from "./fields";
import type { SnakeRow } from "./snake";
import type { SnakeBlock } from "./snakePages";

export interface RailEnd {
  readonly part: string;
  readonly port: string;
}

export interface Row extends SnakeRow {
  readonly index: number;
  readonly block: SnakeBlock;
  readonly first: boolean;
  readonly last: boolean;
}

export interface Seat {
  readonly row: Row;
  readonly at: number;
}

export type Side = "left" | "right";

export type Upright =
  | { readonly kind: "gap"; readonly row: Row; readonly after: number }
  | { readonly kind: "tail"; readonly row: Row }
  | { readonly kind: "margin"; readonly block: SnakeBlock; readonly side: Side }
  | { readonly kind: "spine"; readonly column: number };

export type Level =
  | { readonly kind: "above"; readonly block: SnakeBlock }
  | { readonly kind: "under"; readonly row: Row }
  | { readonly kind: "beyond"; readonly block: SnakeBlock }
  | { readonly kind: "header" };

export type Channel = Upright | Level;

export const TAIL_ROOM = 80;

export const HEADER: Level = { kind: "header" };

export function channelKey(channel: Channel): string {
  switch (channel.kind) {
    case "gap":
      return `gap/${String(channel.row.index)}/${String(channel.after)}`;
    case "tail":
      return `tail/${String(channel.row.index)}`;
    case "margin":
      return `${channel.side}/${channel.block.id}`;
    case "spine":
      return `spine/${String(channel.column)}`;
    case "above":
      return `above/${channel.block.section.id}`;
    case "under":
      return `under/${String(channel.row.index)}`;
    case "beyond":
      return `beyond/${channel.block.section.id}`;
    case "header":
      return "header";
  }
}

export const isUpright = (channel: Channel): channel is Upright =>
  channel.kind === "gap" ||
  channel.kind === "tail" ||
  channel.kind === "margin" ||
  channel.kind === "spine";

const same = (a: Channel, b: Channel) => channelKey(a) === channelKey(b);

export function rowsOf(blocks: readonly SnakeBlock[]): Row[] {
  const rows: Row[] = [];

  for (const block of blocks)
    block.snake.rows.forEach((row, r) =>
      rows.push({
        ...row,
        index: rows.length,
        block,
        first: r === 0,
        last: r === block.snake.rows.length - 1,
      })
    );

  return rows;
}

export function seatsOf(rows: readonly Row[]): Map<string, Seat> {
  return new Map(
    rows.flatMap((row) =>
      row.slots.map((slot, at) => [slot.id, { row, at }] as const)
    )
  );
}

function stopsShort(row: Row): boolean {
  const end = row.slots.at(-1);
  if (!end || !row.last) return false;

  const room =
    row.direction === "right" ? row.block.snake.width - end.x1 : end.x0;
  return room >= TAIL_ROOM;
}

function sideOf(row: Row, side: Side, other: Row): Upright {
  const { block } = row;
  const { column, section } = block;
  const inside = section === other.block.section;
  const towards = other.block.column - column;

  if (side === "right" && towards > 0)
    return { kind: "spine", column: column + 1 };
  if (side === "left" && (towards < 0 || !inside))
    return { kind: "spine", column };
  return { kind: "margin", block, side };
}

function exitOf({ row, at }: Seat, to: Seat): Upright {
  if (at < row.slots.length - 1) return { kind: "gap", row, after: at };
  if (stopsShort(row)) return { kind: "tail", row };
  return sideOf(row, row.direction, to.row);
}

function entryOf({ row, at }: Seat, from: Seat): Upright {
  if (at > 0) return { kind: "gap", row, after: at - 1 };
  return sideOf(row, row.direction === "right" ? "left" : "right", from.row);
}

function middleOf({ row, at }: Seat): number {
  const { x0, x1 } = nth(row.slots, at);
  return (x0 + x1) / 2;
}

function nearerMargin(from: Seat, to: Seat): Upright {
  const { block } = from.row;
  const leftwards = middleOf(from) + middleOf(to);
  const side = leftwards < block.snake.width ? "left" : "right";

  return { kind: "margin", block, side };
}

function channelsWithinBlock(
  rows: readonly Row[],
  from: Seat,
  to: Seat,
  exit: Upright,
  entry: Upright
): Channel[] {
  const under = (row: Row): Level => ({ kind: "under", row });
  const above = (row: Row): Level =>
    row.first
      ? { kind: "above", block: row.block }
      : under(nth(rows, row.index - 1));

  if (same(exit, entry)) return [exit];
  if (from.row === to.row) {
    const returning = to.at <= from.at;
    return [exit, returning ? under(from.row) : above(from.row), entry];
  }

  const down = to.row.index > from.row.index;
  const leaving = down ? under(from.row) : above(from.row);
  const arriving = down ? above(to.row) : under(to.row);

  if (same(leaving, arriving) || entry.kind === "margin")
    return [exit, leaving, entry];
  if (exit.kind === "margin") return [exit, arriving, entry];
  return [exit, leaving, nearerMargin(from, to), arriving, entry];
}

function spinesBeside(seat: Seat, other: Seat, columns: number): number[] {
  const { column, section } = seat.row.block;
  const across = other.row.block.column - column;

  if (section === other.row.block.section)
    return [across > 0 ? column + 1 : column];
  return [column, column + 1].filter((c) => c < columns);
}

function channelsBetweenBlocks(
  from: Seat,
  to: Seat,
  exit: Upright,
  entry: Upright,
  columns: number
): Channel[] {
  const { section } = from.row.block;
  const inside = section === to.row.block.section;
  const framed = !inside && section.region && to.row.block.section.region;

  const under = ({ row }: Seat): Level =>
    framed && row.last
      ? { kind: "beyond", block: row.block }
      : { kind: "under", row };
  const toSpine = (seat: Seat, end: Upright, column: number): Channel[] => {
    const spine: Upright = { kind: "spine", column };
    return same(end, spine) ? [spine] : [end, under(seat), spine];
  };
  const header: Level = inside
    ? { kind: "above", block: from.row.block }
    : HEADER;

  const routes = spinesBeside(from, to, columns).flatMap((leaving) =>
    spinesBeside(to, from, columns).map((arriving) => {
      const out = toSpine(from, exit, leaving);
      const back = toSpine(to, entry, arriving).reverse();
      return leaving === arriving
        ? [...out, ...back.slice(1)]
        : [...out, header, ...back];
    })
  );
  return routes.reduce((best, route) =>
    route.length < best.length ? route : best
  );
}

export function channelsBetween(
  rows: readonly Row[],
  from: Seat,
  to: Seat
): Channel[] {
  const exit = exitOf(from, to);
  const entry = entryOf(to, from);
  if (from.row.block === to.row.block)
    return channelsWithinBlock(rows, from, to, exit, entry);

  const columns = 1 + Math.max(...rows.map((row) => row.block.column));
  return channelsBetweenBlocks(from, to, exit, entry, columns);
}
