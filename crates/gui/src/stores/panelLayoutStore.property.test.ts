import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import {
  reachBeside,
  sidePanelCount,
  sidePanelReach,
} from "./panelLayoutStore";

const drawPanelReach = (tc: hegel.TestCase) =>
  Object.fromEntries(
    tc
      .draw(
        gs.arrays(gs.integers({ minValue: 0, maxValue: 1600 }), { maxSize: 4 })
      )
      .map((reach, index) => [`panel-${String(index)}`, reach])
  );

test("the page gives way to exactly the widest panel beside it", () => {
  hegel.test((tc) => {
    const panelReach = drawPanelReach(tc);
    const reaches = Object.values(panelReach);
    const reach = sidePanelReach({ panelReach });

    expect([0, ...reaches]).toContain(reach);

    for (const panel of reaches) {
      expect(reach).toBeGreaterThanOrEqual(panel);
    }
  });
});

test("only panels that take room count as beside the page", () => {
  hegel.test((tc) => {
    const panelReach = drawPanelReach(tc);
    const count = sidePanelCount({ panelReach });

    expect(count === 0).toBe(sidePanelReach({ panelReach }) === 0);
  });
});

test("a panel gives way to the widest of the other panels, never to itself", () => {
  hegel.test((tc) => {
    const panelReach = drawPanelReach(tc);
    const ids = Object.keys(panelReach);
    const panelId = tc.draw(gs.sampledFrom([...ids, "absent"]));
    const others = Object.fromEntries(
      Object.entries(panelReach).filter(([id]) => id !== panelId)
    );

    expect(reachBeside(panelId)({ panelReach })).toBe(
      sidePanelReach({ panelReach: others })
    );
  });
});
