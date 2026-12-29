/**
 * Controls that post to GitHub: neutral, with the GitHub glyph (private
 * Vertebrae actions keep the accent). Every post names its target, PR and
 * lines, and its audience before it is sent, and only a click or ⌘↵ sends it.
 */
import { useContext, useEffect, useRef, useState, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import { ExternalLinkGlyph, GitHubGlyph } from "../../GithubPr";
import { isAbsoluteHttpUrl, openExternalUrl } from "../../../../utils/openExternalUrl";
import {
  threadLane,
  type ThreadWrites,
  type UnlinkedPost,
  type WriteFailure,
  type WritePlan,
  type WritePort,
} from "./threadWrites";
import { DraftOwnerContext, githubDraft } from "../../../../dictation/drafts";
import { commentEditorProps, useDraftDictation } from "../../../../dictation/useDraftDictation";
import { CommentDictation, CommentDictationButton } from "../../CommentDictation";
import { useWriteSlot } from "./threadWritesContext";
import { DIFF_COMPOSER_SUBMIT_SHORTCUT, shortcutText } from "../../chatShortcuts";

export function GithubPostButton({
  children, onClick, primary = false, pending = false, disabled = false, title, keyShortcuts,
}: {
  children: ReactNode;
  onClick: () => void;
  primary?: boolean;
  pending?: boolean;
  disabled?: boolean;
  title?: string;
  keyShortcuts?: string;
}) {
  return (
    <button
      type="button"
      className="gh-post-button"
      data-github-primary={primary || undefined}
      disabled={disabled || pending}
      aria-busy={pending || undefined}
      title={title}
      aria-keyshortcuts={keyShortcuts}
      onClick={onClick}
    >
      {pending ? <span className="gh-spinner" aria-hidden="true" /> : <GitHubGlyph size="xs" />}
      {children}
    </button>
  );
}

/** Opens `url` on GitHub, where the user can act when Vertebrae cannot. */
export function OnGithubLink({ url, children }: { url: string | null; children: ReactNode }) {
  if (!url || !isAbsoluteHttpUrl(url)) return null;
  return (
    <button type="button" className="gh-text-button gh-inline" onClick={() => { openExternalUrl(url); }}>
      {children}
      <ExternalLinkGlyph />
    </button>
  );
}

const VERB = { reply: "Reply", resolve: "Resolve", reopen: "Reopen", start: "Comment" } as const;

function failureTitle(failure: WriteFailure, verb: string, noun: string, posts: boolean): string {
  if (failure.replied) return "Reply posted. Resolve failed.";
  switch (failure.kind) {
    case "forbidden": return `GitHub refused the ${noun}.`;
    case "rejected": return `The ${noun} wasn’t sent.`;
    case "ambiguous":
    case "unconfirmed": return `GitHub didn’t confirm the ${noun}.`;
    case "transient": return posts ? `${verb} didn’t post.` : `${verb} failed.`;
  }
}

function failureDetail(failure: WriteFailure, posts: boolean, draftKept: boolean): string {
  switch (failure.kind) {
    case "forbidden": return "GitHub returned 403: you can’t do this here, so retrying can’t help.";
    case "rejected": return `${failure.message}${posts && draftKept ? " Change the text and post again." : ""}`;
    case "ambiguous": return `It may have ${posts ? "posted" : "applied"}; retrying checks the thread first so nothing posts twice.`;
    case "unconfirmed":
    case "transient": return failure.message;
  }
}

function failureText(failure: WriteFailure, draftKept: boolean): { title: string; detail: string } {
  const verb = VERB[failure.sent.kind];
  const noun = verb.toLowerCase();
  const posts = failure.sent.kind === "reply" || failure.sent.kind === "start";
  const kept = failure.replied ? " Your reply is kept." : draftKept ? " Your draft is kept." : "";
  return {
    title: failureTitle(failure, verb, noun, posts),
    detail: failureDetail(failure, posts, draftKept) + kept,
  };
}

/**
 * A failed write. A 403 or a rejected write never offers Retry, only the
 * way round on GitHub; an ambiguous write's Retry checks the thread first.
 */
export function WriteFailureAlert({
  failure, draftKept, url, pending, onRetry,
}: {
  failure: WriteFailure;
  draftKept: boolean;
  url: string | null;
  pending: boolean;
  onRetry: () => void;
}) {
  const { title, detail } = failureText(failure, draftKept);
  const verb = VERB[failure.sent.kind];
  const retry = failure.kind === "transient" ? `Retry ${verb.toLowerCase()}` : failure.kind === "ambiguous" ? "Check thread and retry" : null;
  return (
    <div className="gh-write-alert" role="alert">
      <p><strong>{title}</strong> {detail}</p>
      <div className="gh-write-alert-actions">
        {retry && (
          <button type="button" className="gh-text-button" disabled={pending} aria-busy={pending || undefined} onClick={onRetry}>
            {retry}
          </button>
        )}
        <OnGithubLink url={url}>{verb} on GitHub</OnGithubLink>
      </div>
    </div>
  );
}

function UnlinkedPostAlert({ unlinked, onLink }: { unlinked: UnlinkedPost; onLink: () => void }) {
  const what = unlinked.post.kind === "start" ? "Comment" : "Reply";
  return (
    <div className="gh-write-alert" role="alert">
      <p>
        <strong>{what} posted on GitHub. The discussion isn’t linked to it.</strong>{" "}
        {unlinked.message || "Saving the link failed."} Linking again doesn’t post anything.
      </p>
      <div className="gh-write-alert-actions">
        <button type="button" className="gh-text-button" disabled={unlinked.linking} aria-busy={unlinked.linking || undefined} onClick={onLink}>
          Link discussion
        </button>
      </div>
    </div>
  );
}

export function UnlinkedSlotAlert({ store, slotKey, port }: { store: ThreadWrites; slotKey: string; port: WritePort }) {
  const { unlinked } = useWriteSlot(store, slotKey);
  if (!unlinked) return null;
  return <UnlinkedPostAlert unlinked={unlinked} onLink={() => void store.relink(slotKey, port)} />;
}

export interface ComposerPost {
  label: string;
  plan: WritePlan;
  primary?: boolean;
}

function handleComposerKeyDown(
  event: KeyboardEvent<HTMLTextAreaElement>,
  canSubmit: boolean,
  onSubmit: () => void,
  onEscape?: () => void,
) {
  if (event.nativeEvent.isComposing) return;
  if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
    event.preventDefault();
    event.stopPropagation();
    if (!event.repeat && canSubmit) onSubmit();
  } else if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    onEscape?.();
  }
}

