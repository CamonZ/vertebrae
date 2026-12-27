import type { KeyboardEvent } from "react";
import { isEditableShortcutTarget } from "../../utils/keyboard";
import { DIFF_CURSOR_HOST_ATTRIBUTE } from "../../components/thread/toolChange/diffCursor";

const LINE = 40;
/** Leaves the last lines read in view. */
const PAGE = 0.9;

function distance({ key, shiftKey }: KeyboardEvent, height: number) {
  switch (key) {
    case "ArrowDown":
      return LINE;
    case "ArrowUp":
      return -LINE;
    case "PageDown":
      return height * PAGE;
    case "PageUp":
      return -height * PAGE;
    case " ":
      return height * PAGE * (shiftKey ? -1 : 1);
    default:
      return null;
  }
}

const DIFF = `[${DIFF_CURSOR_HOST_ATTRIBUTE}]`;
const DISCUSSION = ".selection-mini-thread";

/** On the diff or in a discussion, which have line keys of their own. */
export const hasLineKeys = (target: EventTarget) =>
  target instanceof Element &&
  target.closest(`${DIFF}, ${DISCUSSION}`) !== null;

/** A focused button, list row or discussion has its own use for these keys. */
const OWN_KEYS = `button, a, nav, [role='separator'], summary, ${DISCUSSION}`;

function hasOwnUse(target: HTMLElement, key: string) {
  if (isEditableShortcutTarget(target) || target.closest(OWN_KEYS)) return true;
  // In the diff ↑/↓ and the pages move the line cursor, which scrolls along.
  return key !== " " && hasLineKeys(target);
}

/**
 * ↑/↓, Page Up/Down and Space scroll the diff from the walk: a chunk longer
 * than the view is read without the mouse, or first clicking into the code.
 */
export function scrollDiff(event: KeyboardEvent<HTMLElement>) {
  if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey)
    return;
  const { target } = event;
  if (!(target instanceof HTMLElement) || hasOwnUse(target, event.key)) return;

  const diff =
    event.currentTarget.querySelector<HTMLElement>(".changes-code-view");
  const top = diff && distance(event, diff.clientHeight);
  if (!top) return;

  event.preventDefault();
  diff.scrollBy({ top });
}
