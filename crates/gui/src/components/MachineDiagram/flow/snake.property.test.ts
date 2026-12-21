import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { test } from "vitest";
import { nth } from "./fields";
import {
  snakeColumns,
  type SnakeItem,
  type SnakeRow,
  type SnakeSlot,
} from "./snake";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

const near = (a: number, b: number) => Math.abs(a - b) < 1e-6;

const size = (minValue: number, maxValue: number) =>
  gs.integers({ minValue, maxValue });

const items = gs.composite((tc): SnakeItem[] => {
  const count = tc.draw(size(1, 24));

  return Array.from({ length: count }, (_, i) => ({
    id: `item${String(i)}`,
    width: { right: tc.draw(size(20, 700)), left: tc.draw(size(20, 700)) },
    gap: tc.draw(size(40, 240)),
    tail: tc.draw(size(0, 140)),
    attached: tc.draw(size(0, 5)) === 0,
  }));
});

const maxWidth = size(300, 2000);

const maxRows = size(1, 12);

const columnsDrawn = (tc: hegel.TestCase, drawn: readonly SnakeItem[]) =>
  snakeColumns(drawn, tc.draw(maxWidth), tc.draw(maxRows));

const travelled = (row: SnakeRow, slot: SnakeSlot, width: number) =>
  row.direction === "right"
    ? { start: slot.x0, end: slot.x1 }
    : { start: width - slot.x1, end: width - slot.x0 };

const lengthOf = (
  row: readonly SnakeItem[],
  direction: SnakeRow["direction"]
) =>
  row.reduce(
    (sum, item, i) =>
      sum +
      item.width[direction] +
      (i < row.length - 1 ? item.gap : (item.tail ?? 0)),
    0
  );

function rowItems(all: readonly SnakeItem[], row: SnakeRow): SnakeItem[] {
  return row.slots.flatMap((slot) => all.filter((item) => item.id === slot.id));
}

test("rows alternate and keep every item once, in order", () => {
  hegel.test((tc) => {
    const drawn = tc.draw(items);
    const columns = columnsDrawn(tc, drawn);

    const read = columns.flatMap(({ rows }) =>
      rows.flatMap((row) => row.slots.map((slot) => slot.id))
    );
    check(
      read.join() === drawn.map((item) => item.id).join(),
      "the reading order changed"
    );

    for (const { rows } of columns)
      rows.forEach((row, r) => {
        check(
          row.direction === (r % 2 === 0 ? "right" : "left"),
          `row ${String(r)} runs the wrong way`
        );
      });
  });
});

test("neighbours in a row keep their drawn width and their gap", () => {
  hegel.test((tc) => {
    const drawn = tc.draw(items);
    const columns = columnsDrawn(tc, drawn);
    const rowsAcross = columns.flatMap(({ rows, width }) =>
      rows.map((row) => ({ row, width }))
    );

    for (const { row, width } of rowsAcross) {
      const members = rowItems(drawn, row);
      let reached = 0;

      row.slots.forEach((slot, i) => {
        const { start, end } = travelled(row, slot, width);
        const item = nth(members, i);

        check(
          near(end - start, item.width[row.direction]),
          `${slot.id} changed width`
        );
        check(
          start >= reached - 1e-6,
          `${slot.id} is closer than the gap before it`
        );
        reached = end + item.gap;
      });
    }
  });
});

test("a row stays within the maximum width and takes every item that fits", () => {
  hegel.test((tc) => {
    const drawn = tc.draw(items);
    const limit = tc.draw(maxWidth);
    const { rows, width } = nth(snakeColumns(drawn, limit, Infinity), 0);

    const units = (row: readonly SnakeItem[]) =>
      1 + row.slice(1).filter((item) => !item.attached).length;
    const longest = Math.max(
      ...rows.map((row) => lengthOf(rowItems(drawn, row), row.direction))
    );
    check(near(width, longest), "the snake is not as wide as its longest row");

    rows.forEach((row, r) => {
      const members = rowItems(drawn, row);
      check(
        lengthOf(members, row.direction) <= limit || units(members) === 1,
        `row ${String(r)} exceeds the maximum width with more than one item`
      );

      if (r === rows.length - 1) return;

      const next = rowItems(drawn, nth(rows, r + 1));
      const until = next.findIndex((item, i) => i > 0 && !item.attached);
      const unit = until < 0 ? next : next.slice(0, until);
      const first = nth(unit, 0);
      check(
        !first.attached,
        "an attached item was separated from the item before it"
      );
      check(
        lengthOf([...members, ...unit], row.direction) > limit,
        `row ${String(r)} left room for ${first.id}`
      );
    });
  });
});

test("every turn is at an edge of the snake", () => {
  hegel.test((tc) => {
    const drawn = tc.draw(items);
    const columns = columnsDrawn(tc, drawn);
    const rowsAcross = columns.flatMap(({ rows, width }) =>
      rows.map((row) => ({ row, width }))
    );

    rowsAcross.forEach(({ row, width }, r) => {
      const first = nth(row.slots, 0);
      check(
        near(travelled(row, first, width).start, 0),
        `row ${String(r)} starts away from its edge`
      );
      if (r === rowsAcross.length - 1 || row.slots.length === 1) return;

      const last = nth(row.slots, row.slots.length - 1);
      const tail = drawn.find((item) => item.id === last.id)?.tail ?? 0;
      check(
        near(travelled(row, last, width).end + tail, width),
        `row ${String(r)} turns before the edge`
      );
    });
  });
});

test("a column ends beside the next one and never holds more rows than the maximum", () => {
  hegel.test((tc) => {
    const drawn = tc.draw(items);
    const [width, limit] = [tc.draw(maxWidth), tc.draw(maxRows)];
    const columns = snakeColumns(drawn, width, limit);

    columns.forEach(({ rows }, c) => {
      check(rows.length <= limit, `column ${String(c)} holds too many rows`);
      if (c === columns.length - 1) return;
      check(
        rows.length % 2 === 1,
        `column ${String(c)} ends away from the next one`
      );
    });

    const whole = nth(snakeColumns(drawn, width, Infinity), 0);
    check(
      whole.rows.length > limit || columns.length === 1,
      "a snake that fits was split"
    );
  });
});
