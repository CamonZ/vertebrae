import { Fragment, useContext, useEffect, useId, useRef, useState, type CSSProperties, type KeyboardEvent } from "react";
import { MarkdownContent } from "../../../shared/MarkdownContent";
import { Badge } from "../../../atoms/Badge";
import { Chip } from "../../../atoms/Chip";
import { formatRelative } from "../../../../utils/formatRelative";
import { isAbsoluteHttpUrl, openExternalUrl } from "../../../../utils/openExternalUrl";
import { ExternalLinkGlyph, GitHubGlyph } from "../../GithubPr";
import { authorOf, avatarHue, driftExplanation, firstLine, initialOf, lineLabel, type PlacedThread } from "./model";
import type { CodeViewHandle } from "@pierre/diffs/react";
import type { ReviewAnnotation } from "../../../thread/toolChange/DiffCommentThread";
import { OUTDATED_TOGGLE_ATTRIBUTE, type GithubDiffThreads } from "./useReviewController";
import { LockGlyph, MiniThread } from "../../SelectionDiscussionThread";
import { selectionLabel, threadPlace, type SelectionThread } from "../../selectionDiscussions";
import { SelectionDiscussionContext, type DiscussionValue } from "../../selectionDiscussionState";
import { canDiscussGithub } from "./githubDiscussion";
import { DIFF_COMPOSER_SEND_SHORTCUT, GITHUB_THREAD_DISCUSS_KEY, shortcutText } from "../../chatShortcuts";
import { isEditableShortcutTarget } from "../../../../utils/keyboard";
import { replySlot, threadLane, threadOffers } from "./threadWrites";
import { useGithubWrites, useWriteSlot } from "./threadWritesContext";
import { GithubComposer, GithubPostButton, WriteFailureAlert } from "./GithubWriteControls";
import "./githubReview.css";

const sendKeys = shortcutText(DIFF_COMPOSER_SEND_SHORTCUT);

function Snippet({ lines, label, edited = [] }: {
  lines: readonly { number: number; text: string; focus: boolean }[];
  label: string;
  edited?: readonly number[];
}) {
  if (lines.length === 0) return null;
  return (
    <pre className="gh-snippet" aria-label={label}>
      {lines.map((line) => (
        <span key={line.number} className="gh-snippet-line" data-focus={line.focus || undefined} data-edited={edited.includes(line.number) || undefined}>
          <span className="gh-snippet-number" aria-hidden="true">{line.number}</span>
          {line.text || " "}
        </span>
      ))}
    </pre>
  );
}

function AnchorNote({ placed }: { placed: PlacedThread }) {
  if (placed.kind === "outdated")
    return (
      <div className="gh-anchor-note" data-kind="outdated">
        <p>
          GitHub marks this thread outdated: the commented code changed in a later push
          {placed.originalLine ? ` (it was line ${String(placed.originalLine)})` : ""}.
        </p>
        <Snippet lines={placed.original} label="Code as originally commented" />
      </div>
    );
  if (placed.kind === "file")
    return placed.shown ? null : <div className="gh-anchor-note"><p>This file is not part of the shown comparison.</p></div>;
  if (placed.kind === "unplaceable")
    return (
      <div className="gh-anchor-note" data-kind="unplaceable">
        <p>
          {placed.reason === "invalid_anchor"
            ? "GitHub’s anchor for this thread does not fit the file here; open it on GitHub to read it in place."
            : "Changes can’t read this file here (binary, too large, or outside the repository); open the thread on GitHub to read it in place."}
        </p>
      </div>
    );
  const text = driftExplanation(placed);
  if (!text) return null;
  return (
    <div className="gh-anchor-note" data-kind={placed.drift.kind}>
      <p>{text}</p>
      {placed.drift.kind === "edited" && <Snippet lines={placed.published} label="Code as published" edited={placed.drift.lines} />}
    </div>
  );
}

function isPlainKey(event: KeyboardEvent<HTMLElement>): boolean {
  return !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey;
}

function isSendToChatKey(event: KeyboardEvent<HTMLElement>): boolean {
  return event.key === "Enter" && event.metaKey && event.shiftKey && !event.altKey && !event.ctrlKey;
}

function resolveThreadKeyAction(
  event: KeyboardEvent<HTMLElement>,
  placed: PlacedThread,
  discussion: DiscussionValue | null,
  onClose: (() => void) | undefined,
  onDiscuss: (ctx: DiscussionValue) => Promise<void>,
): (() => void) | null {
  if (isPlainKey(event)) {
    if (event.key === "Escape") return onClose ?? null;
    if (event.key === GITHUB_THREAD_DISCUSS_KEY && discussion) return () => void onDiscuss(discussion);
    return null;
  }
  return isSendToChatKey(event) && discussion?.canAttachGithub ? () => { discussion.attachGithub(placed); } : null;
}

