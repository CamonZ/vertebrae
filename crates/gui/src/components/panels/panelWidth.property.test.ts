import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { PAGE_MIN_WIDTH_PX } from "../../stores/panels";
import {
  panelWidthLimits,
  readPanelWidth,
  resizePanel,
  shownPanelWidth,
  toggleWide,
  writePanelWidth,
  type PanelRoom,
  type PanelWidth,
} from "./panelWidth";

const MIN_WIDTH = 360;

function drawRoom(tc: hegel.TestCase): PanelRoom {
  return {
    viewportWidth: tc.draw(gs.integers({ minValue: 400, maxValue: 4000 })),
    pageStart: tc.draw(gs.integers({ minValue: 0, maxValue: 400 })),
    offset: tc.draw(gs.integers({ minValue: 0, maxValue: 900 })),
  };
}

function drawState(tc: hegel.TestCase): PanelWidth {
  return {
    width: tc.draw(gs.floats({ minValue: -500, maxValue: 5000 })),
    wide: tc.draw(gs.booleans()),
  };
}

describe("side panel width", () => {
  test("the shown width always stays inside the limits", () => {
    hegel.test((tc) => {
      const limits = panelWidthLimits(drawRoom(tc), MIN_WIDTH);
      const shown = shownPanelWidth(drawState(tc), limits);

      expect(shown).toBeGreaterThanOrEqual(limits.min);
      expect(shown).toBeLessThanOrEqual(limits.max);
    }, { testCases: 300 });
  });

  test("the page keeps its minimum width whenever the viewport has room for it", () => {
    hegel.test((tc) => {
      const room = drawRoom(tc);
      const limits = panelWidthLimits(room, MIN_WIDTH);
      const pageWidth = room.viewportWidth - room.pageStart - room.offset - limits.max;

      if (limits.max > MIN_WIDTH) expect(pageWidth).toBeGreaterThanOrEqual(PAGE_MIN_WIDTH_PX);
    }, { testCases: 300 });
  });

  test("a wider viewport never lowers the ceiling", () => {
    hegel.test((tc) => {
      const room = drawRoom(tc);
      const extra = tc.draw(gs.integers({ minValue: 0, maxValue: 2000 }));
      const narrow = panelWidthLimits(room, MIN_WIDTH);
      const wide = panelWidthLimits({ ...room, viewportWidth: room.viewportWidth + extra }, MIN_WIDTH);

      expect(wide.max).toBeGreaterThanOrEqual(narrow.max);
    }, { testCases: 200 });
  });

  test("toggling wide twice restores the previous width", () => {
    hegel.test((tc) => {
      const limits = panelWidthLimits(drawRoom(tc), MIN_WIDTH);
      const state = drawState(tc);
      const restored = toggleWide(toggleWide(state));

      expect(restored).toEqual(state);
      expect(shownPanelWidth(restored, limits)).toBe(shownPanelWidth(state, limits));
      expect(shownPanelWidth({ ...state, wide: true }, limits)).toBe(limits.max);
    }, { testCases: 200 });
  });

  test("resizing leaves wide mode and lands on the clamped width", () => {
    hegel.test((tc) => {
      const limits = panelWidthLimits(drawRoom(tc), MIN_WIDTH);
      const requested = tc.draw(gs.floats({ minValue: -500, maxValue: 5000 }));
      const resized = resizePanel(requested, limits);

      expect(resized.wide).toBe(false);
      expect(shownPanelWidth(resized, limits)).toBe(resized.width);
    }, { testCases: 200 });
  });

  test("a stored width round-trips and anything else falls back", () => {
    hegel.test((tc) => {
      const state = { width: tc.draw(gs.integers({ minValue: 0, maxValue: 5000 })), wide: tc.draw(gs.booleans()) };
      const fallback = tc.draw(gs.integers({ minValue: 300, maxValue: 900 }));
      const garbage = tc.draw(gs.text({ maxSize: 12 }));

      expect(readPanelWidth(writePanelWidth(state), fallback)).toEqual(state);
      expect(readPanelWidth(null, fallback)).toEqual({ width: fallback, wide: false });
      if (!garbage.trimStart().startsWith("{")) expect(readPanelWidth(garbage, fallback)).toEqual({ width: fallback, wide: false });
    }, { testCases: 200 });
  });
});
