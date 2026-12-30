/** Space kept between a menu and the edges of the area that would clip it. */
export const MENU_GUTTER_PX = 8;
/** Space between the trigger and its menu; matches `--s-1` in controls.css. */
export const MENU_GAP_PX = 4;

export interface Bounds {
  top: number;
  right: number;
  bottom: number;
  left: number;
}

export type MenuAlign = "start" | "end";

export interface MenuPlacement {
  /** Left edge in viewport coordinates. */
  left: number;
  maxHeight: number;
  /** Open above the trigger instead of below it. */
  up: boolean;
}

export const menuMaxWidth = (area: Bounds) => Math.max(0, area.right - area.left - 2 * MENU_GUTTER_PX);

/**
 * Lines the menu up with its trigger, moving it sideways only as far as it
 * must to stay inside `area`. It opens below unless it doesn't fit there and
 * there is more room above. `menu.height` is its height without a cap.
 */
export function placeMenu({ area, trigger, menu, align }: {
  area: Bounds;
  trigger: Bounds;
  menu: { width: number; height: number };
  align: MenuAlign;
}): MenuPlacement {
  const below = Math.max(0, area.bottom - MENU_GUTTER_PX - (trigger.bottom + MENU_GAP_PX));
  const above = Math.max(0, trigger.top - MENU_GAP_PX - (area.top + MENU_GUTTER_PX));
  const up = menu.height > below && above > below;

  const aligned = align === "start" ? trigger.left : trigger.right - menu.width;
  const rightmost = area.right - MENU_GUTTER_PX - menu.width;
  const left = Math.max(area.left + MENU_GUTTER_PX, Math.min(aligned, rightmost));

  return { left, maxHeight: up ? above : below, up };
}

/** The part of the window in which descendants of `element`'s parent are not clipped. */
export function unclippedArea(element: Element): Bounds {
  const area = { top: 0, right: window.innerWidth, bottom: window.innerHeight, left: 0 };

  for (let ancestor = element.parentElement; ancestor; ancestor = ancestor.parentElement) {
    // The page's own overflow applies to the window, which is already counted.
    if (ancestor === document.body || ancestor === document.documentElement) break;
    const style = getComputedStyle(ancestor);

    if (style.overflowX !== "visible" || style.overflowY !== "visible") {
      const box = ancestor.getBoundingClientRect();
      const top = box.top + ancestor.clientTop;
      const left = box.left + ancestor.clientLeft;
      area.top = Math.max(area.top, top);
      area.left = Math.max(area.left, left);
      area.bottom = Math.min(area.bottom, top + ancestor.clientHeight);
      area.right = Math.min(area.right, left + ancestor.clientWidth);
    }
    // Ancestors of a fixed element don't clip it.
    if (style.position === "fixed") break;
  }
  return area;
}
