import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { expect, test } from "vitest";
import { formatElapsed } from "./formatDuration";

const UNIT_MS: Record<string, number> = { m: 60_000, h: 3_600_000, d: 86_400_000 };

test("elapsed time is the largest whole unit that fits", () => {
  hegel.test((tc) => {
    const elapsed = tc.draw(gs.integers({ minValue: -60_000, maxValue: 40 * 86_400_000 }));
    const text = formatElapsed(elapsed);
    if (text === "<1m") {
      expect(elapsed).toBeLessThan(60_000);
      return;
    }

    const unit = UNIT_MS[text.slice(-1)] ?? 0;
    const count = Number(text.slice(0, -1));
    const larger = Object.values(UNIT_MS).filter((size) => size > unit);

    expect(count).toBe(Math.floor(elapsed / unit));
    expect(larger.every((size) => elapsed < size)).toBe(true);
  }, { testCases: 400 });
});
