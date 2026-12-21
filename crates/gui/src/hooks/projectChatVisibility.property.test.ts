import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { expect, test } from "vitest";
import { projectChatVisibility } from "./useLocalChatProjectHistory";

const IDS = ["a", "b", "c", "d", "e"];

const drawIds = (tc: hegel.TestCase) =>
  new Set(tc.draw(gs.arrays(gs.sampledFrom(IDS), { unique: true })));

const drawRead = (tc: hegel.TestCase) =>
  tc.draw(gs.booleans()) ? drawIds(tc) : undefined;

test("each chat is hidden, marked completed, or plain, by the freshest read there is", () => {
  hegel.test((tc) => {
    const cached = drawRead(tc);
    const active = drawRead(tc);
    const full = drawRead(tc);
    const includeCompleted = tc.draw(gs.booleans());

    const { excluded, completed } = projectChatVisibility({ cached, active, full }, includeCompleted);

    for (const id of IDS) {
      const hiddenWhenActive = (active ?? cached)?.has(id) ?? false;
      const fullReadApplies = includeCompleted && full !== undefined;
      const hidden = fullReadApplies ? full.has(id) : hiddenWhenActive;

      expect(excluded.has(id)).toBe(hidden);
      expect(completed.has(id)).toBe(fullReadApplies && hiddenWhenActive && !hidden);
    }
  });
});
