import { paneStop } from "../../panes/paneAttributes";
import type { KeyboardEvent, Ref } from "react";
import {
  diffCommentLocation,
  type PendingComment,
} from "./assistantTextComments";
import { CloseGlyph, CodeGlyph, QuoteGlyph } from "./commentIcons";
import { PendingCommentCard, type CommentEdit } from "./PendingCommentCard";
import { chipDiffLabel, chipQuote, chipTitle } from "./pendingComments";

function ChipLabel({ comment }: { comment: PendingComment }) {
  if (comment.kind === "text")
    return (
      <span className="chat-comment-chip-label">{chipQuote(comment)}</span>
    );

  return (
    <span className="chat-comment-chip-label">
      {comment.kind === "diff" && comment.selectionCode !== undefined && (
        <span className="selection-chip-label sr-only">
          {diffCommentLocation(comment)}
        </span>
      )}
      <span className="mono">{chipDiffLabel(comment)}</span>
    </span>
  );
}

/** What the chip row tells one chip, and hears back from it. */
export interface ChipControls {
  destination: string;
  cardRef: Ref<HTMLDivElement>;
  chipRef: (index: number, element: HTMLButtonElement | null) => void;
  onKeyDown: (
    event: KeyboardEvent<HTMLButtonElement>,
    comment: PendingComment,
    index: number
  ) => void;
  /** Pointer or focus arrived: show this comment. */
  show: (id: string) => void;
  /** Pointer and focus left: stop showing it, unless pinned. */
  hide: (id: string) => void;
  /** Focus arrived in the chip or its card: show it, over any other pinned. */
  focusEntered: (id: string) => void;
  pointerDown: () => void;
  focused: (index: number, id: string) => void;
  blurred: (id: string) => void;
  pressed: (comment: PendingComment) => void;
  edit: (comment: PendingComment) => void;
  remove: (index: number) => void;
  close: () => void;
}

/** One queued comment: its chip, its remove button and, when shown, its card. */
export function PendingCommentChip({
  comment,
  index,
  roving,
  pinned,
  showCard,
  showKeys,
  edit,
  controls,
}: {
  comment: PendingComment;
  index: number;
  roving: boolean;
  pinned: boolean;
  showCard: boolean;
  showKeys: boolean;
  edit: CommentEdit | null;
  controls: ChipControls;
}) {
  const number = String(index + 1);
  const popoverId = `local-chat-comment-details-${comment.id}`;

  return (
    <div
      className="chat-comment-chip-wrap"
      data-testid="local-chat-pending-comment"
      onMouseEnter={() => {
        controls.show(comment.id);
      }}
      onMouseLeave={(event) => {
        if (!pinned && !event.currentTarget.contains(document.activeElement))
          controls.hide(comment.id);
      }}
      onFocusCapture={() => {
        controls.focusEntered(comment.id);
      }}
      onBlurCapture={(event) => {
        const next = event.relatedTarget;
        const leaving =
          !(next instanceof Node) || !event.currentTarget.contains(next);
        if (!pinned && leaving && !event.currentTarget.matches(":hover"))
          controls.hide(comment.id);
      }}
    >
      <button
        type="button"
        ref={(element) => {
          controls.chipRef(index, element);
        }}
        tabIndex={roving ? 0 : -1}
        {...(roving && paneStop)}
        onKeyDown={(event) => {
          controls.onKeyDown(event, comment, index);
        }}
        onPointerDown={controls.pointerDown}
        onFocus={() => {
          controls.focused(index, comment.id);
        }}
        onBlur={() => {
          controls.blurred(comment.id);
        }}
        className="chat-comment-chip"
        data-testid={`local-chat-comment-icon-${number}`}
        aria-label={`Comment ${number} details`}
        aria-controls={showCard ? popoverId : undefined}
        aria-expanded={showCard}
        aria-pressed={pinned}
        title={chipTitle(comment)}
        onClick={() => {
          controls.pressed(comment);
        }}
      >
        <span className="chat-comment-chip-number" aria-hidden="true">
          {number}
        </span>
        <span className="chat-comment-chip-icon" aria-hidden="true">
          {comment.kind === "text" ? <QuoteGlyph /> : <CodeGlyph />}
        </span>
        <ChipLabel comment={comment} />
      </button>
      <button
        type="button"
        tabIndex={-1}
        className="chat-comment-chip-remove"
        aria-label={`Remove comment ${number} from ${controls.destination}`}
        title={`Remove comment ${number} from ${controls.destination}`}
        onClick={() => {
          controls.remove(index);
        }}
      >
        <CloseGlyph />
      </button>
      {showCard && (
        <PendingCommentCard
          cardRef={controls.cardRef}
          id={popoverId}
          comment={comment}
          number={number}
          edit={edit}
          showKeys={showKeys}
          onEdit={() => {
            controls.edit(comment);
          }}
          onRemove={() => {
            controls.remove(index);
          }}
          onClose={controls.close}
        />
      )}
    </div>
  );
}
