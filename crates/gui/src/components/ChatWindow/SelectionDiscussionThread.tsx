import { phaseOf } from "../../chat/sessionPhase";
import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { useInlineScrollFollow } from "./useInlineScrollFollow";
import { usePreferencesStore } from "../../stores/preferencesStore";
import { ThinkingIndicator } from "./ThinkingIndicator";
import { getLocalChatLifecycle, useChatStore, type ActiveChatTurn } from "../../stores/chatStore";
import {
  EMPTY_DISCUSSION_DRAFT,
  anchorNotice,
  contextThreads,
  selectionLabel,
  type CodeSelection,
  type DiscussionDraft,
  type DiscussionLink,
  type DiscussionState,
} from "./selectionDiscussions";
import { useGithubWrites } from "./workspace/githubReview/threadWritesContext";
import { authorOf } from "./workspace/githubReview/model";
import { Chip } from "../atoms/Chip";
import { DiscussionTranscript } from "./DiscussionTranscript";
import { PendingCommentChips } from "./PendingCommentChips";
import { paneStop, paneStops } from "../../panes/paneAttributes";
import { formatTextCommentsForReply, type TextSelectionAnchor } from "./assistantTextComments";
import { collapseTurns, earlierTurnsLabel } from "./discussionTurns";
import {
  DISCUSSION_ASK_SHORTCUT,
  DISCUSSION_COLLAPSE_SHORTCUT,
  DISCUSSION_EDIT_SHORTCUT,
  DISCUSSION_SEND_SHORTCUT,
  DISCUSSION_OPEN_KEY,
  matchesChatShortcut,
  shortcutText,
} from "./chatShortcuts";
import {
  SelectionDiscussionModelContext,
  SelectionDiscussionContext,
  type DiscussionValue,
} from "./selectionDiscussionState";
import { focusKeepProps } from "../../utils/focusKeep";
import { useKeepFocus } from "../../hooks/useKeepFocus";
import { OWNS_ESCAPE_ATTRIBUTE } from "../../hooks/useGlassPanel";
import { useDiscussionGithub } from "./workspace/githubReview/DiscussionGithub";
import { DraftOwnerContext, questionDraft } from "../../dictation/drafts";
import { commentEditorProps, useDraftDictation } from "../../dictation/useDraftDictation";
import { CommentDictation, CommentDictationButton } from "./CommentDictation";
import { DeleteDiscussionButton } from "./DeleteDiscussionButton";

const collapseKeys = shortcutText(DISCUSSION_COLLAPSE_SHORTCUT);
const askKeys = shortcutText(DISCUSSION_ASK_SHORTCUT);
const sendKeys = shortcutText(DISCUSSION_SEND_SHORTCUT);
const editKeys = shortcutText(DISCUSSION_EDIT_SHORTCUT);
const NO_MESSAGES: never[] = [];

const Icon16 = ({ d, round }: { d: string; round?: boolean }) => (
  <svg
    width="16"
    height="16"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    strokeWidth="1.5"
    strokeLinecap={round ? "round" : undefined}
    strokeLinejoin={round ? "round" : undefined}
    aria-hidden="true"
  >
    <path d={d} />
  </svg>
);

export function InlineSelectionDiscussion({
  threadId,
  onClosed,
}: {
  threadId: string;
  onClosed?(anchor: CodeSelection): void;
}) {
  const discussion = useContext(SelectionDiscussionContext);
  const thread = discussion?.threads.find((t) => t.id === threadId);
  if (!thread || !discussion) return null;
  const notice = anchorNotice(thread.status);

  return discussion.activeId === thread.id ? (
    <MiniThread
      key={thread.id}
      thread={thread}
      discussion={discussion}
      onClosed={thread.status.kind === "inline" ? onClosed : undefined}
    />
  ) : (
    <button
      type="button"
      className="selection-mini-marker"
      aria-label="Reopen selection discussion"
      title={`Open discussion (${DISCUSSION_OPEN_KEY.toUpperCase()} on its line)`}
      aria-keyshortcuts={DISCUSSION_OPEN_KEY}
      onClick={() => { discussion.reopen(thread.id, { focus: true }); }}
    >
      Discussion · {thread.question ?? selectionLabel(thread.anchor)}
      {notice && ` · ${notice.marker}`}
    </button>
  );
}

