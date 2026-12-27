import type { KeyboardEvent } from "react";
import { isEditableShortcutTarget } from "../../../utils/keyboard";
import { DIFF_CURSOR_HOST_ATTRIBUTE } from "../../thread/toolChange/diffCursor";
import {
  CHANGED_FILE_LIST_KEYS,
  CHANGES_REVIEW_KEY,
  CHANGES_THREAD_STEP_CODES,
  CHANGES_VIEWED_KEY,
} from "../chatShortcuts";

/** What Changes' keys do. */
export interface ChangesKeyActions {
  /** A dialog (unsaved changes) owns the keys. */
  blocked: boolean;
  /** ⌘S: save the active document, when one is editable; null without documents. */
  save: (() => void) | null;
  /** /: find a file in the palette; null without one to open. */
  findFile: ((origin: HTMLElement) => void) | null;
  /** ⌥⇧↑/↓ outside a walk; null where there is always one. */
  moveFile: ((direction: -1 | 1) => void) | null;
  /** ⇧V; null without viewed marks. */
  unviewLast: (() => void) | null;
  fileList: HTMLElement | null;
  /** v: toggle the active file's viewed mark; null without a file. */
  toggleViewed: (() => void) | null;
  /** r: open or close the Review rail; null without a linked PR. */
  toggleReview: (() => void) | null;
  /** [ and ]: the previous or next GitHub thread, from the focused one. */
  stepThread: ((origin: HTMLElement, direction: -1 | 1) => void) | null;
  /**
   * The hunk walk, when Changes is walked: ⌥↑/↓ and ⌥⇧↑/↓ move between its
   * hunks and groups (files, or a story's chapters), and v marks the hunk
   * reviewed, the line cursor's included (they mean the same there: next
   * hunk, next group, done).
   */
  walk: {
    move(direction: -1 | 1): void;
    moveGroup(direction: -1 | 1): void;
    toggleReviewed(): void;
  } | null;
}

/**
 * Changes' keys, handled in the capture phase so they beat the diff and
 * editors: ⌘S, / to find a file, ⌥⇧↑/↓ between file headings, ⇧V to
 * unmark the last viewed file, ↑/↓ in the file list, v to mark viewed,
 * r for the Review rail, [ and ] between GitHub threads. A hunk walk
 * takes ⌥↑/↓, ⌥⇧↑/↓ and v for its own hunks, files and reviewed marks.
 */
export function handleChangesKeyDown(
  event: KeyboardEvent<HTMLElement>,
  actions: ChangesKeyActions
) {
  if (
    actions.save &&
    !actions.blocked &&
    (event.metaKey || event.ctrlKey) &&
    !event.altKey &&
    event.key.toLowerCase() === "s"
  ) {
    event.preventDefault();
    actions.save();
    return;
  }
  const origin = event.nativeEvent.composedPath()[0];
  if (
    actions.blocked ||
    event.defaultPrevented ||
    event.nativeEvent.isComposing ||
    !(origin instanceof HTMLElement) ||
    !event.nativeEvent.composedPath().includes(event.currentTarget) ||
    origin.closest('[role="combobox"][aria-expanded="true"]') ||
    document.querySelector('[role="dialog"][aria-modal="true"]')
  )
    return;
  const typing = isEditableShortcutTarget(origin);
  const handled = (run: () => void) => {
    event.preventDefault();
    event.stopPropagation();
    if (!event.repeat) run();
  };

  // / outside text fields: the palette with the changed files first.
  const { findFile, moveFile, unviewLast } = actions;
  if (
    findFile &&
    event.key === "/" &&
    !typing &&
    !event.metaKey &&
    !event.ctrlKey &&
    !event.altKey
  ) {
    handled(() => { findFile(origin); });
    return;
  }
  if (typing) return;

  const inDiffCursor = !!origin.closest(`[${DIFF_CURSOR_HOST_ATTRIBUTE}=""]`);
  const vertical = event.key === "ArrowUp" || event.key === "ArrowDown";
  const direction = event.key === "ArrowDown" ? 1 : -1;
  const { walk } = actions;
  if (walk && vertical && event.altKey && !event.metaKey && !event.ctrlKey) {
    handled(() =>
      { if (event.shiftKey) walk.moveGroup(direction); else walk.move(direction); }
    );
    return;
  }
  // ⌥⇧↑/↓ outside the diff: previous/next file heading. The diff's own
  // headings and lines move the line cursor instead.
  if (
    moveFile &&
    vertical &&
    event.altKey &&
    event.shiftKey &&
    !event.metaKey &&
    !event.ctrlKey &&
    !inDiffCursor
  ) {
    event.preventDefault();
    event.stopPropagation();
    moveFile(direction);
    return;
  }
  // ⇧V anywhere in Changes, the diff included: unmark the last viewed file.
  if (
    unviewLast &&
    event.key.toLowerCase() === CHANGES_VIEWED_KEY &&
    event.shiftKey &&
    !event.metaKey &&
    !event.ctrlKey &&
    !event.altKey
  ) {
    handled(unviewLast);
    return;
  }
  if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
  if (walk && event.key === CHANGES_VIEWED_KEY) {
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

  // v outside the diff marks the active file; the diff handles its own.
  if (event.key === CHANGES_VIEWED_KEY && !inDiffCursor && actions.toggleViewed)
    handled(actions.toggleViewed);
}