function handleThreadKeyDown(
  event: KeyboardEvent<HTMLElement>,
  placed: PlacedThread,
  discussion: DiscussionValue | null,
  onClose: (() => void) | undefined,
  onDiscuss: (ctx: DiscussionValue) => Promise<void>,
) {
  if (event.defaultPrevented || isEditableShortcutTarget(event.target)) return;
  const action = resolveThreadKeyAction(event, placed, discussion, onClose, onDiscuss);
  if (!action) return;
  event.preventDefault();
  event.stopPropagation();
  action();
}

function ThreadHeaderControls({ resolved, shown, bodyId, openUrl, onToggleFold, onClose }: {
  resolved: boolean;
  shown: boolean;
  bodyId: string;
  openUrl: string | null;
  onToggleFold: () => void;
  onClose?: () => void;
}) {
  return (
    <>
      {resolved && (
        <button type="button" className="gh-text-button" aria-expanded={shown} aria-controls={shown ? bodyId : undefined} onClick={onToggleFold}>
          {shown ? "Hide" : "Show"}
        </button>
      )}
      {openUrl && (
        <button type="button" className="gh-icon-button gh-open-github" aria-label="Open on GitHub" title="Open on GitHub" onClick={() => { openExternalUrl(openUrl); }}>
          <GitHubGlyph size="xs" /><ExternalLinkGlyph />
        </button>
      )}
      {onClose && (
        <button type="button" className="gh-icon-button" aria-label="Close thread" title="Close thread (Esc)" onClick={onClose}>
          <span aria-hidden="true">×</span>
        </button>
      )}
    </>
  );
}

function ThreadHeader({
  placed, position, url, shown, bodyId, onToggleFold, onClose,
}: {
  placed: PlacedThread;
  position?: { index: number; total: number };
  url: string | undefined;
  shown: boolean;
  bodyId: string;
  onToggleFold: () => void;
  onClose?: () => void;
}) {
  const { thread } = placed;
  const openUrl = url && isAbsoluteHttpUrl(url) ? url : null;
  return (
    <header className="gh-thread-head">
      <GitHubGlyph size="xs" />
      <span className="gh-thread-where">{lineLabel(placed)}</span>
      {position && position.total > 1 && <span className="gh-mute">thread {position.index + 1} of {position.total}</span>}
      {thread.resolved && <Badge intent="success" className="gh-badge">Resolved</Badge>}
      {placed.kind === "outdated" && <Badge intent="neutral" className="gh-badge">Outdated</Badge>}
      <span className="gh-spacer" />
      <ThreadHeaderControls resolved={thread.resolved} shown={shown} bodyId={bodyId} openUrl={openUrl} onToggleFold={onToggleFold} {...(onClose ? { onClose } : {})} />
    </header>
  );
}

function ThreadComments({ placed, bodyId }: { placed: PlacedThread; bodyId: string }) {
  const { thread } = placed;
  return (
    <div id={bodyId}>
      <AnchorNote placed={placed} />
      <ol className="gh-comments">
        {thread.comments.map((comment) => {
          const login = authorOf(comment);
          return (
            <li key={comment.id} className="gh-comment">
              <span className="gh-avatar" aria-hidden="true" style={{ "--gh-hue": avatarHue(login) } as CSSProperties}>
                {initialOf(login)}
              </span>
              <div className="gh-comment-main">
                <div className="gh-comment-meta">
                  <span className="gh-login">{login}</span>
                  {comment.createdAt && <time dateTime={comment.createdAt} title={comment.createdAt}>{formatRelative(comment.createdAt)}</time>}
                </div>
                <div className="gh-comment-body"><MarkdownContent text={comment.body} /></div>
              </div>
            </li>
          );
        })}
      </ol>
      {thread.commentsTruncated && (
        <p className="gh-mute gh-thread-note">Showing the first {thread.comments.length} replies; open GitHub for the rest.</p>
      )}
    </div>
  );
}