export function MiniThread({
  thread,
  discussion,
  onClosed,
  code,
}: {
  thread: DiscussionState["threads"][number];
  discussion: DiscussionValue;
  onClosed?(anchor: CodeSelection): void;
  code?: ReactNode;
}) {
  const draft = useSyncExternalStore(discussion.subscribeDrafts, () => discussion.draft(thread.id));
  const setDraft = (next: DiscussionDraft) => { discussion.setDraft(thread.id, next); };
  const { question, comments } = draft;
  const github = contextThreads(thread).length > 0;
  const composerRef = useRef<HTMLTextAreaElement>(null);
  const dictation = useDraftDictation(questionDraft(useContext(DraftOwnerContext), discussion, thread.id), composerRef);
  const transcriptRef = useRef<HTMLDivElement>(null);
  const transcriptOf = useCallback(() => transcriptRef.current, []);
  const [activeCommentId, setActiveCommentId] = useState<string | null>(null);
  const [openCommentRequest, setOpenCommentRequest] = useState<{ id: string; nonce: number } | null>(null);
  useKeepFocus(composerRef);

  const thinkingStyle = usePreferencesStore((s) => s.thinkingIndicatorStyle);
  const choice = useContext(SelectionDiscussionModelContext);
  const session = useChatStore((s) => (thread.sessionId ? s.sessions[thread.sessionId] : undefined));
  const activeTurn = session ? phaseOf(session).turn : null;
  const cardRef = useInlineScrollFollow(activeTurn?.localId);
  const failed = getLocalChatLifecycle(session) === "error";
  const announcement = useTurnAnnouncement(activeTurn, failed);
  const notice = anchorNotice(thread.status);
  const githubWrite = useDiscussionGithub(thread, discussion, session?.messages ?? NO_MESSAGES);

  const { focusRequest, focusTaken, focusLeft } = discussion;
  useLayoutEffect(() => {
    const composer = composerRef.current;
    return () => {
      if (composer && document.activeElement === composer) focusLeft?.(thread.id);
    };
  }, [focusLeft, thread.id]);
  useEffect(() => {
    if (focusRequest !== thread.id) return;
    const focus = () => {
      const composer = composerRef.current;
      if (!composer || document.activeElement === composer) return;
      composer.focus();
      composer.setSelectionRange(composer.value.length, composer.value.length);
    };
    focus();
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => {
        focus();
        // WebKit focuses a box the diff has yet to place without giving it a
        // caret, and then drops what is typed.
        const composer = composerRef.current;
        if (composer && document.activeElement === composer)
          composer.setSelectionRange(composer.selectionStart, composer.selectionEnd);
        focusTaken(thread.id);
      });
    });
    return () => { cancelAnimationFrame(frame); };
  }, [focusRequest, focusTaken, thread.id]);

  const collapsed = discussion.collapsed.has(thread.id);
  const turns = collapsed && session ? collapseTurns(session.messages) : null;
  const hidden = turns && turns.earlier > 0 ? turns : null;
  const toggleCollapsed = () => { discussion.toggleCollapsed(thread.id); };
  const close = () => {
    discussion.reopen(null);
    onClosed?.(thread.anchor);
  };
  const unreadable = thread.status.kind === "unreadable";
  const { editing } = discussion;
  const edits = discussion.editsOf?.(thread.id);
  const underWay = edits?.underWay ?? null;
  const canAsk = !unreadable && !activeTurn && !underWay && (!!question.trim() || comments.length > 0) && !choice?.error;
  const deliver = (send: (id: string, text: string) => void) => {
    if (!canAsk) return;
    send(thread.id, comments.length ? formatTextCommentsForReply(comments, question) : question);
    setDraft(EMPTY_DISCUSSION_DRAFT);
    // The button pressed is disabled next, which would leave the focus nowhere.
    composerRef.current?.focus();
  };
  const ask = () => { deliver((id, text) => { discussion.send(id, text); }); };
  const edit = editing && (() => { deliver((id, text) => { editing.ask(id, text); }); });

  const addComment = (anchor: TextSelectionAnchor, body: string) => {
    setDraft({ ...draft, comments: [...comments, { ...anchor, kind: "text", id: crypto.randomUUID(), body }] });
    requestAnimationFrame(() => {
      if (document.activeElement === document.body) composerRef.current?.focus();
    });
  };
  const updateComment = (id: string, body: string) => {
    setDraft({ ...draft, comments: comments.map((c) => (c.id === id ? { ...c, body } : c)) });
  };
  const removeComment = (id: string) => {
    setDraft({ ...draft, comments: comments.filter((c) => c.id !== id) });
  };
  const commentNumbers = useMemo(() => new Map(comments.map((c, i) => [c.id, i + 1])), [comments]);
  const openComment = useCallback((id: string) => {
    setOpenCommentRequest((cur) => ({ id, nonce: (cur?.nonce ?? 0) + 1 }));
  }, []);
  const focusComposer = () => composerRef.current?.focus();
  const sendCommentToMain =
    discussion.commentToMain && !unreadable
      ? (anchor: TextSelectionAnchor, body: string) => { discussion.commentToMain?.(thread.id, anchor, body); }
      : undefined;

  const { attachThread } = discussion;
  const sendToMain =
    attachThread &&
    (() => {
      if (unreadable) return;
      attachThread(thread.id, question);
      if (!github) setDraft({ ...draft, question: "" });
    });

  const anchorLabel = selectionLabel(thread.anchor);

  return (
    <section
      ref={cardRef}
      className="selection-mini-thread"
      data-private={github ? "" : undefined}
      aria-label="Selection discussion"
      data-testid="selection-mini-thread"
      {...{ [OWNS_ESCAPE_ATTRIBUTE]: "" }}
      {...paneStops}
      onKeyDown={(event) => {
        if (event.defaultPrevented || event.nativeEvent.isComposing) return;
        if (matchesChatShortcut(event, DISCUSSION_COLLAPSE_SHORTCUT)) {
          event.preventDefault();
          if (!event.repeat) toggleCollapsed();
          return;
        }
        if (event.key !== "Escape" || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
        event.preventDefault();
        close();
      }}
      onClick={(event) => {
        if (
          thread.status.kind !== "inline" ||
          event.currentTarget.ownerDocument.getSelection()?.isCollapsed === false ||
          (event.target instanceof Element && event.target.closest("button, a, input, textarea, select, pre"))
        )
          return;
        discussion.select(thread.anchor);
      }}
    >
      <header className="selection-mini-header">
        <button
          type="button"
          className="selection-mini-anchor"
          disabled={thread.status.kind !== "inline"}
          aria-label={`Highlight selected code: ${anchorLabel}`}
          title="Highlight selected code"
          onClick={() => { discussion.select(thread.anchor); }}
        >
          <Icon16 d="m8 8-4 4 4 4m8-8 4 4-4 4m-3-10-2 20" />
          <span>{anchorLabel}</span>
        </button>
        {notice && <span className="selection-mini-outdated" role="status">{notice.label}</span>}
        <button
          type="button"
          className="selection-mini-close"
          aria-label={collapsed ? "Show all turns" : "Show only the latest response"}
          aria-pressed={collapsed}
          aria-keyshortcuts="Meta+Shift+E"
          title={`${collapsed ? "Show all turns" : "Show only the latest response"} (${collapseKeys})`}
          onClick={toggleCollapsed}
        >
          <Icon16 d={collapsed ? "m7 9 5-5 5 5M7 15l5 5 5-5" : "m7 4 5 5 5-5M7 20l5-5 5 5"} round />
        </button>
        <DeleteDiscussionButton label={anchorLabel} onDelete={() => discussion.deleteDiscussion(thread.id)} />
        <button
          type="button"
          className="selection-mini-close"
          aria-label="Close discussion"
          aria-keyshortcuts="Escape"
          title="Close discussion (Esc)"
          onClick={close}
        >
          <Icon16 d="m6 6 12 12M6 18 18 6" round />
        </button>
      </header>
      <DiscussionLinks thread={thread} discussion={discussion} />
      {code}
      {thread.status.kind !== "inline" && thread.status.kind !== "unreadable" && (
        <pre aria-label="Original selected code">{thread.git.original.code}</pre>
      )}
      <DiscussionModelNotice />
      <DiscussionTranscript
        viewportRef={transcriptRef}
        session={session}
        messages={hidden?.latest ?? session?.messages ?? NO_MESSAGES}
        earlier={
          hidden && (
            <button
              type="button"
              className="selection-mini-earlier"
              title={`Show all turns (${collapseKeys})`}
              onClick={toggleCollapsed}
            >
              <span aria-hidden="true">▸</span>
              {earlierTurnsLabel(hidden.earlier)}
            </button>
          )
        }
        discussionId={thread.id}
        comments={comments}
        activeCommentId={activeCommentId}
        commentNumbers={commentNumbers}
        onOpenComment={openComment}
        onExit={focusComposer}
        onAddComment={addComment}
        onSendToMain={sendCommentToMain}
      />
      {activeTurn ? (
        <div className="selection-mini-thinking">
          <ThinkingIndicator label={activeTurn.phase === "stopping" ? "Stopping…" : (underWay ?? undefined)} style={thinkingStyle} />
        </div>
      ) : (
        underWay && <p role="status">{underWay}</p>
      )}
      {edits?.made}
      <p className="sr-only" data-testid="selection-mini-announcement" role="status" aria-live="polite" aria-atomic="true">
        {announcement}
      </p>
      {failed && <p role="alert">Discussion failed.</p>}
      <form
        className="diff-comment-editor selection-mini-composer"
        {...commentEditorProps}
        onKeyDown={dictation.holdToDictate}
        onSubmit={(e) => {
          e.preventDefault();
          ask();
        }}
      >
        <div className="selection-mini-input" data-focus-halo="within">
          {comments.length > 0 && (
            <PendingCommentChips
              pendingComments={comments}
              destination="question"
              testId="selection-mini-pending-comments"
              onUpdateComment={updateComment}
              onRemoveComment={removeComment}
              onActiveCommentChange={setActiveCommentId}
              openCommentRequest={openCommentRequest}
              transcriptOf={transcriptOf}
              onEmptied={focusComposer}
            />
          )}
          <textarea
            ref={composerRef}
            {...focusKeepProps}
            {...paneStop}
            aria-label="Ask about selected code"
            value={question}
            onChange={(e) => {
              dictation.edited(e.target.value, e.target.selectionEnd);
              setDraft({ ...draft, question: e.target.value });
            }}
            rows={3}
            placeholder={
              editing
                ? "Ask, or say what to change…"
                : github && !session?.messages.length
                ? "Ask privately about these lines and the thread…"
                : "Ask a follow-up question…"
            }
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing) return;
              if (event.key !== "Enter" || !(event.metaKey || event.ctrlKey)) return;
              event.preventDefault();
              if (event.repeat) return;
              if (event.shiftKey) (edit ?? sendToMain)?.();
              else ask();
            }}
          />
          <CommentDictation dictation={dictation} />
        </div>
        <div className="diff-comment-editor-actions selection-mini-actions">
          <CommentDictationButton dictation={dictation} />
          {activeTurn && (
            <button
              type="button"
              disabled={activeTurn.phase === "stopping"}
              onClick={() => { discussion.cancel(thread.id); }}
            >
              {underWay ? "Stop the edit" : "Cancel response"}
            </button>
          )}
          {githubWrite.action}
          {sendToMain && (
            <button
              type="button"
              disabled={unreadable}
              title={`Send to main chat (${sendKeys})`}
              aria-keyshortcuts="Meta+Shift+Enter"
              onClick={sendToMain}
            >
              Send to main chat
            </button>
          )}
          {edit && (
            <button
              type="button"
              disabled={!canAsk}
              title={`Lets the agent change the code (${editKeys})`}
              aria-keyshortcuts="Meta+Shift+Enter"
              onClick={edit}
            >
              Edit code
            </button>
          )}
          <button type="submit" data-primary disabled={!canAsk} title={`Ask (${askKeys})`} aria-keyshortcuts="Meta+Enter">
            Ask
          </button>
        </div>
      </form>
      {githubWrite.composer}
    </section>
  );
}

