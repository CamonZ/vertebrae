import { useUIStore } from "../stores/uiStore";
import { useCallback, useEffect, useRef } from "react";

/** Mark a container whose focused content handles Escape itself. */
export const OWNS_ESCAPE_ATTRIBUTE = "data-owns-escape";
const OWNS_ESCAPE_SELECTOR = `[${OWNS_ESCAPE_ATTRIBUTE}]`;
const ESCAPE_CLAIM_SELECTOR = "[data-escape-claim]";

interface UseGlassPanelOptions {
  /** Stable identifier for this panel (e.g. "chat", "task-detail"). */
  id: string;
  /** Whether the panel is currently shown. Registration follows this. */
  isOpen: boolean;
  /** Close the panel. Invoked when Escape lands on the focused panel. */
  onClose: () => void;
  /**
   * Return `false` to decline an Escape (e.g. while an inline edit is open, so
   * its own Escape-to-cancel wins instead of closing the whole panel).
   * Defaults to always handling Escape.
   */
  shouldHandleEscape?: () => boolean;
}

interface UseGlassPanelResult {
  /** True when this is the focused (topmost) open panel. */
  isFocused: boolean;
  /** Spread onto the panel root so interacting with it makes it focused. */
  focusProps: {
    onMouseDownCapture: () => void;
    onFocusCapture: () => void;
  };
}

/**
 * Wire a floating glass panel into the shared focus model so a single Escape
 * closes whichever panel the user is working in. The focused panel is the most
 * recently opened or clicked; only it arms an Escape handler, so the keypress
 * never crosses over to a different open panel.
 *
 * Registration is tied to `isOpen` AND component lifetime: the cleanup runs on
 * close and on unmount, which is how page-local panels get pruned when their
 * screen navigates away.
 */
export function useGlassPanel({
  id,
  isOpen,
  onClose,
  shouldHandleEscape,
}: UseGlassPanelOptions): UseGlassPanelResult {
  const open = useUIStore((s) => s.openPanel);
  const close = useUIStore((s) => s.closePanel);
  const focus = useUIStore((s) => s.focus);
  const isFocused = useUIStore(
    (s) => s.chrome.stack[s.chrome.stack.length - 1] === id
  );

  // Keep the latest callbacks without re-subscribing the Escape listener.
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const guardRef = useRef(shouldHandleEscape);
  guardRef.current = shouldHandleEscape;

  useEffect(() => {
    if (!isOpen) return;
    open(id);
    return () => {
      close(id);
    };
  }, [id, isOpen, open, close]);

  useEffect(() => {
    if (!isOpen || !isFocused) return;
    // Capture phase: we run before a panel-internal handler (e.g. inline-edit
    // Escape-to-cancel) clears its own state, so our guard can read it.
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      // A modal/dialog owns Escape while it is up.
      if (document.querySelector('[role="dialog"], [aria-modal="true"]'))
        return;
      // UI that handles its own Escape (an inline editor, a chip row) gets it
      // instead of the whole panel closing under the user.
      if (document.activeElement?.closest(OWNS_ESCAPE_SELECTOR)) return;
      // A floating card that claims Escape (the transcript comment card) gets
      // it wherever focus is; this listener runs before the card's own.
      if (document.querySelector(ESCAPE_CLAIM_SELECTOR)) return;
      if (guardRef.current && !guardRef.current()) return;
      event.preventDefault();
      onCloseRef.current();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
    };
  }, [id, isOpen, isFocused]);

  const focusThis = useCallback(() => {
    focus(id);
  }, [focus, id]);

  return {
    isFocused,
    focusProps: {
      onMouseDownCapture: focusThis,
      onFocusCapture: focusThis,
    },
  };
}
