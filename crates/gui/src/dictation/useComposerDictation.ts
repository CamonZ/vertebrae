import { useCallback, useEffect, useLayoutEffect, useRef, type KeyboardEvent as ReactKeyboardEvent, type RefObject } from "react";
import { DICTATE_SHORTCUT, matchesExactChatShortcut } from "../components/ChatWindow/chatShortcuts";
import {
  attachDraftField,
  cancelDictation,
  dismissDictationProblem,
  followDraft,
  insertTranscript,
  startDictation,
  stopDictation,
  useDictationStore,
  type Recorded,
} from "./dictation";

const selectionOf = ({ selectionStart: start, selectionEnd: end }: HTMLTextAreaElement) => ({ start, end });

const UNRECORDED: Recorded = { from: null, until: null };

const endsHold = ({ key, code }: KeyboardEvent) =>
  key === "Control" || key === "Shift" || code === "KeyD" || key.toLowerCase() === "d";

/** Lets the user dictate into the chat's message box. */
export function useComposerDictation(chatId: string, inputRef: RefObject<HTMLTextAreaElement | null>) {
  const session = useDictationStore((state) => (state.session?.chatId === chatId ? state.session : null));
  const problem = useDictationStore((state) => (state.problem?.chatId === chatId ? state.problem.reason : null));
  const beforeEdit = useRef({ start: 0, end: 0 });
  const endHold = useRef<(() => void) | null>(null);

  useLayoutEffect(() => {
    const element = inputRef.current;
    if (!element) return;
    let composing = false;
    // A box that never had focus has no caret of the user's.
    let visited = document.activeElement === element;
    const detach = attachDraftField({
      chatId,
      element,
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
      endHold.current?.();
      listeners.abort();
      detach();
    };
  }, [chatId, inputRef]);

  const cancel = useCallback(() => { cancelDictation(chatId); }, [chatId]);

  const inProgress = session !== null;
  useEffect(() => {
    if (!inProgress) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.isComposing || event.defaultPrevented) return;
      if (document.querySelector('[role="dialog"], [aria-modal="true"]')) return;
      event.preventDefault();
      event.stopPropagation();
      cancel();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => { window.removeEventListener("keydown", onKeyDown, true); };
  }, [inProgress, cancel]);

  const start = () => { startDictation(chatId); };

  const toggle = () => {
    if (!session) start();
    else if (session.phase !== "transcribing") void stopDictation(session.id);
  };

  const holdToDictate = (event: ReactKeyboardEvent) => {
    if (event.nativeEvent.isComposing || !matchesExactChatShortcut(event.nativeEvent, DICTATE_SHORTCUT)) return;
    event.preventDefault();
    if (event.repeat) return;
    const id = startDictation(chatId);
    if (!id) return;

    const held = new AbortController();
    const release = () => {
      held.abort();
      endHold.current = null;
      void stopDictation(id);
    };
    endHold.current = release;
    window.addEventListener("keyup", (up) => { if (endsHold(up)) release(); }, { capture: true, signal: held.signal });
    window.addEventListener("blur", release, { signal: held.signal });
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
    dismiss: () => { dismissDictationProblem(chatId); },
    holdToDictate,
    /** Call from a control that is about to go away, so its focus is not lost. */
    returnFocus: () => {
      if (document.activeElement instanceof HTMLButtonElement) inputRef.current?.focus();
    },
    /** Call before the draft changes, with the caret behind the edit. */
    edited: (draft: string, caret: number) => { followDraft(chatId, draft, { selection: beforeEdit.current, caret }); },
  };
}

export type ComposerDictation = ReturnType<typeof useComposerDictation>;
