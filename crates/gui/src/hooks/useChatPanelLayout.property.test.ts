import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { expandedChatReach, MIN_PANEL_WIDTH } from "./useChatPanelLayout";

test("the expanded chat gives way to side panels down to its minimum width", () => {
  hegel.test((tc) => {
    const fullWidth = tc.draw(gs.integers({ minValue: 0, maxValue: 4000 }));
    const panelsReach = tc.draw(gs.integers({ minValue: 0, maxValue: 4000 }));
    const reach = expandedChatReach(fullWidth, panelsReach);
    const width = fullWidth - reach;

    expect(reach).toBeGreaterThanOrEqual(0);
    expect(reach).toBeLessThanOrEqual(panelsReach);
    expect(width).toBeGreaterThanOrEqual(Math.min(fullWidth, MIN_PANEL_WIDTH));

    if (fullWidth - panelsReach >= MIN_PANEL_WIDTH) {
      expect(reach).toBe(panelsReach);
    }
  });
});
