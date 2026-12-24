/**
 * Stacks sections down a page until it reaches the maximum height, then
 * starts the next page to its right. A section taller than a page arrives
 * already split into columns, which stay side by side.
 */
import type { Snake } from "./snake";

export interface Section {
  readonly id: string;
  readonly columns: readonly Snake[];
  readonly height: number;
  /** Minimum separation when this section does not open a page. */
  readonly gapBefore?: number;
  readonly region: boolean;
  readonly follows: boolean;
}

export interface SnakeBlock {
  readonly id: string;
  readonly section: Section;
  readonly snake: Snake;
  readonly column: number;
  readonly opensPage: boolean;
  readonly opens: boolean;
  readonly closes: boolean;
}

function inGroups(sections: readonly Section[]): Section[][] {
  const groups: Section[][] = [];

  for (const section of sections) {
    const last = groups.at(-1);
    if (section.follows && last) last.push(section);
    else groups.push([section]);
  }

  return groups;
}

export function pagedBlocks(
  sections: readonly Section[],
  maxHeight: number
): SnakeBlock[] {
  const blocks: SnakeBlock[] = [];
  let page = { column: 0, columns: 0, height: 0 };

  for (const group of inGroups(sections)) {
    const height = group.reduce(
      (sum, section) => sum + section.height + (section.gapBefore ?? 0),
      0
    );

    if (page.height > 0 && page.height + height > maxHeight)
      page = { column: page.column + page.columns, columns: 0, height: 0 };

    for (const section of group) {
      const { columns } = section;

      columns.forEach((snake, k) =>
        blocks.push({
          id: `${section.id}/${String(k)}`,
          section,
          snake,
          column: page.column + k,
          opensPage: page.height === 0,
          opens: k === 0,
          closes: k === columns.length - 1,
        })
      );

      page = {
        column: page.column,
        columns: Math.max(page.columns, columns.length),
        height: page.height + section.height + (page.height === 0 ? 0 : section.gapBefore ?? 0),
      };
    }
  }

  return blocks;
}
