import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import {
  compactPanelInsets,
  DEFAULT_PANEL_LEFT_INSET,
  DEFAULT_PANEL_RIGHT_INSET,
  expandedChatReach,
  expandedPanelInsets,
  MAX_PANEL_WIDTH,
  MIN_PANEL_WIDTH,
  type ChatPanelInsets,
} from "./useChatPanelLayout";

function resolveInset(inset: string, viewportWidth: number): number {
  const tokens = inset
    .replace(/^calc\((.*)\)$/, "$1")
    .replace(/var\(--frame-inset\)/g, String(DEFAULT_PANEL_RIGHT_INSET))
    .replace(/100%/g, String(viewportWidth))
    .replace(/px/g, "")
    .split(" ");

  let total = Number(tokens[0]);

  for (let index = 1; index < tokens.length; index += 2) {
    const term = Number(tokens[index + 1]);
    total += tokens[index] === "-" ? -term : term;
  }

  expect(Number.isFinite(total)).toBe(true);

  return total;
}

function paintedEdges(insets: ChatPanelInsets, viewportWidth: number) {
  const left = resolveInset(insets.left, viewportWidth);
  const right = viewportWidth - resolveInset(insets.right, viewportWidth);

  return { left, right, width: right - left };
}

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

test("side panels beside the expanded chat move only its right edge", () => {
  hegel.test((tc) => {
    const maximizedWidth = tc.draw(
      gs.integers({ minValue: MIN_PANEL_WIDTH, maxValue: 4000 })
    );
    const viewportWidth =
      maximizedWidth + DEFAULT_PANEL_LEFT_INSET + DEFAULT_PANEL_RIGHT_INSET;
    const reaches = tc.draw(
      gs.arrays(gs.integers({ minValue: 0, maxValue: 4000 }), {
        minSize: 1,
        maxSize: 8,
      })
    );
    const resting = paintedEdges(expandedPanelInsets(0), viewportWidth);

    expect(resting.left).toBe(DEFAULT_PANEL_LEFT_INSET);
    expect(resting.width).toBe(maximizedWidth);

    for (const panelsReach of reaches) {
      const reach = expandedChatReach(maximizedWidth, panelsReach);
      const edges = paintedEdges(expandedPanelInsets(reach), viewportWidth);

      expect(edges.left).toBe(resting.left);
      expect(edges.right).toBe(resting.right - reach);
      expect(edges.width).toBe(maximizedWidth - reach);
    }
  });
});

test("the expanded chat and a side panel stay separate sheets one frame inset apart", () => {
  hegel.test((tc) => {
    const maximizedWidth = tc.draw(
      gs.integers({
        minValue: MIN_PANEL_WIDTH + DEFAULT_PANEL_RIGHT_INSET + 1,
        maxValue: 4000,
      })
    );
    const sidePanelWidth = tc.draw(
      gs.integers({
        minValue: 1,
        maxValue: maximizedWidth - MIN_PANEL_WIDTH - DEFAULT_PANEL_RIGHT_INSET,
      })
    );
    const viewportWidth =
      maximizedWidth + DEFAULT_PANEL_LEFT_INSET + DEFAULT_PANEL_RIGHT_INSET;
    const sidePanelLeft =
      viewportWidth - DEFAULT_PANEL_RIGHT_INSET - sidePanelWidth;
    const panelsReach = DEFAULT_PANEL_RIGHT_INSET + sidePanelWidth;

    const reach = expandedChatReach(maximizedWidth, panelsReach);
    const edges = paintedEdges(expandedPanelInsets(reach), viewportWidth);

    expect(sidePanelLeft - edges.right).toBe(DEFAULT_PANEL_RIGHT_INSET);
  });
});

test("the compact chat keeps the window's right edge at its chosen width", () => {
  hegel.test((tc) => {
    const panelWidth = tc.draw(
      gs.integers({ minValue: MIN_PANEL_WIDTH, maxValue: MAX_PANEL_WIDTH })
    );
    const viewportWidth = tc.draw(
      gs.integers({ minValue: MAX_PANEL_WIDTH, maxValue: 4000 })
    );
    const edges = paintedEdges(compactPanelInsets(panelWidth), viewportWidth);

    expect(edges.right).toBe(viewportWidth - DEFAULT_PANEL_RIGHT_INSET);
    expect(edges.width).toBe(panelWidth);
  });
});
