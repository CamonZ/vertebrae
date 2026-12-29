import { describe, expect, it } from "vitest";
import { GRAIN_FLOATS, MOST_GRAINS, strokePoints, WordFlights, type Place } from "./flights";
import { seededRandom } from "./tuning";

const PLACE: Place = { x: 10, y: 20, width: 50, height: 24 };
const ENDS = Array.from({ length: 40 }, (_, at) => ({ x: at, y: 12 }));
const from = () => ({ x: 200, y: 120 });

function flights() { return new WordFlights(seededRandom(1)); }
const write = (all: WordFlights) => {
  const buffer = new Float32Array(MOST_GRAINS * GRAIN_FLOATS);
  return [...buffer.slice(0, all.write(buffer) * GRAIN_FLOATS)];
};

describe("grains on their way to a word", () => {
  it("become text once and are gone", () => {
    const all = flights();
    all.launch(1, 5, PLACE, ENDS, from);
    expect(all.shown(1, 5)).toBe(0);
    expect(all.shown(1, 5.75)).toBeGreaterThan(0);
    expect(all.land(5.9)).toEqual([]);
    expect(all.shown(1, 6)).toBe(1);
    expect(all.land(7)).toEqual([1]);
    expect(write(all)).toEqual([]);
    expect(all.shown(1, 7)).toBe(1);
  });

  it("follow their word when the text is laid out again", () => {
    const all = flights();
    all.launch(1, 0, PLACE, ENDS, from);
    const before = write(all);
    expect(all.changed).toBe(false);
    all.move(1, { ...PLACE });
    expect(all.changed).toBe(false);
    all.move(1, { ...PLACE, x: 15, y: 44 });
    const after = write(all);
    expect((after[4] ?? 0) - (before[4] ?? 0)).toBe(5);
    expect((after[5] ?? 0) - (before[5] ?? 0)).toBe(24);
    expect(after[6]).toBe(before[6]);
  });

  it("are the same for the same seed and never too many", () => {
    const run = () => {
      const all = flights();
      for (let word = 0; word < 200; word++) all.launch(word, 0, PLACE, ENDS, from);
      return all;
    };
    expect(run().grains).toBeLessThanOrEqual(MOST_GRAINS);
    expect(write(run())).toEqual(write(run()));
    // A word without grains is text at once.
    expect(run().shown(199, 0)).toBe(1);
  });

  it("stay within the word when its strokes cannot be read", () => {
    const points = strokePoints("también", "14px sans-serif", PLACE, seededRandom(1));
    expect(points.length).toBeGreaterThan(20);
    for (const { x, y } of points) {
      expect(x >= 0 && x <= PLACE.width && y >= 0 && y <= PLACE.height).toBe(true);
    }
  });
});
