import type { RefObject } from "react";
import { DIFF_CURSOR_HOST_ATTRIBUTE } from "../../thread/toolChange/diffCursor";

/** Focus the diff's line cursor inside `section`; false if none yet. */
export function resumeLineCursor(section: HTMLElement): boolean {
  const cursor = section.querySelector<HTMLElement>(
    `[${DIFF_CURSOR_HOST_ATTRIBUTE}]`
  );
  cursor?.focus({ preventScroll: true });
  return !!cursor;
}

/** The line cursor keeps the keys once a remounted diff has rendered. */
export function resumeLineCursorSoon(section: RefObject<HTMLElement | null>) {
  requestAnimationFrame(() => {
    if (section.current) resumeLineCursor(section.current);
  });
}