function postedNote(links: readonly DiscussionLink[]): string | null {
  const posted = links.filter((l) => l.kind === "posted");
  if (posted.some((l) => !l.commentId)) return "started here";
  if (posted.length === 0) return null;
  return posted.length === 1 ? "replied here" : `replied here ×${String(posted.length)}`;
}

function DiscussionLinks({
  thread,
  discussion,
}: {
  thread: DiscussionState["threads"][number];
  discussion: DiscussionValue;
}) {
  const writes = useGithubWrites();
  const byThread = new Map<string, DiscussionLink[]>();
  for (const link of thread.links) byThread.set(link.threadId, [...(byThread.get(link.threadId) ?? []), link]);
  if (byThread.size === 0) return null;
  const author = (threadId: string) => {
    const github = writes?.threads.threads.find(({ id }) => id === threadId);
    return github ? `@${authorOf(github.comments[0])}` : "a GitHub user";
  };
  return (
    <div className="selection-mini-links" role="group" aria-label="Linked GitHub threads">
      <LockGlyph />
      {[...byThread].map(([threadId, links]) => {
        const context = links.find((l) => l.kind === "context");
        const note = postedNote(links);
        const label = (
          <span>
            {context ? "Reads thread" : "Thread"} by {author(threadId)}
            {note && ` · ${note}`}
          </span>
        );
        return context ? (
          <Chip
            key={threadId}
            variant="input"
            dismissLabel={`Stop reading the thread by ${author(threadId)}`}
            onDismiss={() => void discussion.unlink(thread.id, context)}
          >
            {label}
          </Chip>
        ) : (
          <Chip key={threadId}>{label}</Chip>
        );
      })}
    </div>
  );
}

