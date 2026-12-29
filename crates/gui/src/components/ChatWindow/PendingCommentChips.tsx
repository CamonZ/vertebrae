import { useContext, useEffect, useRef, useState, type FocusEvent, type KeyboardEvent } from "react";
import { PANE_ENTRY_SELECTOR, PANE_STOP_SELECTOR } from "../../panes/paneAttributes";
import { DraftOwnerContext, editDraft } from "../../dictation/drafts";
import type { PendingComment } from "./assistantTextComments";
import { useCommentCardAnchor } from "./useCommentCardAnchor";
import { useCommentPins, type OpenCommentRequest } from "./useCommentPins";
import { PendingCommentChip, type ChipControls } from "./PendingCommentChip";
import {
  chipKeyAction,
  diffBubbleFor,
  isAttachment,
  type ChipKeyAction,
} from "./pendingComments";
import "./chatComments.css";

interface PendingCommentChipsProps {
  pendingComments: readonly PendingComment[];
  /** What they are queued for: the chat's reply or a discussion's question. */
  destination: "reply" | "question";
  testId: string;
  onUpdateComment?: ((id: string, body: string) => void) | undefined;
  onRemoveComment?: ((id: string) => void) | undefined;
  onNavigateComment?: ((id: string) => void) | undefined;
  onActiveCommentChange?: ((id: string | null) => void) | undefined;
  openCommentRequest?: OpenCommentRequest | null | undefined;
  /** The transcript a text comment quotes, found from the chip row. */
  /** The transcript a comment quotes, for its card and highlight. */
  transcriptOf: (
    chips: HTMLElement,
    comment: PendingComment
  ) => HTMLElement | null;
  /** The last chip was removed by key: back to the input. */
  onEmptied: () => void;
}

/**
 * The comments queued for a message, one chip each. The row is a single
 * Tab stop: ←/→ move between chips and show each one's card and what it
 * quotes, ↵ edits and ⌫ removes.
 */
