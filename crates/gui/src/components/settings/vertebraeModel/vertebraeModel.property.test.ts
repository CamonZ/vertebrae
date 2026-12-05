/**
 * Properties of the model section's pure helpers, against oracles written
 * from the contract: the section shows bytes truthfully (no 100% before the
 * last byte).
 */
import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { describeModelStatus, downloadedPercent } from "./vertebraeModel";

describe("vertebrae model section", () => {
  test("download percent rises with the bytes and reaches 100 only when complete", () =>
    hegel.test(
      (tc) => {
        const total = tc.draw(gs.integers({ minValue: 1, maxValue: 2e9 }));
        const a = tc.draw(gs.integers({ minValue: 0, maxValue: total }));
        const b = tc.draw(gs.integers({ minValue: a, maxValue: total }));
        const [pa, pb] = [
          downloadedPercent(a, total),
          downloadedPercent(b, total),
        ];
        expect(pa).toBeLessThanOrEqual(pb);
        expect(Number.isInteger(pb)).toBe(true);
        expect(pb === 100).toBe(b === total);
        expect(pa === 0).toBe(a * 100 < total);
        const view = describeModelStatus(
          { state: "downloading", downloaded_bytes: b, total_bytes: total },
          total
        );
        expect(view.percent).toBe(pb);
        expect(view.label).toBe(`Downloading · ${pb}%`);
      },
      { testCases: 300 }
    ));

  test("every state names itself and only downloads carry a percent", () => {
    const states = [
      { state: "not_downloaded" },
      { state: "checking" },
      { state: "ready", directory: "/m", source: "download" },
      { state: "failed", reason: "heads.safetensors is missing" },
    ] as const;
    const views = states.map((s) => describeModelStatus(s, 1_108_233_052));
    expect(views.map((v) => [v.label, v.detail, v.percent])).toEqual([
      ["Not downloaded", "1.1 GB from Hugging Face", null],
      [
        "Checking files",
        "Comparing the files with their expected checksums",
        null,
      ],
      ["Ready", "/m", null],
      ["Failed", "heads.safetensors is missing", null],
    ]);
  });
});
