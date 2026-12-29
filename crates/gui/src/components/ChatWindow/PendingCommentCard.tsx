import { useRef, type ComponentPropsWithRef, type Ref } from "react";
import { createPortal } from "react-dom";
import {
  codeCommentHeading,
  diffCommentHomeLabel,
  diffCommentLocation,
  replyHunk,
  type PendingComment,
} from "./assistantTextComments";
import { useCaretAtEnd, useDraftText, type Draft } from "../../dictation/drafts";
import { commentEditorProps, useDraftDictation } from "../../dictation/useDraftDictation";
import { CommentDictation, CommentDictationButton } from "./CommentDictation";
import { CommentShortcutHint } from "./CommentShortcutHint";
import { EditGlyph, TrashGlyph } from "./commentIcons";
import { isAttachment } from "./pendingComments";

function FloatingCard(props: ComponentPropsWithRef<"div">) {
  // The mini panel's backdrop filter makes fixed children panel-relative.
  return createPortal(
    <div
      {...props}
      className="chat-comment-card chat-comment-card-fixed chat-comment-card-chip"
      data-focus-halo="surface"
      data-owns-escape=""
    />,
    document.body
  );
}

function CardTitle({ comment }: { comment: PendingComment }) {
  if (comment.kind === "github_thread") return codeCommentHeading(comment);
  if (comment.kind === "text") return "Selected text";

  return (
    <>
      {diffCommentHomeLabel(comment)} ·{" "}
      <span className="mono">{diffCommentLocation(comment)}</span>
      {` (${comment.side})${comment.outdated ? " · outdated" : ""}`}
    </>
  );
}

function CardQuote({ comment }: { comment: PendingComment }) {
  if (comment.kind === "github_thread" && !comment.code) return null;
  if (comment.kind === "text")
    return (
      <blockquote className="chat-comment-quote">
        {comment.contextBefore ? <span>{comment.contextBefore}</span> : null}
        <mark>{comment.quote}</mark>
        {comment.contextAfter ? <span>{comment.contextAfter}</span> : null}
      </blockquote>
    );

  return (
    <>
      <pre
        className="chat-comment-quote chat-comment-quote-code"
        data-testid="local-chat-comment-hunk"
      >
        {comment.kind === "diff" ? replyHunk(comment) : comment.code}
      </pre>
      {comment.kind === "diff" && comment.discussion ? (
        <blockquote
          className="chat-comment-quote"
          data-testid="local-chat-comment-discussion-quote"
        >
          {comment.discussion.quote}
        </blockquote>
      ) : null}
    </>
  );
}

export interface CommentEdit {
  draft: Draft;
  save: () => void;
  stop: () => void;
}

/** A pending comment's details over its chip: what it quotes and its text. */
export function PendingCommentCard({
  cardRef,
  id,
  comment,
  number,
  edit,
  showKeys,
  onEdit,
  onRemove,
  onClose,
}: {
  cardRef: Ref<HTMLDivElement>;
  id: string;
  comment: PendingComment;
  number: string;
  /** The open editor, while editing. */
  edit: CommentEdit | null;
  /** Key hints, for a chip focused from the keyboard. */
  showKeys: boolean;
  onEdit: () => void;
  onRemove: () => void;
  onClose: () => void;
}) {
  return (
    <FloatingCard
      ref={cardRef}
      id={id}
      role="group"
      aria-label={`Comment ${number} details`}
      data-testid="local-chat-comment-popover"
      onKeyDown={(event) => {
        if (event.key === "Escape") onClose();
      }}
    >
      <div className="chat-comment-card-header">
        <span className="chat-comment-card-title">
          <CardTitle comment={comment} />
        </span>
        {!edit && (
          <>
            <button
              type="button"
              aria-label={`Edit comment ${number}`}
              title={`Edit comment ${number}`}
              className="chat-comment-icon-button"
              onClick={onEdit}
            >
              <EditGlyph />
            </button>
            <button
              type="button"
              aria-label={`Remove comment ${number}`}
              title={`Remove comment ${number}`}
              className="chat-comment-icon-button"
              data-tone="danger"
              onClick={onRemove}
            >
              <TrashGlyph />
            </button>
          </>
        )}
      </div>

      <CardQuote comment={comment} />

      {edit ? (
        <CommentEditor comment={comment} number={number} edit={edit} />
      ) : (
        <p
          className="chat-comment-body"
          data-testid="local-chat-comment-body"
          data-empty={comment.body.trim() ? undefined : ""}
        >
          {comment.body.trim()
            ? comment.body
            : "No comment — attached as context"}
        </p>
      )}

      {showKeys && !edit && (
        <div
          className="chat-comment-card-footer"
          data-testid="local-chat-comment-keys"
        >
          <span className="chat-comment-hint" aria-hidden="true">
            <kbd className="chat-comment-kbd">←→</kbd> move ·
            <kbd className="chat-comment-kbd">↵</kbd> edit ·
            <kbd className="chat-comment-kbd">⌫</kbd> remove ·
            <kbd className="chat-comment-kbd">esc</kbd> close
          </span>
        </div>
      )}
    </FloatingCard>
  );
}

function CommentEditor({
  comment,
  number,
  edit,
}: {
  comment: PendingComment;
  number: string;
  edit: CommentEdit;
}) {
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const body = useDraftText(edit.draft);
  // Continue the existing text rather than prepend to it.
  useCaretAtEnd(inputRef);
  const dictation = useDraftDictation(edit.draft, inputRef);
  return (
    <div {...commentEditorProps} onKeyDown={dictation.holdToDictate}>
      <textarea
        ref={inputRef}
        aria-label={`Edit comment ${number}`}
        data-testid="local-chat-comment-editor"
        className="chat-comment-textarea"
        value={body}
        autoFocus
        onChange={(event) => {
          dictation.edited(event.target.value, event.target.selectionEnd);
          edit.draft.write(event.target.value);
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            edit.stop();
          } else if (
            event.key === "Enter" &&
            (event.metaKey || event.ctrlKey)
          ) {
            event.preventDefault();
            edit.save();
          }
        }}
        rows={3}
      />
      <CommentDictation dictation={dictation} />
      <div className="chat-comment-card-footer">
        <CommentShortcutHint action="save" />
        <CommentDictationButton dictation={dictation} />
        <button
          type="button"
          className="chat-comment-button"
          aria-label={`Cancel editing comment ${number}`}
          title={`Cancel editing comment ${number}`}
          onClick={edit.stop}
        >
          Cancel
        </button>
        <button
          type="button"
          className="chat-comment-button"
          data-primary=""
          aria-label={`Save comment ${number}`}
          title={`Save comment ${number}`}
          data-testid="local-chat-save-edited-comment"
          disabled={!body.trim() && !isAttachment(comment)}
          onClick={edit.save}
        >
          Save
        </button>
      </div>
    </div>
  );
}
