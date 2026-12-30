import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { MENU_GAP_PX, MENU_GUTTER_PX, menuMaxWidth, placeMenu } from "./menuPlacement";

test("a menu stays in its area, keeps to its trigger, and flips only for more room", () => {
  hegel.test((tc) => {
    const int = (minValue: number, maxValue: number) => tc.draw(gs.integers({ minValue, maxValue }));
    const area = { left: int(0, 400), top: int(0, 400), right: 0, bottom: 0 };
    area.right = area.left + int(100, 2000);
    area.bottom = area.top + int(100, 2000);
    const trigger = { left: int(area.left, area.right - 20), top: int(area.top, area.bottom - 20), right: 0, bottom: 0 };
    trigger.right = int(trigger.left + 1, area.right);
    trigger.bottom = int(trigger.top + 1, area.bottom);
    const menu = { width: Math.min(int(20, 1000), menuMaxWidth(area)), height: int(10, 3000) };
    const align = tc.draw(gs.sampledFrom(["start", "end"] as const));

    const placed = placeMenu({ area, trigger, menu, align });
    const right = placed.left + menu.width;
    expect(placed.left).toBeGreaterThanOrEqual(area.left + MENU_GUTTER_PX);
    expect(right).toBeLessThanOrEqual(area.right - MENU_GUTTER_PX);

    // It moves off the requested edge only to end flush with a gutter.
    const aligned = align === "start" ? placed.left === trigger.left : right === trigger.right;
    const flush = placed.left === area.left + MENU_GUTTER_PX || right === area.right - MENU_GUTTER_PX;
    expect(aligned || flush).toBe(true);

    const roomBelow = Math.max(0, area.bottom - trigger.bottom - MENU_GAP_PX - MENU_GUTTER_PX);
    const roomAbove = Math.max(0, trigger.top - area.top - MENU_GAP_PX - MENU_GUTTER_PX);
    expect(placed.maxHeight).toBe(placed.up ? roomAbove : roomBelow);
    if (placed.up) expect(roomAbove).toBeGreaterThan(roomBelow);
    else expect(roomBelow >= menu.height || roomBelow >= roomAbove).toBe(true);
    if (menu.height <= roomBelow) expect(placed.up).toBe(false);
  });
});
