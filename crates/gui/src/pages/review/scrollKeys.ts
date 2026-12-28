import type { KeyboardEvent } from "react";
import { isEditableShortcutTarget } from "../../utils/keyboard";
import { DIFF_CURSOR_HOST_ATTRIBUTE } from "../../components/thread/toolChange/diffCursor";

/** Leaves the last lines read in view. */
const PAGE = 0.9;

function pagesOf({ key, shiftKey }: KeyboardEvent) {
  switch (key) {
    case "PageDown":
      return PAGE;
    case "PageUp":
      return -PAGE;
    case " ":
      return shiftKey ? -PAGE : PAGE;
    default:
      return null;
  }
}

export const DIFF = `[${DIFF_CURSOR_HOST_ATTRIBUTE}]`;
const DISCUSSION = ".selection-mini-thread";

/** On the diff or in a discussion, which have line keys of their own. */
export const hasLineKeys = (target: EventTarget) =>
  target instanceof Element &&
  target.closest(`${DIFF}, ${DISCUSSION}`) !== null;

/** A focused button, list row or discussion has its own use for these keys. */
const OWN_KEYS = `button, a, nav, [role='separator'], summary, ${DISCUSSION}`;

function hasOwnUse(target: HTMLElement, key: string) {
  if (isEditableShortcutTarget(target) || target.closest(OWN_KEYS)) return true;
  // The diff pages with its line cursor. What is drawn in it leaves Space to the page.
  return target.matches(DIFF) || (key !== " " && hasLineKeys(target));
}

/** Page Up/Down and Space scroll the diff from what is around it, or drawn in it. */
export function scrollDiff(event: KeyboardEvent<HTMLElement>) {
  if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey)
    return;
  const { target } = event;
  if (!(target instanceof HTMLElement) || hasOwnUse(target, event.key)) return;

  const diff =
    event.currentTarget.querySelector<HTMLElement>(".changes-code-view");
  const pages = pagesOf(event);
  if (!diff || pages === null) return;

  event.preventDefault();
  diff.scrollBy({ top: diff.clientHeight * pages });
}
