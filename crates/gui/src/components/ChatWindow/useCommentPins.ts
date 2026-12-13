import {
  useEffect,
  useState,
  type Dispatch,
  type RefObject,
  type SetStateAction,
} from "react";
import type { PendingComment } from "./assistantTextComments";

/** A request to open a queued comment's card; a new object asks again. */
export interface OpenCommentRequest {
  id: string;
  nonce: number;
}

interface Pins {
  active: string | null;
  pinned: string | null;
  editing: string | null;
  /** The last open request applied, so each new object applies once. */
  request: OpenCommentRequest | null;
}

const NO_PINS: Pins = {
  active: null,
  pinned: null,
  editing: null,
  request: null,
};

/**
 * Applies a new open request and forgets a pinned comment that left the
 * queue, closing its card and editor. Forgetting the ids (rather than only
 * hiding them) keeps a returning id, such as a scope's queue coming back,
 * from reappearing pinned.
 */
function settle(
  pins: Pins,
  request: OpenCommentRequest | null,
  queued: ReadonlySet<string>
): Pins {
  let next = pins;
  if (request !== next.request) {
    next = request
      ? { ...next, request, pinned: request.id, active: request.id }
      : { ...next, request };
  }
  if (next.pinned !== null && !queued.has(next.pinned))
    return { ...next, pinned: null, active: null, editing: null };
  return next;
}

/**
 * Which chip is shown, pinned and edited. An open request pins its comment,
 * removing the pinned comment closes its card and editor, and a press
 * outside the row and card unpins it.
 */
export function useCommentPins(
  pendingComments: readonly PendingComment[],
  openCommentRequest: OpenCommentRequest | null,
  rowRef: RefObject<HTMLElement | null>,
  cardRef: RefObject<HTMLElement | null>
) {
  const [stored, setPins] = useState(NO_PINS);
  const queued = new Set(pendingComments.map((comment) => comment.id));

  // Settled during render, not in an effect. The update is a function of the
  // state it lands on, so React replaying it after a pending update (focus
  // from the card's editor, say) still settles rather than restoring a stale
  // id.
  const pins = settle(stored, openCommentRequest, queued);
  if (pins !== stored)
    setPins((current) => settle(current, openCommentRequest, queued));

  const setter =
    (
      field: "active" | "pinned" | "editing"
    ): Dispatch<SetStateAction<string | null>> =>
    (value) => {
      setPins((current) => ({
        ...current,
        [field]: typeof value === "function" ? value(current[field]) : value,
      }));
    };

  const pinned = pins.pinned;
  useEffect(() => {
    if (!pinned) return;

    const dismissPinnedComment = (event: PointerEvent) => {
      const target = event.target;
      if (
        target instanceof Node &&
        !rowRef.current?.contains(target) &&
        !cardRef.current?.contains(target)
      ) {
        setPins((current) => ({ ...current, pinned: null, active: null }));
      }
    };
    document.addEventListener("pointerdown", dismissPinnedComment);
    return () => {
      document.removeEventListener("pointerdown", dismissPinnedComment);
    };
  }, [pinned, rowRef, cardRef]);

  return {
    activeCommentId: pins.active,
    setActiveCommentId: setter("active"),
    pinnedCommentId: pins.pinned,
    setPinnedCommentId: setter("pinned"),
    editingCommentId: pins.editing,
    setEditingCommentId: setter("editing"),
  };
}
