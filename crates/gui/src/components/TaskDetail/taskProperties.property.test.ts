import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { choiceLabel, formatTags, LEVEL_CHOICES, parseTags, presentChip, PRIORITY_CHOICES } from "./taskProperties";

const TAG_PARTS = ["ui", " ui ", "backend", "", "  ", "needs review", "UI"];

function drawTagInput(tc: hegel.TestCase): string {
  return tc.draw(gs.arrays(gs.sampledFrom(TAG_PARTS), { maxSize: 6 })).join(",");
}

describe("task properties", () => {
  test("parsed tags are trimmed, non-empty, unique and in first-seen order", () => {
    hegel.test((tc) => {
      const input = drawTagInput(tc);
      const tags = parseTags(input);
      const reference = input.split(",").map((part) => part.trim()).filter((part, index, all) => part !== "" && all.indexOf(part) === index);

      expect(tags).toEqual(reference);
    }, { testCases: 300 });
  });

  test("formatting then parsing tags is lossless", () => {
    hegel.test((tc) => {
      const tags = parseTags(drawTagInput(tc));

      expect(parseTags(formatTags(tags))).toEqual(tags);
    }, { testCases: 300 });
  });

  test("an empty chip shows the property name and invites setting it, a filled one shows its value", () => {
    hegel.test((tc) => {
      const name = tc.draw(gs.sampledFrom(["Priority", "Parent", "Tags"]));
      const value = tc.draw(gs.sampledFrom([null, "", "   ", "High", "Side panels epic"]));
      const chip = presentChip(name, value);
      const empty = value === null || value.trim() === "";

      expect(chip).toEqual({
        text: empty ? name : value,
        empty,
        action: `${empty ? "Set" : "Change"} ${name.toLowerCase()}`,
      });
    }, { testCases: 200 });
  });

  test("every choice except the unset one labels its value", () => {
    for (const choice of [...LEVEL_CHOICES, ...PRIORITY_CHOICES]) {
      expect(choiceLabel<unknown>([...LEVEL_CHOICES, ...PRIORITY_CHOICES], choice.value)).toBe(choice.value === null ? null : choice.label);
    }
  });
});
