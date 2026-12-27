import {
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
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
import {
  DIFF_COMPOSER_GITHUB_SHORTCUT,
  DIFF_COMPOSER_SEND_SHORTCUT,
  DIFF_COMPOSER_SUBMIT_SHORTCUT,
  shortcutText,
} from "../../ChatWindow/chatShortcuts";
import { EditGlyph, TrashGlyph } from "../../ChatWindow/commentIcons";
import { DiffReviewContext, type DiffReviewFocus } from "./DiffReviewContext";
import { useSelectionGithub } from "../../ChatWindow/workspace/githubReview/SelectionGithub";
import { focusKeepProps } from "../../../utils/focusKeep";
import { useKeepFocus } from "../../../hooks/useKeepFocus";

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

function fitTextarea(el: HTMLTextAreaElement) {
  const borders = el.offsetHeight - el.clientHeight;
  el.style.height = "auto";
  el.style.height = `${String(el.scrollHeight + borders)}px`;
}

function useFocusOnMount(ref: RefObject<HTMLTextAreaElement | null>) {
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    let frame = 0;
    let attempts = 0;
    const attempt = () => {
      if (!el.isConnected || document.activeElement === el) return;
      const active = document.activeElement;
      if (attempts > 0 && (active instanceof HTMLTextAreaElement || active instanceof HTMLInputElement)) return;
      el.focus({ preventScroll: true });
      if (document.activeElement !== el && ++attempts < 30) frame = requestAnimationFrame(attempt);
    };
    attempt();
    return () => { cancelAnimationFrame(frame); };
  }, [ref]);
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

interface EditorProps {
  label: string;
  placeholder?: string;
  value: string;
  onChange: (value: string) => void;
  submitLabel: string;
  testIdPrefix: string;
  onSubmit: () => void;
  onCancel: () => void;
  onSendToMain?: (() => void) | undefined;
  actions?: ReactNode;
  onPostToGithub?: (() => void) | null | undefined;
  githubTarget?: string | null;
  locked?: boolean;
  held?: boolean;
  disabled?: boolean;
}

function handleEditorKeyDown(
  event: KeyboardEvent<HTMLTextAreaElement>,
  opts: { locked: boolean; canSubmit: boolean; onCancel(): void; onSubmit(): void; onSendToMain?: (() => void) | undefined; onPostToGithub?: (() => void) | null | undefined }
) {
  if (event.nativeEvent.isComposing) return;
  if (opts.locked) {
    if (event.key === "Escape" || event.key === "Enter") event.preventDefault();
    return;
  }
  if (event.key === "Escape") { event.preventDefault(); opts.onCancel(); return; }
  if (event.key !== "Enter" || !(event.metaKey || event.ctrlKey)) return;
  event.preventDefault();
  if (event.altKey) { if (!event.shiftKey && !event.repeat) opts.onPostToGithub?.(); }
  else if (event.shiftKey) opts.onSendToMain?.();
  else if (opts.canSubmit) opts.onSubmit();
}

function CommentEditor({
  label, placeholder, value, onChange, submitLabel, testIdPrefix, onSubmit, onCancel,
  onSendToMain, actions, onPostToGithub, githubTarget, locked = false, held = false, disabled,
}: EditorProps): ReactNode {
  const submitKeys = shortcutText(DIFF_COMPOSER_SUBMIT_SHORTCUT);
  const sendKeys = shortcutText(DIFF_COMPOSER_SEND_SHORTCUT);
  const githubKeys = shortcutText(DIFF_COMPOSER_GITHUB_SHORTCUT);
  const canSubmit = Boolean(value.trim()) && !disabled && !locked;
  const inputRef = useRef<HTMLTextAreaElement>(null);
  useKeepFocus(inputRef);
  useFocusOnMount(inputRef);
  useLayoutEffect(() => { if (inputRef.current) fitTextarea(inputRef.current); }, [value]);
  return (
    <div className="diff-comment-editor">
      <textarea
        ref={inputRef}
        autoFocus
        {...focusKeepProps}
        aria-label={label}
        placeholder={placeholder}
        data-testid={`${testIdPrefix}-input`}
        value={value}
        rows={2}
        readOnly={locked || held}
        onChange={(e) => { onChange(e.target.value); }}
        onKeyDown={(e) => { handleEditorKeyDown(e, { locked, canSubmit, onCancel, onSubmit, onSendToMain, onPostToGithub }); }}
      />
      <div className="diff-comment-editor-actions">
        <span className="diff-comment-editor-hint" aria-hidden="true">
          <kbd>{submitKeys}</kbd> {submitLabel.toLowerCase()}
          {onSendToMain && <>{" · "}<kbd>{sendKeys}</kbd> send to main chat</>}
          {onPostToGithub !== undefined && <>{" · "}<kbd>{githubKeys}</kbd> comment on GitHub{githubTarget && ` → ${githubTarget}`}</>}
          {" · "}<kbd>esc</kbd> cancel
        </span>
        <div className="diff-comment-editor-buttons">
          <button type="button" title="Cancel (Esc)" disabled={locked} onClick={onCancel}>Cancel</button>
          {onSendToMain && (
            <button type="button" title={`${DIFF_COMPOSER_SEND_SHORTCUT.label} (${sendKeys})`} aria-keyshortcuts="Meta+Shift+Enter" disabled={locked} onClick={onSendToMain}>
              Send to main chat
            </button>
          )}
          {actions}
          <button type="button" data-primary data-testid={`${testIdPrefix}-submit`} title={`${submitLabel} (${submitKeys})`} aria-keyshortcuts="Meta+Enter" disabled={!canSubmit} onClick={onSubmit}>
            {submitLabel}
          </button>
        </div>
      </div>
    </div>
  );
}

export function DiffCommentThread({
  annotation, onSaveDraft, onCancelDraft, onDiscussDraft, onAttachDraft,
  draftAnchor, onGithubPosted, onDiscussionClosed,
}: {
  annotation: ReviewAnnotation;
  onSaveDraft?: (body: string) => void;
  onCancelDraft: () => void;
  onDiscussDraft?: (body: string, links: readonly DiscussionLink[]) => void;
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
            placeholder={onDiscussDraft ? "Ask about selected code…" : "Write a comment…"}
            value={draft}
            onChange={setDraft}
            submitLabel={onDiscussDraft ? (asksOnly ? "Ask" : "Discuss inline") : "Add comment"}
            testIdPrefix="diff-comment-draft"
            onSubmit={submitDraft}
            onSendToMain={onAttachDraft && !asksOnly ? () => { onAttachDraft(draft.trim()); } : undefined}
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
