import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { test } from "vitest";
import { nth } from "./fields";
import { pagedBlocks, type Section, type SnakeBlock } from "./snakePages";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

const size = (minValue: number, maxValue: number) =>
  gs.integers({ minValue, maxValue });

const sections = gs.composite((tc): Section[] =>
  Array.from({ length: tc.draw(size(1, 12)) }, (_, i) => ({
    id: `s${String(i)}`,
    columns: Array.from({ length: tc.draw(size(1, 3)) }, () => ({
      rows: [],
      width: 100,
    })),
    height: tc.draw(size(10, 900)),
    region: true,
    follows: tc.draw(size(0, 3)) === 0,
  }))
);

function pagesOf(blocks: readonly SnakeBlock[]): SnakeBlock[][] {
  const pages: SnakeBlock[][] = [];

  for (const block of blocks)
    if (block.opensPage && block.opens) pages.push([block]);
    else nth(pages, pages.length - 1).push(block);

  return pages;
}

const stacked = (page: readonly SnakeBlock[]) =>
  [...new Set(page.map((block) => block.section))].reduce(
    (sum, section) => sum + section.height,
    0
  );

test("pages keep every section in order, its columns side by side", () => {
  hegel.test((tc) => {
    const drawn = tc.draw(sections);
    const blocks = pagedBlocks(drawn, tc.draw(size(200, 3000)));

    check(
      blocks
        .map((block) => block.snake)
        .every((snake, i) => snake === drawn.flatMap((s) => s.columns)[i]) &&
        blocks.length === drawn.flatMap((s) => s.columns).length,
      "the reading order changed"
    );

    for (const section of drawn) {
      const own = blocks.filter((block) => block.section === section);
      check(
        own.every((block, k) => block.column === nth(own, 0).column + k),
        `${section.id} is not side by side`
      );
    }
  });
});

test("a page starts right of the one before and only when a section does not fit", () => {
  hegel.test((tc) => {
    const drawn = tc.draw(sections);
    const limit = tc.draw(size(200, 3000));
    const pages = pagesOf(pagedBlocks(drawn, limit));

    pages.forEach((page, p) => {
      const groups = page.filter(
        (block) => block.opens && !block.section.follows
      ).length;
      check(
        stacked(page) <= limit || groups <= 1,
        `page ${String(p)} is taller than the maximum`
      );
      if (p === 0) return;

      const before = nth(pages, p - 1);
      const left = nth(page, 0).column;
      check(!nth(page, 0).section.follows, "a marker left its workflow");
      check(
        left === 1 + Math.max(...before.map((block) => block.column)),
        `page ${String(p)} is not beside the one before`
      );

      const rest = page.findIndex(
        (b, i) => i > 0 && b.opens && !b.section.follows
      );
      const group = rest < 0 ? page : page.slice(0, rest);
      check(
        stacked(before) + stacked(group) > limit,
        `page ${String(p - 1)} had room for more`
      );
    });
  });
});
