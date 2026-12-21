import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { test } from "vitest";
import { readTransform } from "./usePanZoom";

const MIN = 0.04;
const MAX = 2.4;

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

const near = (a: number, b: number) => Math.abs(a - b) < 1e-6;

const scene = gs.composite((tc) => {
  const size = (minValue: number, maxValue: number) => tc.draw(gs.integers({ minValue, maxValue }));

  return {
    width: size(400, 3000),
    height: size(400, 2000),
    box: { x: size(-5000, 50000), y: size(-5000, 50000), w: size(1, 1700), h: size(1, 20000) },
  };
});

const onScreen = ({ width, height, box }: { width: number; height: number; box: { x: number; y: number; w: number; h: number } }) => {
  const t = readTransform(width, height, box, MIN, MAX);
  if (!t) throw new Error("a visible viewport and a non-empty box can always be read");

  return {
    scale: t.s,
    left: box.x * t.s + t.x,
    right: (box.x + box.w) * t.s + t.x,
    top: box.y * t.s + t.y,
    bottom: (box.y + box.h) * t.s + t.y,
  };
};

test("a box is read at its full width, so reading it only takes moving down", () => {
  hegel.test((tc) => {
    const drawn = tc.draw(scene);
    const { scale, left, right } = onScreen(drawn);

    check(near(left, drawn.width - right), "the box is not centred across the viewport");
    check(scale >= MIN && scale <= 1, "the scale leaves its limits");
    check(scale === MIN || (left >= 0 && right <= drawn.width), "the box overflows sideways");
  });
});

test("a tall box starts at its top and a short one is centred", () => {
  hegel.test((tc) => {
    const drawn = tc.draw(scene);
    const { top, bottom } = onScreen(drawn);

    check(top >= 0 && top <= drawn.height / 2, "the top of the box is out of sight");
    check(bottom > drawn.height || near(top, drawn.height - bottom) || top <= 60, "a short box is not centred");
  });
});

test("a box wider than a column is read from its left edge as one column", () => {
  hegel.test((tc) => {
    const drawn = tc.draw(scene);
    const column = { ...drawn, box: { ...drawn.box, w: 1700 } };
    const wide = { ...drawn, box: { ...drawn.box, w: 1700 + tc.draw(gs.integers({ minValue: 1, maxValue: 20000 })) } };

    check(onScreen(wide).scale === onScreen(column).scale, "a wide box is read smaller than a column");
    check(near(onScreen(wide).left, 24), "a wide box is not read from its left edge");
  });
});

test("the height of a box never changes the scale it is read at", () => {
  hegel.test((tc) => {
    const drawn = tc.draw(scene);
    const taller = { ...drawn, box: { ...drawn.box, h: drawn.box.h * 10 } };

    check(onScreen(drawn).scale === onScreen(taller).scale, "a taller box is read at another scale");
  });
});
