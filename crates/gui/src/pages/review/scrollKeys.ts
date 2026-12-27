import type { KeyboardEvent } from "react";
import { isEditableShortcutTarget } from "../../utils/keyboard";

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

/** A focused button or list row has its own use for these keys. */
const OWN_KEYS = "button, a, nav, [role='separator'], summary";

/**
 * ↑/↓, Page Up/Down and Space scroll the diff from anywhere in the walk: a
 * chunk longer than the view is read without the mouse, or first clicking
 * into the code.
 */
export function scrollDiff(event: KeyboardEvent<HTMLElement>) {
  if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey)
    return;
  const { target } = event;
  if (!(target instanceof HTMLElement) || isEditableShortcutTarget(target))
    return;
  if (target.closest(OWN_KEYS)) return;

  const diff =
    event.currentTarget.querySelector<HTMLElement>(".changes-code-view");
  const top = diff && distance(event, diff.clientHeight);
  if (!top) return;

  event.preventDefault();
  diff.scrollBy({ top });
}