export function GithubThreadCard({
  placed,
  position,
  onClose,
  autoFocus = false,
  onFocused,
}: {
  placed: PlacedThread;
  position?: { index: number; total: number };
  onClose?: () => void;
  autoFocus?: boolean;
  onFocused?: () => void;
}) {
  const ref = useRef<HTMLElement>(null);
  const { thread } = placed;
  const first = thread.comments.at(0);
  const author = authorOf(first);
  const [unfolded, setUnfolded] = useState(false);
  const shown = !thread.resolved || unfolded;
  const bodyId = useId();

  useEffect(() => {
    if (!autoFocus || !ref.current) return;
    ref.current.focus({ preventScroll: true });
    onFocused?.();
  }, [autoFocus, onFocused]);

  const discussion = useContext(SelectionDiscussionContext);
  const [startError, setStartError] = useState<string | null>(null);
  const discuss = async (ctx: DiscussionValue) => {
    setStartError(null);
    if (!ctx.canAsk || !canDiscussGithub(placed)) return;
    const result = await ctx.discussGithub(placed);
    if (!result.opened) setStartError(result.error);
  };

  return (
    <section
      ref={ref}
      tabIndex={-1}
      className="gh-thread"
      data-resolved={thread.resolved || undefined}
      data-thread-id={thread.id}
      data-owns-escape={onClose ? "" : undefined}
      aria-label={`GitHub thread from ${author}, ${lineLabel(placed)}`}
      onKeyDown={(e) => { handleThreadKeyDown(e, placed, discussion, onClose, discuss); }}
    >
      <ThreadHeader
        placed={placed}
        {...(position ? { position } : {})}
        url={first?.url}
        shown={shown}
        bodyId={bodyId}
        onToggleFold={() => { setUnfolded(!shown); }}
        {...(onClose ? { onClose } : {})}
      />
      {!shown && (
        <p className="gh-thread-folded gh-mute">
          <span className="gh-login">{author}:</span> {firstLine(first?.body ?? "")}
          {thread.comments.length > 1 && ` · ${String(thread.comments.length - 1)} more`}
        </p>
      )}
      {shown && <ThreadComments placed={placed} bodyId={bodyId} />}
      <LinkedDiscussions placed={placed} onClosed={() => ref.current?.focus({ preventScroll: true })} />
      {startError && <p role="alert" className="gh-thread-error">Couldn’t start the private discussion: {startError}</p>}
      <ThreadReply placed={placed} {...(onClose ? { onEscape: onClose } : {})} />
      <ThreadActions placed={placed} closable={!!onClose} onDiscuss={discuss} />
    </section>
  );
}

function LinkedDiscussions({ placed, onClosed }: { placed: PlacedThread; onClosed: () => void }) {
  const discussion = useContext(SelectionDiscussionContext);
  if (!discussion) return null;
  const linked = discussion.linkedTo(placed.thread.id);
  if (linked.length === 0) return null;
  const inline = linked.find((t) => t.id === discussion.activeId && threadPlace(t) !== "changes");
  const chipLabel = (t: SelectionThread) => {
    const label = selectionLabel(t.anchor);
    return t.links.some(({ kind, threadId }) => kind === "posted" && threadId === placed.thread.id)
      ? `Posted from discussion · ${label}`
      : `Discussion · ${label}`;
  };
  return (
    <>
      <div className="gh-thread-links" role="group" aria-label={`Discussed privately, ${String(linked.length)}`}>
        <span className="gh-thread-links-label">
          <LockGlyph />Discussed privately{linked.length > 1 ? ` ×${String(linked.length)}` : ""}
        </span>
        {linked.map((t) => (
          <Chip
            key={t.id}
            variant="filter"
            active={t.id === discussion.activeId}
            onClick={() => {
              if (discussion.activeId === t.id) discussion.reopen(null);
              else discussion.reopen(t.id, { focus: true, inPlace: threadPlace(t) !== "changes" });
            }}
          >
            {chipLabel(t)}
          </Chip>
        ))}
      </div>
      {inline && <div className="gh-thread-discussion"><MiniThread thread={inline} discussion={discussion} onClosed={onClosed} /></div>}
    </>
  );
}

