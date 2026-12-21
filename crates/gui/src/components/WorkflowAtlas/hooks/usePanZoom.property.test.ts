import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { test } from "vitest";
import { frameTransform } from "./usePanZoom";

const MIN = 0.04;
const MAX = 1;
const PAD = 220;

const near = (a: number, b: number) => Math.abs(a - b) < 1e-6;

test("framing a box centres it and keeps it inside the viewport unless the zoom floor is reached", () => {
  hegel.test((tc) => {
    const viewport = tc.draw(gs.integers({ minValue: 400, maxValue: 3000 }));
    const height = tc.draw(gs.integers({ minValue: 400, maxValue: 2000 }));
    const box = {
      x: tc.draw(gs.integers({ minValue: -5000, maxValue: 50000 })),
      y: tc.draw(gs.integers({ minValue: -5000, maxValue: 50000 })),
      w: tc.draw(gs.integers({ minValue: 1, maxValue: 20000 })),
      h: tc.draw(gs.integers({ minValue: 1, maxValue: 20000 })),
    };

    const t = frameTransform(viewport, height, box, MIN, MAX, PAD);
    if (!t) throw new Error("a visible viewport and a non-empty box always frame");

    const centreX = (box.x + box.w / 2) * t.s + t.x;
    const centreY = (box.y + box.h / 2) * t.s + t.y;
    if (!near(centreX, viewport / 2) || !near(centreY, height / 2)) throw new Error("the box is not centred");

    if (t.s < MIN || t.s > MAX) throw new Error("the scale leaves its limits");

    const fits = box.w * t.s <= viewport - PAD + 1e-6 && box.h * t.s <= height - PAD + 1e-6;
    if (!fits && t.s !== MIN) throw new Error("the box overflows while it could still zoom out");
  });
});
