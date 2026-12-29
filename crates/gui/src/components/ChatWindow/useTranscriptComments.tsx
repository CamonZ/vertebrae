import {
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import { createPortal } from "react-dom";
import type { TextSelectionAnchor } from "./assistantTextComments";
import { DraftOwnerContext, passageDraft } from "../../dictation/drafts";
import { dictateSelection } from "../../dictation/useDraftDictation";
import { useDraftHighlight } from "./commentHighlight";
import { TranscriptCommentCard } from "./TranscriptCommentCard";
import { TranscriptCommentTrigger } from "./TranscriptCommentTrigger";
import {
  editorAnchor,
  restoreSelection,
  selectionAction as readSelectionAction,
  selectionKeyAction,
  type SelectionAction,
} from "./transcriptSelection";
import { useTranscriptCursor } from "./useTranscriptCursor";

export type AddTranscriptComment = (
  anchor: TextSelectionAnchor,
  body: string
) => void;

interface UseTranscriptCommentsOptions {
  viewportRef: RefObject<HTMLElement | null>;
  contentRef: RefObject<HTMLElement | null>;
  overlayRef: RefObject<HTMLElement | null>;
  resetKey: string;
  onExit: () => void;
  onAddComment: AddTranscriptComment;
  onSendToMain?: AddTranscriptComment | undefined;
}

export function useTranscriptComments({
  viewportRef,
  contentRef,
  overlayRef,
  resetKey,
  onExit,
  onAddComment,
  onSendToMain,
}: UseTranscriptCommentsOptions): {
  cursor: ReturnType<typeof useTranscriptCursor>;
  trackSelection: () => void;
  overlays: ReactNode;
} {
  const commentTriggerRef = useRef<HTMLButtonElement>(null);
  const cursor = useTranscriptCursor({
    viewportRef,
    contentRef,
    overlayRef,
    onExit,
  });
  const {
    clear: clearCursor,
    resume: resumeCursor,
    state: cursorState,
  } = cursor;

  // The comment card was opened from the caret; closing it goes back.
  const commentFromCursorRef = useRef(false);
  const [selectionAction, setSelectionAction] =
    useState<SelectionAction | null>(null);
  const [commentEditorOpen, setCommentEditorOpen] = useState(false);
  const owner = useContext(DraftOwnerContext);

  // Re-render on transcript scroll so the pill and editor follow the text.
  const [, setLayoutTick] = useState(0);

  // The pill waits until a pointer selection is finished; shown mid-drag it
  // would sit under the pointer and get in the way of the selection.
  const pointerSelectingRef = useRef(false);

  const trackSelection = useCallback(() => {
    if (commentEditorOpen || pointerSelectingRef.current) return;

    const transcript = viewportRef.current;
    const selection = window.getSelection();
    if (!transcript || !selection || selection.isCollapsed) {
      // Moving keyboard focus to the trigger can collapse the webview selection.
      if (document.activeElement === commentTriggerRef.current) return;
      setSelectionAction(null);
      return;
    }

    setSelectionAction(readSelectionAction(selection, transcript));
  }, [commentEditorOpen, viewportRef]);

  useEffect(() => {
    let settle: ReturnType<typeof setTimeout> | undefined;

    const begin = (event: PointerEvent) => {
      if (
        event.button > 0 ||
        !(event.target instanceof Node) ||
        !viewportRef.current?.contains(event.target)
      )
        return;
      pointerSelectingRef.current = true;
      if (!commentEditorOpen) setSelectionAction(null);
    };
    const end = () => {
      if (!pointerSelectingRef.current) return;
      pointerSelectingRef.current = false;
      // Double and triple clicks extend the selection after pointerup.
      settle = setTimeout(trackSelection, 0);
    };

    document.addEventListener("pointerdown", begin, true);
    document.addEventListener("pointerup", end, true);
    document.addEventListener("pointercancel", end, true);
    return () => {
      clearTimeout(settle);
      document.removeEventListener("pointerdown", begin, true);
      document.removeEventListener("pointerup", end, true);
      document.removeEventListener("pointercancel", end, true);
    };
  }, [trackSelection, commentEditorOpen, viewportRef]);

  useEffect(() => {
    const container = viewportRef.current;
    if (!selectionAction || !container) return;

    let frame = 0;
    const follow = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        setLayoutTick((tick) => tick + 1);
      });
    };

    container.addEventListener("scroll", follow, { passive: true });
    window.addEventListener("resize", follow);
    return () => {
      cancelAnimationFrame(frame);
      container.removeEventListener("scroll", follow);
      window.removeEventListener("resize", follow);
    };
  }, [selectionAction, viewportRef]);

  // The selection is dropped when the card's textarea takes focus; keep what
  // is being commented on marked until the card closes.
  useDraftHighlight(
    commentEditorOpen && selectionAction ? selectionAction.range : null
  );

  // The pill (and so the card) opens from an explicit gesture only: a
  // finished pointer selection (pointerup/mouseup) or keyboard selection
  // (caret mode, or key-up). A bare selectionchange may only refresh or clear
  // a selection the pill already follows, so a stale selection that merely
  // changes under the pointer never raises it.
  const followsSelectionRef = useRef(false);
  const followsSelection = selectionAction !== null || cursorState !== "off";
  useLayoutEffect(() => {
    followsSelectionRef.current = followsSelection;
  }, [followsSelection]);

  useEffect(() => {
    const onSelectionChange = () => {
      if (followsSelectionRef.current) trackSelection();
    };

    document.addEventListener("selectionchange", onSelectionChange);
    return () => {
      document.removeEventListener("selectionchange", onSelectionChange);
    };
  }, [trackSelection]);

  // A new session starts without the last one's pill, card or draft. The
  // hook stays mounted so the transcript keeps its scroll and caret owners.
  const [seenResetKey, setSeenResetKey] = useState(resetKey);
  if (resetKey !== seenResetKey) {
    setSeenResetKey(resetKey);
    setSelectionAction(null);
    setCommentEditorOpen(false);
  }

  // The document selection and the caret live outside React state.
  useEffect(() => {
    window.getSelection()?.removeAllRanges();
    clearCursor();
  }, [resetKey, clearCursor]);

  const openCommentEditor = useCallback(() => {
    commentFromCursorRef.current = cursorState !== "off";
    setCommentEditorOpen(true);
  }, [cursorState]);

  /** Close the card without a comment; the selection and caret come back. */
  const cancelCommentEditor = useCallback(() => {
    setCommentEditorOpen(false);
    if (!commentFromCursorRef.current || !selectionAction) return;

    commentFromCursorRef.current = false;
    requestAnimationFrame(() => {
      // Focus first: focusing can reset the document selection.
      resumeCursor();
      restoreSelection(selectionAction);
    });
  }, [resumeCursor, selectionAction]);

  useEffect(() => {
    if (!selectionAction || commentEditorOpen) return;

    const handleSelectionKey = (event: KeyboardEvent) => {
      const dictates = dictateSelection(event, () => {
        openCommentEditor();
        return passageDraft(owner, resetKey, selectionAction.anchor);
      });
      if (dictates) return;

      const action = selectionKeyAction(event, viewportRef.current);
      if (!action) return;

      event.preventDefault();
      if (action === "trigger") commentTriggerRef.current?.focus();
      else openCommentEditor();
    };

    document.addEventListener("keydown", handleSelectionKey);
    return () => {
      document.removeEventListener("keydown", handleSelectionKey);
    };
  }, [selectionAction, commentEditorOpen, openCommentEditor, viewportRef, owner, resetKey]);

  const submitCommentDraft = useCallback(
    (add: AddTranscriptComment) => {
      if (!selectionAction) return;
      const draft = passageDraft(owner, resetKey, selectionAction.anchor);
      const body = draft.read()?.trim();
      if (!body) return;

      draft.clear();
      add(selectionAction.anchor, body);
      setCommentEditorOpen(false);
      setSelectionAction(null);
      window.getSelection()?.removeAllRanges();

      if (commentFromCursorRef.current) {
        commentFromCursorRef.current = false;
        resumeCursor();
      }
    },
    [owner, resetKey, resumeCursor, selectionAction]
  );

  const overlays = !selectionAction ? null : commentEditorOpen ? (
    createPortal(
      <TranscriptCommentCard
        {...editorAnchor(selectionAction)}
        quote={selectionAction.anchor.quote.trim()}
        draft={passageDraft(owner, resetKey, selectionAction.anchor)}
        onSubmit={() => {
          submitCommentDraft(onAddComment);
        }}
        onSendToMain={
          onSendToMain &&
          (() => {
            submitCommentDraft(onSendToMain);
          })
        }
        onCancel={cancelCommentEditor}
      />,
      document.body
    )
  ) : (
    <TranscriptCommentTrigger
      action={selectionAction}
      triggerRef={commentTriggerRef}
      onOpen={openCommentEditor}
      onDismiss={() => {
        setSelectionAction(null);
      }}
    />
  );

  return { cursor, trackSelection, overlays };
}
