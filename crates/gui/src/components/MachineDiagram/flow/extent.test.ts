import { describe, expect, it } from "vitest";
import { framedBy, runWithin } from "./extent";

const box = (x0: number, y0: number, x1: number, y1: number) => ({
  x0,
  y0,
  x1,
  y1,
});

describe("framedBy", () => {
  const own = [box(0, 0, 100, 50)];

  it("keeps every inner rail that leaves the others clear", () => {
    const low = [box(10, 80, 90, 80)];
    const lower = [box(10, 120, 90, 120)];
    expect(framedBy(own, [low, lower], [])).toEqual([...own, ...low, ...lower]);
  });

  it("drops only the rail that would cover an outside part", () => {
    const low = [box(10, 80, 90, 80)];
    const far = [box(10, 300, 90, 300)];
    const outside = [box(0, 250, 100, 280)];
    expect(framedBy(own, [low, far], outside)).toEqual([...own, ...low]);
  });

  it("frames nothing without parts", () => {
    expect(framedBy([], [[box(0, 0, 1, 1)]], [])).toEqual([]);
  });
});

describe("runWithin", () => {
  it("clips a leaving rail to the region's span", () => {
    const points: [number, number][] = [
      [50, 40],
      [50, 120],
      [300, 120],
      [300, 60],
    ];
    expect(runWithin(points, 0, 100)).toEqual([
      box(50, 40, 50, 120),
      box(50, 120, 100, 120),
    ]);
  });

  it("is empty for a rail wholly outside the span", () => {
    expect(
      runWithin(
        [
          [200, 0],
          [300, 0],
        ],
        0,
        100
      )
    ).toEqual([]);
  });
});
