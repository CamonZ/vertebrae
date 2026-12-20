import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { Section, SectionType } from "../../bindings";
import { SECTION_KINDS, absentKinds, groupSections, swapTarget } from "./sectionsModel";

const TYPES: SectionType[] = SECTION_KINDS.map((kind) => kind.type);

function drawSections(tc: hegel.TestCase): Section[] {
  const size = tc.draw(gs.integers({ minValue: 0, maxValue: 14 }));
  const used = new Set<string>();

  return Array.from({ length: size }, (_, index) => {
    const type = tc.draw(gs.sampledFrom(TYPES));
    const order = tc.draw(gs.integers({ minValue: 0, maxValue: 30 }));
    const key = `${type}:${String(order)}`;
    const unique = used.has(key) ? order + 100 + index : order;
    used.add(`${type}:${String(unique)}`);
    return { type, content: `item ${String(index)}`, order: unique, done: null, done_at: null };
  });
}

function swapOrders(sections: readonly Section[], type: SectionType, [first, second]: [number, number]): Section[] {
  return sections.map((section) => {
    if (section.type !== type) return section;
    if (section.order === first) return { ...section, order: second };
    if (section.order === second) return { ...section, order: first };
    return section;
  });
}

describe("record spec sections", () => {
  test("grouping keeps every section, sorted by order within its type", () => {
    hegel.test((tc) => {
      const sections = drawSections(tc);
      const grouped = groupSections(sections);
      const flattened = [...grouped.values()].flat();

      expect(flattened).toHaveLength(sections.length);
      expect(new Set(flattened)).toEqual(new Set(sections));

      for (const [type, items] of grouped) {
        expect(items.every((item) => item.type === type)).toBe(true);
        expect(items.map((item) => item.order)).toEqual(items.map((item) => item.order).sort((a, b) => (a ?? 0) - (b ?? 0)));
      }
    }, { testCases: 200 });
  });

  test("absent kinds are exactly the kinds with no sections", () => {
    hegel.test((tc) => {
      const sections = drawSections(tc);
      const present = new Set(sections.map((section) => section.type));

      expect(absentKinds(groupSections(sections)).map((kind) => kind.type)).toEqual(TYPES.filter((type) => !present.has(type)));
    }, { testCases: 200 });
  });

  test("moving an item matches swapping it with its neighbour in the list", () => {
    hegel.test((tc) => {
      const sections = drawSections(tc);
      const type = tc.draw(gs.sampledFrom(TYPES));
      const items = groupSections(sections).get(type) ?? [];
      const index = tc.draw(gs.integers({ minValue: -1, maxValue: items.length }));
      const direction = tc.draw(gs.sampledFrom([-1, 1] as const));
      const pair = swapTarget(items, index, direction);
      const neighbour = index + direction;

      if (index < 0 || index >= items.length || neighbour < 0 || neighbour >= items.length) {
        expect(pair).toBeNull();
        return;
      }

      expect(pair).not.toBeNull();
      if (!pair) return;

      const contents = items.map((item) => item.content);
      const expected = contents.map((content, position) =>
        position === index ? contents[neighbour] : position === neighbour ? contents[index] : content
      );
      const moved = groupSections(swapOrders(sections, type, pair)).get(type) ?? [];

      expect(moved.map((item) => item.content)).toEqual(expected);
    }, { testCases: 300 });
  });
});
