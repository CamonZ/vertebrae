import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import {
  DEFAULT_HISTORY_WIDTH, HISTORY_WIDTH_STORAGE_KEY, MAX_HISTORY_WIDTH, MIN_CHAT_PANE_WIDTH,
  MIN_HISTORY_WIDTH, clampHistoryWidth, clampHistoryWidthForLayout, maxHistoryWidthForLayout, useChatHistoryPanelLayout,
} from "./useChatHistoryPanelLayout";

describe("useChatHistoryPanelLayout", () => {
  beforeEach(() => { localStorage.clear(); });

  it("defaults, persists across remounts, isolates storage key, and clamps invalid stored/programmatic widths", () => {
    localStorage.setItem("chat-window-manager-width", "500");
    const first = renderHook(() => useChatHistoryPanelLayout());
    expect(first.result.current.historyWidth).toBe(DEFAULT_HISTORY_WIDTH);
    act(() => { first.result.current.resizeHistoryWidth(560); });
    expect(localStorage.getItem(HISTORY_WIDTH_STORAGE_KEY)).toBe("560");
    expect(localStorage.getItem("chat-window-manager-width")).toBe("500");
    first.unmount();

    const second = renderHook(() => useChatHistoryPanelLayout());
    expect(second.result.current.historyWidth).toBe(560);
    for (const [val, expected] of [[Number.NaN, DEFAULT_HISTORY_WIDTH], [-1, MIN_HISTORY_WIDTH], [Number.POSITIVE_INFINITY, DEFAULT_HISTORY_WIDTH]] as const) {
      act(() => { second.result.current.resizeHistoryWidth(val); });
      expect(second.result.current.historyWidth).toBe(expected);
    }
    second.unmount();

    for (const [stored, expected] of [["100", MIN_HISTORY_WIDTH], ["999", MAX_HISTORY_WIDTH], ["not-a-width", DEFAULT_HISTORY_WIDTH], ["Infinity", DEFAULT_HISTORY_WIDTH]] as const) {
      localStorage.setItem(HISTORY_WIDTH_STORAGE_KEY, stored);
      const { result, unmount } = renderHook(() => useChatHistoryPanelLayout());
      expect(result.current.historyWidth).toBe(expected);
      unmount();
    }
  });

  it("enforces layout bounds, monotonicity, idempotence, and malformed dimension safety", () => {
    expect([maxHistoryWidthForLayout(1040), maxHistoryWidthForLayout(672), maxHistoryWidthForLayout(500)]).toEqual([MAX_HISTORY_WIDTH, 312, MIN_HISTORY_WIDTH]);
    expect([clampHistoryWidthForLayout(400, 700), clampHistoryWidthForLayout(200, 1200)]).toEqual([340, MIN_HISTORY_WIDTH]);

    const requested = [
      Number.NaN, Number.NEGATIVE_INFINITY, Number.POSITIVE_INFINITY, -Number.MAX_VALUE, -1, 0, 0.5,
      ...[MIN_HISTORY_WIDTH, MAX_HISTORY_WIDTH].flatMap((b) => [b - 1, b - 0.5, b, b + 0.5, b + 1]),
      ...Array.from({ length: 33 }, (_, i) => i * 47.25), Number.MAX_VALUE,
    ];
    for (const r of requested) {
      const w = clampHistoryWidth(r);
      expect(Number.isFinite(w), `requested=${String(r)}`).toBe(true);
      expect(w).toBeGreaterThanOrEqual(MIN_HISTORY_WIDTH);
      expect(w).toBeLessThanOrEqual(MAX_HISTORY_WIDTH);
      expect(clampHistoryWidth(w)).toBe(w);
    }

    const paneSpace = MIN_CHAT_PANE_WIDTH;
    const panelWidths = [
      0, paneSpace - 1,
      ...[MIN_HISTORY_WIDTH, MAX_HISTORY_WIDTH].flatMap((b) => [paneSpace + b - 0.5, paneSpace + b, paneSpace + b + 0.5]),
      ...Array.from({ length: 17 }, (_, i) => i * 173.5), Number.MAX_VALUE,
    ].sort((a, b) => a - b);
    const finite = requested.filter(Number.isFinite).sort((a, b) => a - b);

    for (const pw of panelWidths) {
      let prev = MIN_HISTORY_WIDTH;
      for (const r of finite) {
        const w = clampHistoryWidthForLayout(r, pw);
        const ctx = `requested=${String(r)}, panel=${String(pw)}`;
        expect(Number.isFinite(w), ctx).toBe(true);
        expect(w, ctx).toBeGreaterThanOrEqual(prev);
        expect(w, ctx).toBeLessThanOrEqual(clampHistoryWidth(r));
        expect(clampHistoryWidthForLayout(w, pw), ctx).toBe(w);
        if (pw >= paneSpace + MIN_HISTORY_WIDTH) expect(pw - w, ctx).toBeGreaterThanOrEqual(paneSpace);
        prev = w;
      }
    }
    for (const r of requested) {
      let prev = MIN_HISTORY_WIDTH;
      for (const pw of panelWidths) { const w = clampHistoryWidthForLayout(r, pw); expect(w).toBeGreaterThanOrEqual(prev); prev = w; }
      for (const bad of [Number.NaN, Number.NEGATIVE_INFINITY, Number.POSITIVE_INFINITY, -1]) {
        const w = clampHistoryWidthForLayout(r, bad);
        expect(Number.isFinite(w)).toBe(true);
        expect(w).toBeGreaterThanOrEqual(MIN_HISTORY_WIDTH);
        expect(w).toBeLessThanOrEqual(MAX_HISTORY_WIDTH);
      }
    }
  });
});
