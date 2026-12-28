import {
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import {
  diffCommentHomeLabel,
  diffCommentLocation,
  type PendingDiffComment,
} from "../../ChatWindow/assistantTextComments";
import { SelectionDiscussionModelContext, useAsksOnly } from "../../ChatWindow/selectionDiscussionState";
import type { CodeSelection, DiscussionLink } from "../../ChatWindow/selectionDiscussions";
import { Chip } from "../../atoms/Chip";
import {
  GithubReviewModelContext,
  includableThreads,
  includedThreads,
} from "../../ChatWindow/workspace/githubReview/includeThreads";
import { authorOf } from "../../ChatWindow/workspace/githubReview/model";
import { DiscussionModelNotice, InlineSelectionDiscussion } from "../../ChatWindow/SelectionDiscussionThread";
import { EditGlyph, TrashGlyph } from "../../ChatWindow/commentIcons";
import { DiffReviewContext, type DiffReviewFocus } from "./DiffReviewContext";
import { useSelectionGithub } from "../../ChatWindow/workspace/githubReview/SelectionGithub";
import { CommentEditor } from "./CommentEditor";

export interface ReviewAnnotation {
  commentIds: string[];
  threadIds?: string[];
  draft: boolean;
  labelOnly?: true;
  githubMarker?: string;
  githubOutdated?: true;
  noteIds?: string[];
}

export function hasReviewContent(annotation: ReviewAnnotation): boolean {
  return (
    !annotation.labelOnly &&
    (annotation.draft || annotation.commentIds.length > 0 || (annotation.threadIds?.length ?? 0) > 0)
  );
}

function CommentCard({ comment, focus }: { comment: PendingDiffComment; focus: DiffReviewFocus | null }): ReactNode {
  const review = useContext(DiffReviewContext);
  const ref = useRef<HTMLDivElement>(null);
  const [editing, setEditing] = useState(false);
  const [text, setText] = useState(comment.body);
  useEffect(() => {
    const el: { scrollIntoView?: (o?: ScrollIntoViewOptions) => void } | null = focus ? ref.current : null; el?.scrollIntoView?.({ block: "center" });
  }, [focus]);
  return (
    <div
      ref={ref}
      className="diff-comment"
      data-testid="diff-comment"
      data-diff-comment-id={comment.id}
      data-focused={focus ? "" : undefined}
      data-active={review?.activeCommentId === comment.id ? "" : undefined}
    >
      {editing ? (
        <CommentEditor
          label="Edit comment"
          value={text}
          onChange={setText}
          submitLabel="Save"
          testIdPrefix="diff-comment-edit"
          onSubmit={() => { review?.updateComment(comment.id, text.trim()); setEditing(false); }}
          onCancel={() => { setEditing(false); }}
        />
      ) : (
        <div className="diff-comment-main">
          <p className="diff-comment-body" data-empty={comment.body.trim() ? undefined : ""}>
            {comment.body.trim() || "No comment — attached as context"}
          </p>
          <span className="diff-comment-actions">
            <button
              type="button"
              className="chat-comment-icon-button"
              aria-label="Edit diff comment"
              title="Edit comment"
              onClick={() => { setText(comment.body); setEditing(true); }}
            >
              <EditGlyph />
            </button>
            <button
              type="button"
              className="chat-comment-icon-button"
              data-tone="danger"
              aria-label="Remove diff comment"
              title="Remove comment"
              onClick={() => { review?.removeComment(comment.id); }}
            >
              <TrashGlyph />
            </button>
          </span>
        </div>
      )}
      <div className="diff-comment-meta">
        <span className="diff-comment-where">
          {diffCommentHomeLabel(comment)} · {diffCommentLocation(comment)} ({comment.side})
        </span>
        {comment.outdated ? <span className="diff-comment-outdated">outdated</span> : null}
      </div>
    </div>
  );
}

function draftPlaceholder(asks: boolean, edits: boolean) {
  if (edits) return "Ask about these lines, or say what to change…";
  return asks ? "Ask about selected code…" : "Write a comment…";
}

export function DiffCommentThread({
  annotation, onSaveDraft, onCancelDraft, onDiscussDraft, onEditDraft, onAttachDraft,
  draftAnchor, onGithubPosted, onDiscussionClosed,
}: {
  annotation: ReviewAnnotation;
  onSaveDraft?: (body: string) => void;
  onCancelDraft: () => void;
  onDiscussDraft?: (body: string, links: readonly DiscussionLink[]) => void;
  onEditDraft?: (request: string) => void;
  onAttachDraft?: (body: string) => void;
  draftAnchor?: CodeSelection | null;
  onGithubPosted?: () => void;
  onDiscussionClosed?: (anchor: CodeSelection) => void;
}): ReactNode {
  const review = useContext(DiffReviewContext);
  const [choice, asksOnly] = [useContext(SelectionDiscussionModelContext), useAsksOnly()];
  const model = useContext(GithubReviewModelContext);
  const [draft, setDraft] = useState("");
  const [toggled, setToggled] = useState<{ anchor: CodeSelection | null; ids: ReadonlySet<string> }>({ anchor: null, ids: new Set() });
  const offered = annotation.draft && draftAnchor && onDiscussDraft ? includableThreads(model, draftAnchor) : [];
  const flipped = toggled.anchor === draftAnchor ? toggled.ids : new Set<string>();
  const included = includedThreads(offered, flipped);
  const toggle = (id: string) => {
    const ids = new Set(flipped);
    if (!ids.delete(id)) ids.add(id);
    setToggled({ anchor: draftAnchor ?? null, ids });
  };
  const comments = annotation.commentIds
    .map((id) => review?.comments.find((c) => c.id === id))
    .filter((c): c is PendingDiffComment => c !== undefined);
  const submitDraft = () => {
    const body = draft.trim();
    if (onDiscussDraft) onDiscussDraft(body, included.map((threadId) => ({ kind: "context", threadId, commentId: null })));
    else onSaveDraft?.(body);
  };
  const github = useSelectionGithub(annotation.draft ? (draftAnchor ?? null) : null, draft, () => { onGithubPosted?.(); });

  return (
    <div className="diff-comment-thread" data-owns-escape="">
      {annotation.threadIds?.map((id) => (
        <InlineSelectionDiscussion key={id} threadId={id} {...(onDiscussionClosed ? { onClosed: onDiscussionClosed } : {})} />
      ))}
      {comments.map((comment) => (
        <CommentCard key={comment.id} comment={comment} focus={review?.focus?.commentId === comment.id ? review.focus : null} />
      ))}
      {annotation.draft ? (
        <div role="dialog" aria-label={onSaveDraft && !asksOnly ? "Comment on selected code" : "Discuss selected code"}>
          {onDiscussDraft && <DiscussionModelNotice />}
          {offered.length > 0 && (
            <div className="selection-include-threads" role="group" aria-label="GitHub threads on these lines">
              {offered.map(({ placed }) => (
                <Chip key={placed.thread.id} variant="filter" active={included.includes(placed.thread.id)} onClick={() => { toggle(placed.thread.id); }}>
                  Include thread by @{authorOf(placed.thread.comments[0])}
                </Chip>
              ))}
            </div>
          )}
          <CommentEditor
            disabled={Boolean(onDiscussDraft && choice?.error)}
            label={onSaveDraft && !asksOnly ? "New diff comment" : "New selection discussion"}
            placeholder={draftPlaceholder(Boolean(onDiscussDraft), Boolean(onEditDraft))}
            value={draft}
            onChange={setDraft}
            submitLabel={onDiscussDraft ? (asksOnly ? "Ask" : "Discuss inline") : "Add comment"}
            testIdPrefix="diff-comment-draft"
            onSubmit={submitDraft}
            onSendToMain={onAttachDraft && !asksOnly ? () => { onAttachDraft(draft.trim()); } : undefined}
            onEdit={onEditDraft}
            actions={github.action}
            onPostToGithub={github.action ? github.post : undefined}
            githubTarget={github.target}
            locked={github.busy}
            held={github.held}
            onCancel={() => { github.reset(); onCancelDraft(); }}
          />
          {github.status}
        </div>
      ) : null}
    </div>
  );
}
