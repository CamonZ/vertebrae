import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import type { PendingComment } from "./assistantTextComments";
import { useCommentCardAnchor } from "./useCommentCardAnchor";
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
  openCommentRequest?: { id: string; nonce: number } | null | undefined;
  /** The transcript a text comment quotes, found from the chip row. */
  /** The transcript a comment quotes, for its card and highlight. */
  transcriptOf: (
    chips: HTMLElement,
    comment: PendingComment
  ) => HTMLElement | null;
  /** ⌘⌥↑: up to the transcript; false when there is none. */
  onLeaveUp: (from: HTMLElement) => boolean;
  /** ⌘⌥↓, or the last chip removed: back to the input. */
  onLeaveDown: () => void;
}

/**
 * The comments queued for a message, one chip each. The row is a single
 * Tab stop: ←/→ move between chips and show each one's card and what it
 * quotes, ↵ edits, ⌫ removes, and ⌘⌥↑/↓ leave for the transcript or input.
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
  onLeaveUp,
  onLeaveDown,
}: PendingCommentChipsProps) {
  const [activeCommentId, setActiveCommentId] = useState<string | null>(null);
  const [pinnedCommentId, setPinnedCommentId] = useState<string | null>(null);
  const [editingCommentId, setEditingCommentId] = useState<string | null>(null);
  const [editingCommentBody, setEditingCommentBody] = useState("");
  const [chipFocusIndex, setChipFocusIndex] = useState<number | null>(null);
  const [keyboardChipId, setKeyboardChipId] = useState<string | null>(null);
  const chipRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const pointerFocusRef = useRef(false);
  const rowRef = useRef<HTMLDivElement | null>(null);
  const cardRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!openCommentRequest) return;
    setPinnedCommentId(openCommentRequest.id);
    setActiveCommentId(openCommentRequest.id);
  }, [openCommentRequest]);

  const pinnedIsQueued = pendingComments.some(
    (comment) => comment.id === pinnedCommentId
  );
  useEffect(() => {
    if (!pinnedCommentId || pinnedIsQueued) return;
    setPinnedCommentId(null);
    setActiveCommentId(null);
    setEditingCommentId(null);
  }, [pinnedCommentId, pinnedIsQueued]);

  useEffect(() => {
    if (!pinnedCommentId || !pinnedIsQueued) return;

    const dismissPinnedComment = (event: PointerEvent) => {
      const target = event.target;
      if (
        target instanceof Node &&
        !rowRef.current?.contains(target) &&
        !cardRef.current?.contains(target)
      ) {
        setPinnedCommentId(null);
        setActiveCommentId(null);
      }
    };
    document.addEventListener("pointerdown", dismissPinnedComment);
    return () => {
      document.removeEventListener("pointerdown", dismissPinnedComment);
    };
  }, [pinnedCommentId, pinnedIsQueued]);

  const shownCommentId = pinnedCommentId ?? activeCommentId;
  useCommentCardAnchor(
    cardRef,
    rowRef,
    pendingComments.find((comment) => comment.id === shownCommentId),
    transcriptOf
  );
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
    setEditingCommentBody(comment.body);
  };
  const stopEditing = (index: number) => {
    setEditingCommentId(null);
    // The editor unmounts; keep the keyboard user on the chip they edited.
    focusChipNextFrame(index);
  };
  const saveEditedComment = (comment: PendingComment) => {
    const body = editingCommentBody.trim();
    if (!body && !isAttachment(comment)) return;

    onUpdateComment?.(comment.id, body);
    setEditingCommentId(null);
  };

  const removeFromKeyboard = (index: number) => {
    const comment = pendingComments.at(index);
    if (comment) onRemoveComment?.(comment.id);
    closeCommentPopover();
    if (pendingComments.length === 1) {
      onLeaveDown();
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
    index: number,
    chip: HTMLElement
  ): boolean => {
    if (action === "up") {
      if (!onLeaveUp(chip)) return false;

      closeCommentPopover();
      return true;
    }

    const actions: Record<Exclude<ChipKeyAction, "up">, () => void> = {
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
      down: () => {
        closeCommentPopover();
        onLeaveDown();
      },
    };
    actions[action]();

    return true;
  };
  const onChipKeyDown = (
    event: KeyboardEvent<HTMLButtonElement>,
    comment: PendingComment,
    index: number
  ) => {
    const action = chipKeyAction(event);
    if (!action || !runKey(action, comment, index, event.currentTarget)) return;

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
      const comment = pendingComments.at(index);
      if (comment) onRemoveComment?.(comment.id);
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
                    body: editingCommentBody,
                    setBody: setEditingCommentBody,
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
