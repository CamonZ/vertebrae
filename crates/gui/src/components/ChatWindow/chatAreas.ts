import type { FocusEvent } from "react";

const COMPOSER_SELECTOR = '[data-testid="local-chat-composer"]';

/**
 * Marks the shown section of a chat's side column: Changes, Discussions or
 * Background tasks.
 */
export const CHAT_AREA_ATTRIBUTE = "data-chat-area";

/**
 * Focus entering a side section's list from outside (a section switch or a
 * pane move) lands on its first row, so ↑/↓ move through the list at once.
 */
export function enterFirstRow(
  event: FocusEvent<HTMLElement>,
  rowSelector: string
) {
  const section = event.currentTarget;
  const from = event.relatedTarget;
  if (
    event.target !== section ||
    (from instanceof Node && section.contains(from))
  )
    return;
  section
    .querySelector<HTMLElement>(rowSelector)
    ?.focus({ preventScroll: true });
}

const TRANSCRIPT_SELECTOR = "[data-transcript-viewport]";

/** Focus the composer of the pane holding `from`. */
export function focusPaneComposer(from: Element | null): boolean {
  const composer = from
    ?.closest("[data-pane-id]")
    ?.querySelector<HTMLElement>(COMPOSER_SELECTOR);
  if (!composer) return false;
  composer.focus({ preventScroll: true });
  return document.activeElement === composer;
}

function paneOf(from: Element | null): Element | null {
  return from?.closest("[data-pane-id]") ?? null;
}

/** Focus the transcript caret of the pane holding `from`. */
export function focusPaneTranscript(from: Element | null): boolean {
  const transcript =
    paneOf(from)?.querySelector<HTMLElement>(TRANSCRIPT_SELECTOR);
  if (!transcript) return false;
  // Focused by the mouse: refocus so the caret starts.
  if (document.activeElement === transcript) transcript.blur();
  transcript.focus({ preventScroll: true });
  return document.activeElement === transcript;
}