export function PendingCommentChips({
  pendingComments,
  destination,
  testId,
  onUpdateComment,
  onRemoveComment,
  onNavigateComment,
  onActiveCommentChange,
  openCommentRequest = null,
  transcriptOf,
  onEmptied,
}: PendingCommentChipsProps) {
  const owner = useContext(DraftOwnerContext);
  const [chipFocusIndex, setChipFocusIndex] = useState<number | null>(null);
  const [keyboardChipId, setKeyboardChipId] = useState<string | null>(null);
  const chipRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const pointerFocusRef = useRef(false);
  const rowRef = useRef<HTMLDivElement | null>(null);
  const cardRef = useRef<HTMLDivElement>(null);
  const {
    activeCommentId,
    setActiveCommentId,
    pinnedCommentId,
    setPinnedCommentId,
    editingCommentId,
    setEditingCommentId,
  } = useCommentPins(pendingComments, openCommentRequest, rowRef, cardRef);

  const shownCommentId = pinnedCommentId ?? activeCommentId;
  useCommentCardAnchor(
    cardRef,
    rowRef,
    pendingComments.find((comment) => comment.id === shownCommentId),
    transcriptOf
  );
  // Kept as an effect on purpose: the shown comment changes from hover,
  // focus, pointer pins, outside clicks, Escape, removal, open requests and
  // unpinning, and the parent's highlight measures the transcript only after
  // this row has rendered. Reporting from each handler would leave a stale
  // highlight whenever one path is missed.
  useEffect(() => {
    onActiveCommentChange?.(shownCommentId);
  }, [shownCommentId, onActiveCommentChange]);

  // A new set of comments starts from the last chip again.
  if (!pendingComments.length && chipFocusIndex !== null)
    setChipFocusIndex(null);
  const lastIndex = pendingComments.length - 1;
  const rovingIndex = Math.min(chipFocusIndex ?? lastIndex, lastIndex);

  const closeCommentPopover = () => {
    setPinnedCommentId(null);
    setActiveCommentId(null);
    setEditingCommentId(null);
  };
  const focusChip = (index: number) => {
    const target = Math.max(0, Math.min(index, lastIndex));
    setChipFocusIndex(target);
    chipRefs.current[target]?.focus();
  };
  const focusChipNextFrame = (index: number) => {
    requestAnimationFrame(() => {
      chipRefs.current[index]?.focus();
    });
  };

  const startEditing = (comment: PendingComment) => {
    // The diff shows this comment's own bubble; edit there, not in a
    // second floating editor.
    const edit = diffBubbleFor(
      rowRef.current,
      comment
    )?.querySelector<HTMLButtonElement>(
      'button[aria-label="Edit diff comment"]'
    );
    if (edit) {
      setActiveCommentId(comment.id);
      edit.click();
      return;
    }

    setPinnedCommentId(comment.id);
    setActiveCommentId(comment.id);
    setEditingCommentId(comment.id);
  };
  const stopEditing = (index: number) => {
    setEditingCommentId(null);
    // The editor unmounts; keep the keyboard user on the chip they edited.
    focusChipNextFrame(index);
  };
  const saveEditedComment = (comment: PendingComment) => {
    const draft = editDraft(owner, comment);
    const body = draft.read()?.trim() ?? "";
    if (!body && !isAttachment(comment)) return;

    draft.clear();
    onUpdateComment?.(comment.id, body);
    setEditingCommentId(null);
  };

  const removeAt = (index: number) => {
    const comment = pendingComments.at(index);
    if (!comment) return;
    editDraft(owner, comment).clear();
    onRemoveComment?.(comment.id);
  };
  const removeFromKeyboard = (index: number) => {
    removeAt(index);
    closeCommentPopover();
    if (pendingComments.length === 1) {
      onEmptied();
      return;
    }

    // After removal the following chip takes this index.
    const next = Math.min(index, pendingComments.length - 2);
    setChipFocusIndex(next);
    focusChipNextFrame(next);
  };

  const runKey = (
    action: ChipKeyAction,
    comment: PendingComment,
    index: number
  ) => {
    const actions: Record<ChipKeyAction, () => void> = {
      previous: () => {
        focusChip(index - 1);
      },
      next: () => {
        focusChip(index + 1);
      },
      first: () => {
        focusChip(0);
      },
      last: () => {
        focusChip(lastIndex);
      },
      edit: () => {
        startEditing(comment);
      },
      remove: () => {
        removeFromKeyboard(index);
      },
      close: closeCommentPopover,
    };
    actions[action]();
  };
  const closeOnPaneMove = (event: FocusEvent<HTMLElement>) => {
    const next = event.relatedTarget;
    if (event.currentTarget.contains(next)) return;

    if (next?.matches(`${PANE_STOP_SELECTOR}, ${PANE_ENTRY_SELECTOR}`)) closeCommentPopover();
  };
  const onChipKeyDown = (
    event: KeyboardEvent<HTMLButtonElement>,
    comment: PendingComment,
    index: number
  ) => {
    const action = chipKeyAction(event);
    if (!action) return;

    runKey(action, comment, index);
    event.preventDefault();
    event.stopPropagation();
  };

  const controls: ChipControls = {
    destination,
    cardRef,
    chipRef: (index, element) => {
      chipRefs.current[index] = element;
    },
    onKeyDown: onChipKeyDown,
    show: setActiveCommentId,
    hide: (id) => {
      setActiveCommentId((current) => (current === id ? null : current));
    },
    focusEntered: (id) => {
      setActiveCommentId(id);
      if (pinnedCommentId && pinnedCommentId !== id) setPinnedCommentId(null);
    },
    pointerDown: () => {
      pointerFocusRef.current = true;
    },
    focused: (index, id) => {
      setChipFocusIndex(index);
      // Key hints are for keyboard focus only. After a click the hint would
      // vanish on the next press elsewhere in the card, shifting the card
      // under the pointer mid-click.
      if (!pointerFocusRef.current) setKeyboardChipId(id);
      pointerFocusRef.current = false;
    },
    blurred: (id) => {
      setKeyboardChipId((current) => (current === id ? null : current));
    },
    pressed: (comment) => {
      if (pinnedCommentId === comment.id) {
        closeCommentPopover();
        return;
      }

      setPinnedCommentId(comment.id);
      setActiveCommentId(comment.id);
      onNavigateComment?.(comment.id);
    },
    edit: startEditing,
    remove: (index) => {
      removeAt(index);
      closeCommentPopover();
      setChipFocusIndex(
        Math.max(0, Math.min(index, pendingComments.length - 2))
      );
    },
    close: closeCommentPopover,
  };

  return (
    <div
      ref={rowRef}
      className="chat-comment-chips"
      data-owns-escape=""
      onBlur={closeOnPaneMove}
      data-testid={testId}
      aria-label={`${String(pendingComments.length)} comments queued for your ${destination}`}
    >
      {pendingComments.map((comment, index) => {
        const pinned = pinnedCommentId === comment.id;
        const active = pinnedCommentId
          ? pinned
          : activeCommentId === comment.id;
        const editing = editingCommentId === comment.id;

        // A diff comment whose bubble is on screen is highlighted there (it
        // follows the active chip) instead of a floating duplicate card.
        const showCard =
          active && (editing || !diffBubbleFor(rowRef.current, comment));

        return (
          <PendingCommentChip
            key={comment.id}
            comment={comment}
            index={index}
            roving={index === rovingIndex}
            pinned={pinned}
            showCard={showCard}
            showKeys={keyboardChipId === comment.id}
            edit={
              editing
                ? {
                    draft: editDraft(owner, comment),
                    save: () => {
                      saveEditedComment(comment);
                    },
                    stop: () => {
                      stopEditing(index);
                    },
                  }
                : null
            }
            controls={controls}
          />
        );
      })}
    </div>
  );
}
