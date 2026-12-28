import type { KeyboardEvent } from "react";
import { isEditableShortcutTarget } from "../../../utils/keyboard";
import {
  CHANGED_FILE_LIST_KEYS,
  CHANGES_REVIEW_KEY,
  CHANGES_THREAD_STEP_CODES,
  CHANGES_VIEWED_KEY,
} from "../chatShortcuts";

/** What a walked diff's keys do. */
export interface ChangesKeyActions {
  fileList: HTMLElement | null;
  /** r: open or close the Review rail; null without a linked PR. */
  toggleReview: (() => void) | null;
  /** [ and ]: the previous or next GitHub thread, from the focused one. */
  stepThread: ((origin: HTMLElement, direction: -1 | 1) => void) | null;
  /**
   * The hunk walk: ⌥↑/↓ and ⌥⇧↑/↓ move between its
   * hunks and groups (files, or a story's chapters), and v marks the hunk
   * reviewed, the line cursor's included (they mean the same there: next
   * hunk, next group, done).
   */
  walk: {
    move(direction: -1 | 1): void;
    moveGroup(direction: -1 | 1): void;
    toggleReviewed(): void;
  };
}

/**
 * The review diff's keys, handled in the capture phase so they beat the
 * diff: ⌥↑/↓, ⌥⇧↑/↓ and v for the walk's hunks, files and reviewed marks,
 * ↑/↓ in the file list, r for the Review rail, [ and ] between GitHub
 * threads.
 */
export function handleChangesKeyDown(
  event: KeyboardEvent<HTMLElement>,
  actions: ChangesKeyActions
) {
  const origin = event.nativeEvent.composedPath()[0];
  if (
    event.defaultPrevented ||
    event.nativeEvent.isComposing ||
    !(origin instanceof HTMLElement) ||
    !event.nativeEvent.composedPath().includes(event.currentTarget) ||
    origin.closest('[role="combobox"][aria-expanded="true"]') ||
    document.querySelector('[role="dialog"][aria-modal="true"]')
  )
    return;
  const handled = (run: () => void) => {
    event.preventDefault();
    event.stopPropagation();
    if (!event.repeat) run();
  };

  if (isEditableShortcutTarget(origin)) return;

  const vertical = event.key === "ArrowUp" || event.key === "ArrowDown";
  const direction = event.key === "ArrowDown" ? 1 : -1;
  const { walk } = actions;
  if (vertical && event.altKey && !event.metaKey && !event.ctrlKey) {
    handled(() =>
      { if (event.shiftKey) walk.moveGroup(direction); else walk.move(direction); }
    );
    return;
  }
  if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
  if (event.key === CHANGES_VIEWED_KEY) {
    handled(walk.toggleReviewed);
    return;
  }

  const step = CHANGES_THREAD_STEP_CODES[event.code];
  if (step && actions.stepThread) {
    const { stepThread } = actions;
    handled(() => { stepThread(origin, step); });
    return;
  }
  if (event.key === CHANGES_REVIEW_KEY && actions.toggleReview) {
    handled(actions.toggleReview);
    return;
  }

  const list = actions.fileList;
  if (list?.contains(origin) && vertical) {
    event.preventDefault();
    event.stopPropagation();
    const rows = Array.from(list.querySelectorAll("button"));
    const index = rows.findIndex((row) => row.contains(origin));
    rows[
      index +
        CHANGED_FILE_LIST_KEYS.directions[event.key as "ArrowUp" | "ArrowDown"]
    ]?.focus();
    return;
  }
}
