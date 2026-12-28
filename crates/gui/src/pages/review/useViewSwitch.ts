import { useEffect, useRef, useState, type RefObject } from "react";
import {
  REVIEW_SWITCH_VIEW,
  REVIEW_SWITCH_VIEW_KEY,
  keyHintText,
} from "../../components/ChatWindow/chatShortcuts";
import type { PaletteItem } from "../../components/CommandPalette/paletteModel";
import {
  contextScope,
  usePaletteScope,
} from "../../components/CommandPalette/paletteScopes";
import { PANE_ENTRY_SELECTOR } from "../../panes/paneAttributes";
import { isPlainKey } from "../../panes/rows";
import { changesCursor } from "../../stores/uiSelectors";
import { isEditableShortcutTarget } from "../../utils/keyboard";
import { cursorKey, focusDiff } from "./lineCursor";

/** The page's two views: what the change is, and its code. */
export type Tab = "explainer" | "changes";

const VIEWS: readonly { tab: Tab; label: string }[] = [
  { tab: "explainer", label: "Go to Explainer" },
  { tab: "changes", label: "Go to Changes" },
];

const OPEN_DIALOG = "[role='dialog'][aria-modal='true']";
/** An open list of choices finds one by its letters. */
const CHOICES =
  "[role='menu'], [role='listbox'], [role='combobox'][aria-expanded='true']";

/** Whether what has the focus takes letters itself. */
const takesLetters = (origin: Element) =>
  isEditableShortcutTarget(origin) || origin.closest(CHOICES) !== null;

/** On the page, or with the focus nowhere, and nothing open over it. */
function isForPage({ target }: KeyboardEvent, page: HTMLElement | null) {
  const isOnPage =
    target === document.body ||
    (target instanceof Node && !!page?.contains(target));
  return isOnPage && !document.querySelector(OPEN_DIALOG);
}

function isSwitchKey(event: KeyboardEvent, page: HTMLElement | null) {
  if (event.key !== REVIEW_SWITCH_VIEW_KEY || !isPlainKey(event)) return false;
  if (event.repeat || event.isComposing) return false;

  const origin = event.composedPath()[0];
  return (
    origin instanceof Element && !takesLetters(origin) && isForPage(event, page)
  );
}

/**
 * Gives the keys to the view on the page, or to the page while that loads.
 * False when something inside the view has them already.
 */
function focusView(page: HTMLElement | null) {
  const view = page?.querySelector<HTMLElement>(PANE_ENTRY_SELECTOR);
  if (!view?.contains(document.activeElement))
    (view ?? page)?.focus({ preventScroll: true });
  return document.activeElement === view;
}

/**
 * Which view the page is on, and the ways to the other: the tabs, a key and
 * the command palette. The view that opens takes the keys, however it opened.
 */
export function useViewSwitch({
  reviewId,
  page,
  enabled,
  onLeaveCode,
}: {
  reviewId: string;
  page: RefObject<HTMLElement | null>;
  /** Whether there are two views to switch between. */
  enabled: boolean;
  /** Called while the code is still drawn. */
  onLeaveCode: () => void;
}) {
  const [view, setView] = useState<{ tab: Tab; isReturn: boolean }>({
    tab: "explainer",
    isReturn: false,
  });
  const { tab } = view;

  const focusReturned = () => {
    const isOnView = focusView(page.current);
    // Lines were being picked: their keys go on from the line.
    if (isOnView && page.current && changesCursor(cursorKey(reviewId)))
      focusDiff(page.current);
  };
  /** Back to a view as it was left. */
  const switchTo = (next: Tab) => {
    if (next === tab) {
      focusView(page.current);
      return;
    }
    if (tab === "changes") onLeaveCode();
    setView({ tab: next, isReturn: true });
  };
  /** To the code, at a place the caller goes to. */
  const showCode = () => {
    setView((shown) =>
      shown.tab === "changes" ? shown : { tab: "changes", isReturn: false }
    );
  };

  const latest = useRef({ focusReturned, switchTo, tab });
  latest.current = { focusReturned, switchTo, tab };

  const focused = useRef(view);
  useEffect(() => {
    if (focused.current === view) return;
    focused.current = view;
    if (view.isReturn) latest.current.focusReturned();
    else focusView(page.current);
  }, [view, page]);

  useEffect(() => {
    if (!enabled) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (!isSwitchKey(event, page.current)) return;
      event.preventDefault();
      event.stopPropagation();
      const { switchTo: go, tab: from } = latest.current;
      go(from === "explainer" ? "changes" : "explainer");
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
    };
  }, [enabled, page]);

  usePaletteScope(page, () => {
    if (!enabled) return [];
    const items = VIEWS.map(
      ({ tab: to, label }): PaletteItem => ({
        id: `review-${to}`,
        scope: "review",
        label,
        keywords: "switch view tab code diff story",
        // The key leads to the other view, never to the one on screen.
        ...(to !== tab && { access: { key: keyHintText(REVIEW_SWITCH_VIEW) } }),
        run: () => {
          switchTo(to);
        },
      })
    );
    return [contextScope("review", items)];
  });

  return { tab, switchTo, showCode };
}
