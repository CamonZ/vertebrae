/**
 * Snake placement: parts in reading order fill a row until it reaches the
 * maximum width, then continue on the row below in the opposite direction.
 * Rows past the most a column may hold continue in a column to the right,
 * which starts over at the top. A column that continues holds an odd number
 * of rows, so it ends beside the next one.
 */
import type { FlowDirection } from "../orientation";

export type RowDirection = Extract<FlowDirection, "right" | "left">;

export interface SnakeItem {
  readonly id: string;
  readonly width: Readonly<Record<RowDirection, number>>;
  readonly gap: number;
  readonly tail?: number;
  readonly attached?: boolean;
}

export interface SnakeSlot {
  readonly id: string;
  readonly x0: number;
  readonly x1: number;
}

export interface SnakeRow {
  readonly direction: RowDirection;
  readonly slots: readonly SnakeSlot[];
}

export interface Snake {
  readonly rows: readonly SnakeRow[];
  readonly width: number;
}

const directionOf = (row: number): RowDirection =>
  row % 2 === 0 ? "right" : "left";

const naturalWidth = (items: readonly SnakeItem[], direction: RowDirection) =>
  items.reduce((sum, item, i) => {
    const after = i < items.length - 1 ? item.gap : (item.tail ?? 0);
    return sum + item.width[direction] + after;
  }, 0);

function inUnits(items: readonly SnakeItem[]): SnakeItem[][] {
  const units: SnakeItem[][] = [];

  for (const item of items) {
    const last = units.at(-1);
    if (item.attached && last) last.push(item);
    else units.push([item]);
  }

  return units;
}

function filledRows(
  items: readonly SnakeItem[],
  maxWidth: number
): SnakeItem[][] {
  const rows: SnakeItem[][] = [];

  for (const unit of inUnits(items)) {
    const row = rows.at(-1);
    const fits =
      row &&
      naturalWidth([...row, ...unit], directionOf(rows.length - 1)) <= maxWidth;

    if (fits) row.push(...unit);
    else rows.push([...unit]);
  }

  return rows;
}

function slotsOf(
  items: readonly SnakeItem[],
  direction: RowDirection,
  width: number,
  slack: number
): SnakeSlot[] {
  const spread = items.length > 1 ? slack / (items.length - 1) : 0;
  let travelled = 0;

  return items.map((item) => {
    const start = travelled;
    const end = start + item.width[direction];
    travelled = end + item.gap + spread;

    return direction === "right"
      ? { id: item.id, x0: start, x1: end }
      : { id: item.id, x0: width - end, x1: width - start };
  });
}

const oddUpTo = (n: number) => (n % 2 === 0 ? n - 1 : n);

const oddFrom = (n: number) => (n % 2 === 0 ? n + 1 : n);

function snakeFrom(
  filled: readonly (readonly SnakeItem[])[],
  continues: boolean
): Snake {
  const widthOf = (row: readonly SnakeItem[], r: number) =>
    naturalWidth(row, directionOf(r));
  const width = Math.max(0, ...filled.map(widthOf));

  const rows = filled.map((row, r) => {
    const direction = directionOf(r);
    const turns = continues || r < filled.length - 1;
    const slack = turns ? width - widthOf(row, r) : 0;
    return { direction, slots: slotsOf(row, direction, width, slack) };
  });

  return { rows, width };
}

export function snakeColumns(
  items: readonly SnakeItem[],
  maxWidth: number,
  maxRows: number
): Snake[] {
  const columns: Snake[] = [];
  let left = filledRows(items, maxWidth);

  while (left.length > maxRows) {
    const columnsLeft = Math.ceil(left.length / oddUpTo(maxRows));
    const rows = oddFrom(Math.ceil(left.length / columnsLeft));

    columns.push(snakeFrom(left.slice(0, rows), true));
    left = filledRows(left.slice(rows).flat(), maxWidth);
  }

  return [...columns, snakeFrom(left, false)];
}
