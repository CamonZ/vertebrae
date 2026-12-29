import { useCallback, useEffect, useLayoutEffect, useRef, type KeyboardEvent as ReactKeyboardEvent, type RefObject } from "react";
import { DICTATE_SHORTCUT, matchesExactChatShortcut } from "../components/ChatWindow/chatShortcuts";
import {
  attachDraftField,
  cancelDictation,
  dismissDictationProblem,
  followDraft,
  holdDictation,
  insertTranscript,
  startDictation,
  stopDictation,
  useDictationStore,
  type Recorded,
} from "./dictation";
import type { Draft } from "./drafts";

const selectionOf = ({ selectionStart: start, selectionEnd: end }: HTMLTextAreaElement) => ({ start, end });

const UNRECORDED: Recorded = { from: null, until: null };

/** Marks a comment editor, controls included. */
export const commentEditorProps = { "data-comment-editor": "" } as const;

const EDITABLE = "input, textarea, select, [contenteditable]:not([contenteditable=false])";

const pressesShortcut = (event: KeyboardEvent) =>
  !event.defaultPrevented && !event.isComposing && matchesExactChatShortcut(event, DICTATE_SHORTCUT);

/**
 * If the shortcut was pressed for what is selected, opens its comment editor and
 * dictates into it while the keys are held. An editable field that has focus comes
 * first, also one inside a shadow root. `open` returns null if nothing opened.
 */
export function dictateSelection(event: KeyboardEvent, open: () => Draft | null): boolean {
  const [origin] = event.composedPath();
  if (!pressesShortcut(event) || (origin instanceof Element && origin.closest(EDITABLE))) return false;
  event.preventDefault();
  const draft = event.repeat ? null : open();
  if (draft) holdDictation(draft);
  return true;
}

/** Whether a dialog other than the editor's own should get Escape. */
function dialogOwnsEscape(element: Element | null) {
  return [...document.querySelectorAll('[role="dialog"], [aria-modal="true"]')].some((dialog) => {
    if (element && dialog.contains(element)) return false;
    // A comment editor in the page only covers its own text.
    return !dialog.hasAttribute("data-inline-dialog") || dialog.contains(document.activeElement);
  });
}

/** Lets the user dictate into a draft with its editor. */
export function useDraftDictation(draft: Draft, inputRef: RefObject<HTMLTextAreaElement | null>) {
  const draftId = draft.id;
  const session = useDictationStore((state) => (state.session?.draftId === draftId ? state.session : null));
  const problem = useDictationStore((state) => (state.problem?.draftId === draftId ? state.problem.reason : null));
  const beforeEdit = useRef({ start: 0, end: 0 });

  useLayoutEffect(() => {
    const element = inputRef.current;
    if (!element) return;
    let composing = false;
    // A box that never had focus has no caret of the user's.
    let visited = document.activeElement === element;
    const detach = attachDraftField({
      draftId,
      element,
      region: element.closest("[data-comment-editor]"),
      composing: () => composing,
      selection: () => (visited ? selectionOf(element) : { start: element.value.length, end: element.value.length }),
    });

    const listeners = new AbortController();
    const listen = (type: string, handle: () => void) => {
      element.addEventListener(type, handle, { signal: listeners.signal });
    };
    listen("focus", () => { visited = true; });
    listen("beforeinput", () => { beforeEdit.current = selectionOf(element); });
    listen("compositionstart", () => { composing = true; });
    listen("compositionend", () => {
      composing = false;
      // The composed text may still be on its way to the draft.
      setTimeout(insertTranscript);
    });
    return () => {
      composing = false;
      listeners.abort();
      detach();
    };
  }, [draftId, inputRef]);

  const cancel = useCallback(() => { cancelDictation(draftId); }, [draftId]);

  const inProgress = session !== null;
  useEffect(() => {
    if (!inProgress) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.isComposing || event.defaultPrevented) return;
      if (dialogOwnsEscape(inputRef.current)) return;
      event.preventDefault();
      event.stopPropagation();
      cancel();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => { window.removeEventListener("keydown", onKeyDown, true); };
  }, [inProgress, cancel, inputRef]);

  const start = () => { startDictation(draft); };

  const toggle = () => {
    if (!session) start();
    else if (session.phase !== "transcribing") void stopDictation(session.id);
  };

  const holdToDictate = (event: ReactKeyboardEvent) => {
    if (!pressesShortcut(event.nativeEvent)) return;
    event.preventDefault();
    if (!event.repeat) holdDictation(draft);
  };

  return {
    sessionId: session?.id ?? null,
    phase: session?.phase ?? null,
    preview: session?.preview ?? "",
    recorded: session?.recorded ?? UNRECORDED,
    problem,
    start,
    toggle,
    cancel,
    dismiss: () => { dismissDictationProblem(draftId); },
    holdToDictate,
    /** Call from a control that is about to go away, so its focus is not lost. */
    returnFocus: () => {
      if (document.activeElement instanceof HTMLButtonElement) inputRef.current?.focus();
    },
    /** Call before the draft changes, with the caret behind the edit. */
    edited: (text: string, caret: number) => { followDraft(draftId, text, { selection: beforeEdit.current, caret }); },
  };
}

export type DraftDictation = ReturnType<typeof useDraftDictation>;