function ThreadReply({ placed, onEscape }: { placed: PlacedThread; onEscape?: () => void }) {
  const writes = useGithubWrites();
  const { thread } = placed;
  const key = replySlot(thread.id);
  const slot = useWriteSlot(writes?.store, key);
  if (!writes) return null;
  const url = thread.comments.at(0)?.url ?? null;
  const port = writes.port();
  const canResolve = threadOffers(thread, slot).replyAndResolve;
  const audience = `#${String(writes.pr.number)}, ${lineLabel(placed)} · visible to everyone on the PR${writes.viewer ? ` as ${writes.viewer}` : ""}`;
  return (
    <div className="gh-thread-reply">
      <GithubComposer
        store={writes.store}
        slotKey={key}
        title="Reply on GitHub"
        audience={audience}
        textLabel={`Reply to ${authorOf(thread.comments.at(0))} on GitHub`}
        placeholder="Write a reply…"
        posts={[
          { label: "Reply on GitHub", plan: { kind: "reply", threadId: thread.id, resolve: false } },
          ...(canResolve ? [{ label: "Reply and resolve", plan: { kind: "reply", threadId: thread.id, resolve: true }, primary: true } as const] : []),
        ]}
        port={port}
        url={url}
        {...(onEscape ? { onEscape } : {})}
      />
      {slot.failure && threadLane(slot.failure) && (
        <WriteFailureAlert failure={slot.failure} draftKept={false} url={url} pending={slot.pending !== null} onRetry={() => void writes.store.retry(key, port)} />
      )}
    </div>
  );
}

const TOGGLE_COPY = {
  resolve: { title: "Resolve the thread on GitHub", idle: "Resolve", pending: "Resolving…" },
  reopen: { title: "Reopen the thread on GitHub", idle: "Reopen", pending: "Reopening…" },
} as const;

function GithubThreadButtons({ placed, offers }: { placed: PlacedThread; offers: ReturnType<typeof threadOffers> }) {
  const writes = useGithubWrites();
  const key = replySlot(placed.thread.id);
  const slot = useWriteSlot(writes?.store, key);
  if (!writes) return null;
  const { toggle } = offers;
  const { pending } = slot;
  return (
    <>
      {offers.reply && (
        <GithubPostButton disabled={pending !== null} onClick={() => { writes.store.open(key); }}>Reply on GitHub</GithubPostButton>
      )}
      {toggle && (
        <GithubPostButton
          pending={pending === toggle}
          disabled={pending !== null}
          title={TOGGLE_COPY[toggle].title}
          onClick={() => void writes.store.post(key, { kind: toggle, threadId: placed.thread.id }, writes.port())}
        >
          {pending === toggle ? TOGGLE_COPY[toggle].pending : TOGGLE_COPY[toggle].idle}
        </GithubPostButton>
      )}
    </>
  );
}

function buildActionHints(canDiscuss: boolean, discussLabel: string, canSend: boolean, closable: boolean) {
  const hints: (readonly [string, string])[] = [];
  if (canDiscuss) hints.push([GITHUB_THREAD_DISCUSS_KEY, discussLabel]);
  if (canSend) hints.push([sendKeys, "Send to main chat"]);
  if (closable) hints.push(["esc", "Close"]);
  return hints;
}

function DiscussionActionButtons({
  placed, discussion, canSend, canDiscuss, discussLabel, onDiscuss,
}: {
  placed: PlacedThread;
  discussion: DiscussionValue | null;
  canSend: boolean;
  canDiscuss: boolean;
  discussLabel: string;
  onDiscuss: (discussion: DiscussionValue) => Promise<void>;
}) {
  const [starting, setStarting] = useState(false);
  if (!discussion) return null;
  return (
    <>
      {canSend && (
        <button type="button" title={`Send to main chat (${sendKeys})`} aria-keyshortcuts="Meta+Shift+Enter" onClick={() => { discussion.attachGithub(placed); }}>
          Send to main chat
        </button>
      )}
      {canDiscuss && (
        <button
          type="button"
          data-primary
          disabled={starting}
          aria-busy={starting || undefined}
          title={`${discussLabel} (${GITHUB_THREAD_DISCUSS_KEY})`}
          aria-keyshortcuts={GITHUB_THREAD_DISCUSS_KEY}
          onClick={() => { setStarting(true); void onDiscuss(discussion).finally(() => { setStarting(false); }); }}
        >
          {discussLabel}
        </button>
      )}
    </>
  );
}

function computeActionCapabilities(
  placed: PlacedThread,
  discussion: DiscussionValue | null,
  writes: ReturnType<typeof useGithubWrites>,
  offers: ReturnType<typeof threadOffers>,
) {
  const linked = discussion?.linkedTo(placed.thread.id).length ?? 0;
  const canDiscuss = Boolean(discussion && discussion.canAsk && canDiscussGithub(placed));
  const canSend = Boolean(discussion?.canAttachGithub);
  const canWrite = Boolean(writes && (offers.reply || offers.toggle !== null));
  const discussLabel = linked > 0 ? "New discussion" : "Discuss privately";
  return { canDiscuss, canSend, canWrite, discussLabel };
}