export function LockGlyph() {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <rect x="5" y="11" width="14" height="9" rx="2" />
      <path d="M8 11V8a4 4 0 0 1 8 0v3" />
    </svg>
  );
}

function useTurnAnnouncement(activeTurn: ActiveChatTurn | null, failed: boolean): string {
  const [announcement, setAnnouncement] = useState("");
  const previous = useRef(activeTurn);
  useEffect(() => {
    const ended = previous.current;
    previous.current = activeTurn;
    if (activeTurn) setAnnouncement("");
    else if (ended)
      setAnnouncement(failed ? "Discussion failed." : ended.phase === "stopping" ? "Reply cancelled." : "Reply complete.");
  }, [activeTurn, failed]);
  return announcement;
}

export function DiscussionModelNotice() {
  const choice = useContext(SelectionDiscussionModelContext);
  if (!choice?.error) return null;
  const at = choice.error.indexOf("Open Settings");
  const reason = at > 0 ? choice.error.slice(0, at).trim() : choice.error;
  const fix = at > 0 ? choice.error.slice(at) : "";
  return (
    <p role="alert" className="selection-model-notice" data-tone="warn">
      <span className="selection-model-notice-dot" aria-hidden="true" />
      <span className="selection-model-notice-text">
        <span>{reason}</span>
        {fix && <span className="selection-model-notice-fix"> {fix}</span>}
      </span>
    </p>
  );
}
