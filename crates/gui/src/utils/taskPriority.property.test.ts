import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { Priority } from "../bindings";
import { attentionPriorityMark, getPriorityIndicator } from "./taskPriority";

const PRIORITIES: (Priority | null | undefined)[] = [
  "critical",
  "high",
  "medium",
  "low",
  null,
  undefined,
];

test("only critical and high priorities earn a named mark that keeps the indicator", () => {
  hegel.test((tc) => {
    const priority = tc.draw(gs.sampledFrom(PRIORITIES));
    const mark = attentionPriorityMark(priority);
    const asksForAttention = priority === "critical" || priority === "high";

    expect(mark !== null).toBe(asksForAttention);

    if (mark) {
      expect(mark).toMatchObject(getPriorityIndicator(priority) ?? {});
      expect(mark.name.toLowerCase()).toBe(priority);
    }
  });
});