function ThreadActions({ placed, closable, onDiscuss }: { placed: PlacedThread; closable: boolean; onDiscuss: (discussion: DiscussionValue) => Promise<void> }) {
  const discussion = useContext(SelectionDiscussionContext);
  const writes = useGithubWrites();
  const slot = useWriteSlot(writes?.store, replySlot(placed.thread.id));
  const offers = threadOffers(placed.thread, slot);
  const { canDiscuss, canSend, canWrite, discussLabel } = computeActionCapabilities(placed, discussion, writes, offers);
  if (!canDiscuss && !canSend && !canWrite) return null;
  const hints = buildActionHints(canDiscuss, discussLabel, canSend, closable);
  return (
    <footer className="gh-thread-foot diff-comment-editor-actions">
      <span className="diff-comment-editor-hint" aria-hidden="true">
        {hints.map(([keys, label], i) => <Fragment key={label}>{i > 0 && " · "}<kbd>{keys}</kbd> {label.toLowerCase()}</Fragment>)}
      </span>
      <div className="diff-comment-editor-buttons">
        {canWrite && <GithubThreadButtons placed={placed} offers={offers} />}
        <DiscussionActionButtons placed={placed} discussion={discussion} canSend={canSend} canDiscuss={canDiscuss} discussLabel={discussLabel} onDiscuss={onDiscuss} />
      </div>
    </footer>
  );
}

export function GithubThreadGroup({
  threads, onClose, focusThreadId, onFocused, label,
}: {
  threads: readonly PlacedThread[];
  onClose: (threadId: string) => void;
  focusThreadId?: string | null;
  onFocused?: () => void;
  label: string;
}) {
  return (
    <div className="gh-thread-group" role="group" aria-label={label}>
      {threads.map((placed, index) => (
        <GithubThreadCard
          key={placed.thread.id}
          placed={placed}
          position={{ index, total: threads.length }}
          autoFocus={placed.thread.id === focusThreadId}
          {...(onFocused ? { onFocused } : {})}
          onClose={() => { onClose(placed.thread.id); }}
        />
      ))}
    </div>
  );
}

export function OutdatedToggle({ path, count, open, onToggle }: { path: string; count: number; open: boolean; onToggle: () => void }) {
  return (
    <button
      type="button"
      className="gh-outdated-toggle"
      aria-expanded={open}
      title="GitHub threads on code that changed after they were written"
      {...{ [OUTDATED_TOGGLE_ATTRIBUTE]: path }}
      onClick={onToggle}
    >
      Outdated {count}
    </button>
  );
}

export function GithubAnnotationThreads({
  github, path, lineNumber, metadata, view,
}: {
  github: GithubDiffThreads;
  path: string;
  lineNumber: number;
  metadata: ReviewAnnotation;
  view: Pick<CodeViewHandle<ReviewAnnotation, undefined>, "scrollTo"> | null;
}) {
  const onClose = (threadId: string) => {
    const placed = github.model.byThread.get(threadId);
    github.closeThread(threadId);
    if (placed?.kind === "line")
      view?.scrollTo({ type: "line", id: placed.thread.anchor.path, lineNumber: placed.line, side: placed.side, align: "nearest" });
  };
  const onFocused = () => { github.focused(); };
  const isOpen = ({ thread }: { thread: { id: string } }) => github.openThreads.has(thread.id);
  const line = metadata.githubMarker ? (github.model.markerByKey.get(metadata.githubMarker)?.threads ?? []).filter(isOpen) : [];
  const outdated = metadata.githubOutdated ? (github.model.outdatedByPath.get(path) ?? []).filter(isOpen) : [];
  return (
    <>
      {line.length > 0 && <GithubThreadGroup label={`GitHub threads on line ${String(lineNumber)}`} threads={line} focusThreadId={github.focusThreadId} onFocused={onFocused} onClose={onClose} />}
      {outdated.length > 0 && <GithubThreadGroup label={`Outdated GitHub threads in ${path}`} threads={outdated} focusThreadId={github.focusThreadId} onFocused={onFocused} onClose={onClose} />}
    </>
  );
}

export function GithubOutdatedPill({ github, path, onExpand }: { github: GithubDiffThreads; path: string; onExpand: () => void }) {
  const outdated = github.model.outdatedByPath.get(path) ?? [];
  if (outdated.length === 0) return null;
  return (
    <OutdatedToggle
      path={path}
      count={outdated.length}
      open={outdated.some(({ thread }) => github.openThreads.has(thread.id))}
      onToggle={() => { onExpand(); github.toggleOutdated(path); }}
    />
  );
}