interface GithubComposerProps {
  store: ThreadWrites;
  slotKey: string;
  title: string;
  audience: string;
  textLabel: string;
  placeholder: string;
  posts: readonly ComposerPost[];
  port: WritePort;
  url: string | null;
  onEscape?: () => void;
}

export function GithubComposer(props: GithubComposerProps) {
  const { store, slotKey, title, port } = props;
  const slot = useWriteSlot(store, slotKey);
  const { draft } = slot;
  const open = draft !== null;
  const undo = useRef<HTMLButtonElement>(null);
  const discarding = useRef(false);
  // Read by the editor when it mounts, before this changes.
  const openedLater = useRef(!open);
  useEffect(() => {
    if (!open && discarding.current) undo.current?.focus({ preventScroll: true });
    discarding.current = false;
    openedLater.current = !open;
  }, [open]);

  if (draft !== null) return (
    <GithubEditor {...props} draft={draft} takesFocus={openedLater} onDiscard={() => { discarding.current = true; store.discard(slotKey); }} />
  );
  if (slot.discarded === null && !slot.unlinked) return null;
  return (
    <>
      <UnlinkedSlotAlert store={store} slotKey={slotKey} port={port} />
      {slot.discarded !== null && (
        <p className="gh-undo-row" role="status">
          {title} draft discarded.
          <button ref={undo} type="button" className="gh-text-button" onClick={() => { store.undo(slotKey); }}>Undo</button>
        </p>
      )}
    </>
  );
}

function GithubEditor({
  store, slotKey, title, audience, textLabel, placeholder, posts, port, url, onEscape, draft, takesFocus, onDiscard,
}: GithubComposerProps & { draft: string; takesFocus: RefObject<boolean>; onDiscard: () => void }) {
  const slot = useWriteSlot(store, slotKey);
  const [posted, setPosted] = useState<string | null>(null);
  const section = useRef<HTMLElement>(null);
  const text = useRef<HTMLTextAreaElement>(null);
  const dictation = useDraftDictation(githubDraft(useContext(DraftOwnerContext), store, slotKey), text);
  useEffect(() => {
    if (!takesFocus.current) return;
    (section.current as Partial<HTMLElement> | null)?.scrollIntoView?.({ block: "nearest" });
    text.current?.focus({ preventScroll: true });
  }, [takesFocus]);

  const busy = slot.pending !== null;
  const empty = !draft.trim();
  const primary = posts.find((p) => p.primary) ?? posts.at(0);
  const post = ({ label, plan }: ComposerPost) => { setPosted(label); void store.post(slotKey, plan, port); };
  const hint = busy
    ? "Posting…"
    : `${primary ? `${shortcutText(DIFF_COMPOSER_SUBMIT_SHORTCUT)} ${primary.label.toLowerCase()} · ` : ""}draft kept if you close`;

  return (
    <section ref={section} className="gh-composer" aria-label={title} {...commentEditorProps} onKeyDown={dictation.holdToDictate}>
      <UnlinkedSlotAlert store={store} slotKey={slotKey} port={port} />
      <header className="gh-composer-head">
        <GitHubGlyph size="xs" />
        <span>{title}</span>
        <span className="gh-mute">{audience}</span>
      </header>
      <textarea
        ref={text}
        className="gh-composer-text"
        aria-label={textLabel}
        rows={3}
        placeholder={placeholder}
        value={draft}
        onChange={(event) => {
          dictation.edited(event.target.value, event.target.selectionEnd);
          store.edit(slotKey, event.target.value);
        }}
        onKeyDown={(e) => { handleComposerKeyDown(e, !empty && !busy && primary !== undefined, () => { if (primary) post(primary); }, onEscape); }}
      />
      <CommentDictation dictation={dictation} />
      {slot.failure && !threadLane(slot.failure) && (
        <WriteFailureAlert failure={slot.failure} draftKept url={url} pending={busy} onRetry={() => void store.retry(slotKey, port)} />
      )}
      <div className="diff-comment-editor-actions gh-composer-actions">
        <span className="diff-comment-editor-hint" role="status">{hint}</span>
        <div className="diff-comment-editor-buttons">
          <CommentDictationButton dictation={dictation} />
          <button type="button" disabled={busy} onClick={onDiscard}>
            Discard
          </button>
          {posts.map((item) => (
            <GithubPostButton
              key={item.label}
              primary={item === primary}
              pending={busy && item.label === (posted ?? primary?.label)}
              disabled={empty || busy}
              onClick={() => { post(item); }}
            >
              {item.label}
            </GithubPostButton>
          ))}
        </div>
      </div>
    </section>
  );
}
