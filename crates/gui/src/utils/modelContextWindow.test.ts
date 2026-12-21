import { describe, it, expect } from "vitest";
import { formatTokenCount, resolveContextWindow, utilizationLevel } from "./modelContextWindow";

describe("resolveContextWindow", () => {
  it.each<[string | undefined, number | undefined, number | undefined]>([
    ["claude-fable-5-2", 200_000, 1_000_000],
    ["FABLE-5.2", 200_000, 1_000_000],
    ["claude-opus-5-6", 200_000, 1_000_000],
    ["OPUS-5.6", undefined, 1_000_000],
    ["claude-opus-5-5", undefined, 1_000_000],
    ["opus-5.5", undefined, 1_000_000],
    ["claude-opus-4-8", undefined, 1_000_000],
    ["opus-4.8", undefined, 1_000_000],
    ["claude-opus-4-7-20250115", undefined, 1_000_000],
    ["opus-4.7", undefined, 1_000_000],
    ["claude-sonnet-4-6-latest", undefined, 600_000],
    ["claude-haiku-4-5", undefined, 200_000],
    ["claude-sonnet-5-6", 200_000, 1_000_000],
    ["SONNET-5.6", undefined, 1_000_000],
    ["claude-sonnet-5-5", 200_000, 1_000_000],
    ["sonnet-5.5", 200_000, 1_000_000],
    ["CLAUDE-SONNET-5-5", 200_000, 1_000_000],
    ["claude-sonnet-5-5-20261008", 200_000, 1_000_000],
    ["claude-haiku-5-5", 200_000, 1_000_000],
    ["haiku-5.5", 200_000, 1_000_000],
    ["CLAUDE-HAIKU-5-5", 200_000, 1_000_000],
    ["claude-haiku-5-5-20261008", 200_000, 1_000_000],
    ["claude-mystery-9-9", 250_000, 250_000],
    ["claude-mystery-9-9", undefined, undefined],
    [undefined, 200_000, 200_000],
  ])("resolves %s (fallback %s) -> %s", (model, fallback, expected) => {
    expect(resolveContextWindow(model, fallback)).toBe(expected);
  });
});

describe("formatTokenCount & utilizationLevel", () => {
  it("formats token counts across ranges", () => {
    expect([0, 999, 1_000, 142_300, 1_000_000, 10_000_000, 1_500_000, 2_300_000].map(formatTokenCount)).toEqual([
      "0",
      "999",
      "1k",
      "142k",
      "1M",
      "10M",
      "1.5M",
      "2.3M",
    ]);
  });

  it("buckets utilization levels", () => {
    expect(utilizationLevel(0, 1_000_000)).toBe("ok");
    expect(utilizationLevel(699_999, 1_000_000)).toBe("ok");
    expect(utilizationLevel(700_000, 1_000_000)).toBe("warn");
    expect(utilizationLevel(899_999, 1_000_000)).toBe("warn");
    expect(utilizationLevel(900_000, 1_000_000)).toBe("danger");
    expect(utilizationLevel(1_000_000, 1_000_000)).toBe("danger");
    expect(utilizationLevel(100, 0)).toBe("ok");
  });
});
