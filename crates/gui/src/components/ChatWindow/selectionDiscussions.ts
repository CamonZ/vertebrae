import type {
  CapturedReviewAnchor,
  MappedReviewThread,
  ReviewThreadLink,
} from "../../bindings";
import type { GithubDiscussionContext } from "./workspace/githubReview/githubDiscussion";
import type { SelectedLineRange } from "@pierre/diffs";
import type {
  DiffCommentHome,
  DiscussionCommentOrigin,
  PendingDiffComment,
  PendingTextComment,
} from "./assistantTextComments";
import {
  canonicalPath,
  chunkPatch,
  resolveSelection,
  spanChunk,
  spanRows,
  type FilePatch,
  type LineSpan,
} from "../thread/toolChange/diffLineMapper";
import {
  createDiffComment,
  type ReviewSurface,
  type WorktreeSnapshot,
} from "../thread/toolChange/diffComments";
import { entityContext, sameEntity, type CodeEntity } from "./codeEntity";

export interface FullFileSource {
  checkout: string;
  turn: { sessionId: string; turnId: string } | null;
}

export function sameFullFile(
  a: FullFileSource | undefined,
  b: FullFileSource | undefined
) {
  return (
    a?.checkout === b?.checkout &&
    a?.turn?.sessionId === b?.turn?.sessionId &&
    a?.turn?.turnId === b?.turn?.turnId
  );
}

export interface CodeSelection extends LineSpan {
  path: string;
  code: string;
  file: FilePatch;
  home: DiffCommentHome;
  fullFile?: FullFileSource;
}

/** Where a thread's captured lines are kept: its commit and retained blob. */
export type ReviewAnchorIds = Pick<
  CapturedReviewAnchor,
  "originalCommitId" | "originalBlobId"
>;

export interface SelectionThread {
  id: string;
  anchor: CodeSelection;
  status: ThreadStatus;
  git: { original: CodeSelection; capture: ReviewAnchorIds };
  /** Whether the agent has been told the context is outdated. */
  outdatedNoted: boolean;

  /** The chat session the conversation runs in, once asked. */
  sessionId: string | null;

  /**
   * Its links to GitHub threads: `context` threads go into its turns,
   * `posted` ones it wrote. A discussion is never drawn under a thread; it
   * keeps its own anchor beside the threads on its lines.
   */
  links: readonly DiscussionLink[];

  entity?: CodeEntity;
}

/** A discussion's link to a GitHub thread (or, posted, one reply). */
export type DiscussionLink = {
  kind: ReviewThreadLink["kind"];
  threadId: string;
  commentId?: string | null;
};

/** A link as the catalog stores it: an absent comment is null. */
export const wireLink = ({
  kind,
  threadId,
  commentId,
}: DiscussionLink): ReviewThreadLink => ({
  kind,
  threadId,
  commentId: commentId ?? null,
});

export const sameLink = (a: DiscussionLink, b: DiscussionLink) =>
  a.kind === b.kind &&
  a.threadId === b.threadId &&
  (a.commentId ?? null) === (b.commentId ?? null);

/** `links` with `added` appended, each at most once, in first-seen order. */
export function mergeLinks(
  links: readonly DiscussionLink[],
  added: readonly DiscussionLink[]
): DiscussionLink[] {
  const merged = [...links];
  for (const link of added)
    if (!merged.some((kept) => sameLink(kept, link))) merged.push(link);
  return merged;
}

export const sameLinks = (
  a: readonly DiscussionLink[],
  b: readonly DiscussionLink[]
) =>
  a.length === b.length && a.every((link, index) => sameLink(link, b[index]));

/** The GitHub threads a discussion reads, once each, in link order. */
export function contextThreads({ links }: Pick<SelectionThread, "links">) {
  return [
    ...new Set(
      links.filter(({ kind }) => kind === "context").map((l) => l.threadId)
    ),
  ];
}

/** What a discussion posts when it starts a GitHub thread or replies. */
export function postedLinks(
  threadId: string,
  commentId: string | null,
  /** A new thread is also read from then on, so replies reach the turns. */
  read: boolean
): DiscussionLink[] {
  return [
    { kind: "posted", threadId, commentId },
    ...(read ? [{ kind: "context" as const, threadId, commentId: null }] : []),
  ];
}

/** Whether a discussion links to GitHub thread `threadId` in any way. */
export const linksTo = (
  { links }: Pick<SelectionThread, "links">,
  threadId: string
) => links.some((link) => link.threadId === threadId);

export type ThreadStatus =
  | { kind: "inline" | "detached" | "outdated" }
  | { kind: "unreadable"; message: string }
  | { kind: "unavailable"; lastKnown: "open" | "outdated" };

export interface DiscussionDraft {
  question: string;
  comments: readonly PendingTextComment[];
}

export const EMPTY_DISCUSSION_DRAFT: DiscussionDraft = {
  question: "",
  comments: [],
};

export function isOutdated({ status }: SelectionThread): boolean {
  return (
    status.kind === "outdated" ||
    (status.kind === "unavailable" && status.lastKnown === "outdated")
  );
}

/**
 * A selection attached to the composer as a comment, carrying its code; a
 * full-file selection keeps its own code as the hunk. Null if no row matches.
 */
export function selectionAttachment(
  anchor: CodeSelection,
  id: string,
  body: string,
  outdated: boolean,
  discussion?: DiscussionCommentOrigin
): PendingDiffComment | null {
  const comment: PendingDiffComment | null = anchor.fullFile
    ? {
        kind: "diff",
        id,
        body,
        outdated,
        home: anchor.home,
        path: anchor.path,
        side: anchor.side,
        startLine: anchor.startLine,
        endLine: anchor.endLine,
        hunk: anchor.code,
      }
    : createDiffComment({
        home: anchor.home,
        file: anchor.file,
        span: anchor,
        body,
        id,
      });
  return (
    comment && {
      ...comment,
      selectionCode: anchor.code,
      outdated,
      ...(discussion && { discussion }),
    }
  );
}

/** Whether a selection anchors in the chat's Changes view (its home there). */
export function anchorsInChanges(anchor: CodeSelection): boolean {
  return anchor.home.kind === "worktree" && !anchor.fullFile;
}

/**
 * Where a thread is drawn: nowhere when detached, else at its own anchor in
 * Changes (beside any GitHub threads on those lines), a tool call's patch
 * in the transcript, or a full-file document. Links never move it.
 */
export type ThreadPlace = "detached" | "changes" | "transcript" | "document";

export function threadPlace({ status, anchor }: SelectionThread): ThreadPlace {
  if (status.kind !== "inline") return "detached";
  if (anchor.fullFile) return "document";
  return anchor.home.kind === "worktree" ? "changes" : "transcript";
}

export const THREAD_PLACES: readonly ThreadPlace[] = [
  "detached",
  "changes",
  "transcript",
  "document",
];

/**
 * The Discussions section's list, grouped by where each thread is drawn:
 * detached threads (their code changed or their anchor is gone) first, then
 * Changes, transcript and document ones. Within a group, discussions on the
 * same file and lines sit together (by path, side and first line), else in
 * creation order. Every thread is listed exactly once.
 */
export function discussionList(
  threads: readonly SelectionThread[]
): Record<ThreadPlace, SelectionThread[]> {
  const groups: Record<ThreadPlace, SelectionThread[]> = {
    detached: [],
    changes: [],
    transcript: [],
    document: [],
  };
  for (const thread of threads) groups[threadPlace(thread)].push(thread);
  for (const group of Object.values(groups))
    group.sort(
      (a, b) =>
        a.anchor.path.localeCompare(b.anchor.path) ||
        a.anchor.side.localeCompare(b.anchor.side) ||
        a.anchor.startLine - b.anchor.startLine
    );
  return groups;
}

export type ThreadAnchor = Pick<SelectionThread, "id" | "anchor"> & {
  detached: boolean;
};

/** What the diff surfaces draw at an anchor: every discussion, linked or not. */
function drawnAnchors(threads: readonly SelectionThread[]): ThreadAnchor[] {
  return threads.map(({ id, anchor, status }) => ({
    id,
    anchor,
    detached: status.kind !== "inline",
  }));
}

/** Whether a diff surface draws this thread inline: only on its own home. */
export function drawnOn(
  { anchor, detached }: ThreadAnchor,
  surface: ReviewSurface
): boolean {
  const home = anchor.home;
  if (detached || anchor.fullFile || home.kind !== surface.kind) return false;
  return (
    home.kind !== "tool_call" ||
    (surface.kind === "tool_call" && home.toolUseId === surface.toolUseId)
  );
}

export function mergeDiscussion(
  previous: SelectionThread | undefined,
  restored: SelectionThread
): SelectionThread {
  const sameCapture =
    previous?.git.capture.originalBlobId ===
    restored.git.capture.originalBlobId;

  return {
    ...restored,
    sessionId: restored.sessionId ?? previous?.sessionId ?? null,
    outdatedNoted:
      restored.outdatedNoted || (sameCapture && previous.outdatedNoted),
  };
}

export interface DiscussionState {
  selection: CodeSelection | null;
  threads: SelectionThread[];
  activeId: string | null;
  /**
   * A GitHub thread to bring into view (a discussion's "reads thread" chip,
   * a sent thread), or a discussion anchored in Changes: Changes shows it
   * and reports it taken.
   */
  reveal: RevealRequest | null;
}

export type RevealRequest =
  | { kind: "github"; githubThreadId: string; nonce: number }
  | { kind: "discussion"; id: string; nonce: number };

export function captureCodeSelection(
  file: FilePatch,
  range: SelectedLineRange,
  home: DiffCommentHome
): CodeSelection | null {
  const span = resolveSelection(
    file,
    { side: range.side ?? "additions", line: range.start },
    { side: range.endSide ?? range.side ?? "additions", line: range.end }
  );
  const rows = span && spanRows(file, span);
  if (!span || !rows) return null;

  const path = canonicalPath(file);
  const lines = rows.map((row) => row.text);
  const code = lines.join("\n");

  return { ...span, path, code, file, home };
}

function sameSelection(
  left: CodeSelection | null,
  right: CodeSelection | null
) {
  if (left === right) return true;

  return (
    !!left && !!right && left.file === right.file && sameAnchor(left, right)
  );
}

function sameAnchor(left: CodeSelection, right: CodeSelection) {
  if (
    left.path !== right.path ||
    left.side !== right.side ||
    left.startLine !== right.startLine ||
    left.endLine !== right.endLine ||
    left.code !== right.code ||
    !sameFullFile(left.fullFile, right.fullFile)
  )
    return false;
  const a = left.home;
  const b = right.home;
  return a.kind === "worktree"
    ? b.kind === "worktree" &&
        a.wholeBranch === b.wholeBranch &&
        a.comparisonIdentity === b.comparisonIdentity
    : b.kind === "tool_call" &&
        a.toolUseId === b.toolUseId &&
        a.toolName === b.toolName;
}

export function selectionLabel(anchor: CodeSelection): string {
  const end = anchor.endLine === anchor.startLine ? "" : `-${anchor.endLine}`;

  return `${anchor.path}:${anchor.startLine}${end}${anchor.fullFile ? "" : ` (${anchor.side})`}`;
}

/** Rows of context shown around a discussed span. */
export const DISCUSSION_CONTEXT_ROWS = 3;

/** What a discussion is about, to show with it away from the diff. */
export type DiscussedCode =
  | {
      kind: "diff";
      /** One file's patch holding the span's hunk rows and their context. */
      patch: string;
      /** The span, as the diff renderer selects lines. */
      selection: {
        start: number;
        end: number;
        side: "additions" | "deletions";
      };
    }
  | { kind: "code"; path: string; code: string };

/** A file's extension as its language; none (Makefile, .env) is text. */
export function languageOf(path: string): string {
  const name = path.split("/").pop() ?? "";
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1) : "text";
}

/**
 * The span's diff rows with the rows around them; the selected code when
 * the diff does not hold the span (a whole file).
 */
export function codeUnderDiscussion(anchor: CodeSelection): DiscussedCode {
  const chunk = anchor.fullFile
    ? null
    : spanChunk(anchor.file, anchor, DISCUSSION_CONTEXT_ROWS);
  if (!chunk) return { kind: "code", path: anchor.path, code: anchor.code };
  const side = anchor.side === "old" ? "deletions" : "additions";
  return {
    kind: "diff",
    patch: chunkPatch(anchor.file, chunk),
    selection: { start: anchor.startLine, end: anchor.endLine, side },
  };
}

/** Note sent once, with the first follow-up after the selection changed. */
export const OUTDATED_CONTEXT_NOTE =
  "Note: the selected code has changed since this discussion started, so the original snapshot may be outdated.";

/**
 * The first turn's payload: the anchored selection as JSON (arbitrary code
 * cannot close a fence) and the question. The discussion policy is the
 * session's developer instructions, not part of any turn.
 */
export function discussionFirstTurn(
  { anchor, entity }: Pick<SelectionThread, "anchor" | "entity">,
  outdated: boolean,
  question: string,
  github: readonly GithubDiscussionContext[] = []
): string {
  const subject = entity
    ? entityContext(entity)
    : {
        path: anchor.path,
        side: anchor.side,
        startLine: anchor.startLine,
        endLine: anchor.endLine,
        code: anchor.code,
      };
  const context = {
    ...subject,
    outdated,
    ...(github.length ? { githubThreads: github } : {}),
  };

  return `Context: ${JSON.stringify(context)}\nQuestion: ${question}`;
}

/**
 * A follow-up carries the question, a one-time outdated note and, when it
 * reads GitHub threads, those threads as now read: their replies since the
 * last turn reach the conversation.
 */
export function discussionFollowUp(
  question: string,
  noteOutdated: boolean,
  github: readonly GithubDiscussionContext[] = []
) {
  const threads = github.length
    ? `GitHub threads now: ${JSON.stringify(github)}\n\n`
    : "";
  return `${noteOutdated ? `${OUTDATED_CONTEXT_NOTE}\n\n` : ""}${threads}${question}`;
}

/**
 * The text of a thread's next turn. A conversation the provider already
 * holds (live or resumable) receives only the question; otherwise the turn
 * carries the anchored context.
 */
export function discussionTurn(
  thread: SelectionThread,
  continues: boolean,
  question: string,
  /** Its context threads, as last read; every turn carries them. */
  github: readonly GithubDiscussionContext[] = []
): { payload: string; notesOutdated: boolean } {
  if (!continues)
    return {
      payload: discussionFirstTurn(
        thread,
        isOutdated(thread),
        question,
        github
      ),
      notesOutdated: isOutdated(thread),
    };

  const noteOutdated = isOutdated(thread) && !thread.outdatedNoted;

  return {
    payload: discussionFollowUp(question, noteOutdated, github),
    notesOutdated: noteOutdated,
  };
}

/**
 * One controller belongs to one mounted session/worktree provider. It owns
 * the selection and its anchored threads; each thread's conversation is a
 * chat session driven by the local chat lifecycle.
 */
export class SelectionDiscussions {
  private state: DiscussionState = {
    selection: null,
    threads: [],
    activeId: null,
    reveal: null,
  };

  private snapshot: WorktreeSnapshot | null = null;
  private anchors: readonly ThreadAnchor[] = [];
  private revealNonce = 0;
  /** Unsent follow-up questions, kept while a thread is closed. Not published. */
  private drafts = new Map<string, DiscussionDraft>();
  private listeners = new Set<() => void>();

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  getSnapshot = () => this.state;

  getAnchors = () => this.anchors;

  private publish(state: DiscussionState) {
    this.state = state;
    this.listeners.forEach((listener) => listener());
  }

  select(selection: CodeSelection | null) {
    if (sameSelection(selection, this.state.selection)) return;

    this.publish({ ...this.state, selection });
  }

  ask(
    anchor: CodeSelection,
    id: string,
    { originalCommitId, originalBlobId }: ReviewAnchorIds,
    links: readonly DiscussionLink[] = [],
    entity?: CodeEntity
  ): string {
    // Capture can publish a catalog event before its command returns.
    if (this.thread(id)) {
      this.publish({ ...this.state, activeId: id });
      return id;
    }

    const thread: SelectionThread = {
      id,
      anchor,
      git: { original: anchor, capture: { originalCommitId, originalBlobId } },
      status: { kind: "inline" },
      outdatedNoted: false,
      sessionId: null,
      links,
      ...(entity && { entity }),
    };
    const threads = [...this.state.threads, thread];
    const nextState = { ...this.state, activeId: id, threads };

    this.anchors = drawnAnchors(threads);
    this.publish(nextState);

    return id;
  }

  restore(restored: readonly SelectionThread[]) {
    const byId = new Map(
      this.state.threads.map((thread) => [thread.id, thread])
    );
    for (const thread of restored)
      byId.set(thread.id, mergeDiscussion(byId.get(thread.id), thread));
    if (restored.length) this.publishThreads([...byId.values()]);
  }

  private publishThreads(threads: SelectionThread[]) {
    this.anchors = drawnAnchors(threads);
    this.publish({ ...this.state, threads });
  }

  remove(id: string) {
    const thread = this.thread(id);
    if (!thread) return undefined;
    this.drafts.delete(id);
    if (this.state.activeId === id) {
      this.state = {
        ...this.state,
        activeId: null,
        selection:
          this.state.selection === thread.anchor ? null : this.state.selection,
      };
    }
    this.publishThreads(this.state.threads.filter((item) => item.id !== id));
    return thread;
  }

  reopen(id: string | null, reveal = false) {
    const thread = this.state.threads.find((thread) => thread.id === id);
    if (id !== null && !thread) return;

    const shown = reveal && thread && anchorsInChanges(thread.anchor);

    this.publish({
      ...this.state,
      activeId: id,
      selection:
        thread?.status.kind === "inline" ? thread.anchor : this.state.selection,
      reveal: shown
        ? { kind: "discussion", id: thread.id, nonce: ++this.revealNonce }
        : this.state.reveal,
    });
  }

  threadFor(entity: CodeEntity): SelectionThread | undefined {
    return this.state.threads.find(
      (thread) => thread.entity && sameEntity(thread.entity, entity)
    );
  }

  /** Ask Changes to show a GitHub thread (a chip's, or a sent one). */
  revealGithub(githubThreadId: string) {
    this.publish({
      ...this.state,
      reveal: { kind: "github", githubThreadId, nonce: ++this.revealNonce },
    });
  }

  /** Changes showed the thread `reveal` asked for. */
  revealed(nonce: number) {
    if (this.state.reveal?.nonce === nonce)
      this.publish({ ...this.state, reveal: null });
  }

  /** Links saved for a discussion; it stays where it is drawn. */
  link(id: string, links: readonly DiscussionLink[]) {
    this.update(id, (thread) => ({
      ...thread,
      links: mergeLinks(thread.links, links),
    }));
  }

  unlink(id: string, link: DiscussionLink) {
    this.update(id, (thread) => ({
      ...thread,
      links: thread.links.filter((kept) => !sameLink(kept, link)),
    }));
  }

  /** The discussions linked to a GitHub review thread, in creation order. */
  linkedTo(githubThreadId: string): SelectionThread[] {
    return this.state.threads.filter((thread) =>
      linksTo(thread, githubThreadId)
    );
  }

  draft(id: string): DiscussionDraft {
    return this.drafts.get(id) ?? EMPTY_DISCUSSION_DRAFT;
  }

  setDraft(id: string, draft: DiscussionDraft) {
    if (draft.question || draft.comments.length) this.drafts.set(id, draft);
    else this.drafts.delete(id);
  }

  thread(id: string): SelectionThread | undefined {
    return this.state.threads.find((thread) => thread.id === id);
  }

  private update(
    id: string,
    update: (thread: SelectionThread) => SelectionThread
  ) {
    const threads = this.state.threads.map((thread) =>
      thread.id === id ? update(thread) : thread
    );

    this.publish({ ...this.state, threads });
  }

  /** Record a turn sent in `sessionId`, which now holds the conversation. */
  sent(id: string, sessionId: string, notedOutdated: boolean) {
    this.update(id, (thread) => ({
      ...thread,
      sessionId,
      outdatedNoted: thread.outdatedNoted || notedOutdated,
    }));
  }

  applyMappings(
    snapshot: WorktreeSnapshot | null,
    mappings: readonly MappedReviewThread[]
  ) {
    if (this.snapshot !== snapshot) return;
    const positions = new Map(mappings.map((row) => [row.threadId, row]));
    const threads = this.state.threads.map((thread) => {
      const position = positions.get(thread.id);
      if (
        !position ||
        thread.status.kind === "unreadable" ||
        thread.git.original.home.kind !== "worktree"
      )
        return thread;
      const original = thread.git.original;
      const file = original.fullFile
        ? undefined
        : snapshot?.files.find((file) =>
            original.side === "old"
              ? file.oldPath === original.file.oldPath
              : file.newPath === original.path
          );
      if (position.status === "unavailable")
        return {
          ...thread,
          status: {
            kind: "unavailable",
            lastKnown: isOutdated(thread) ? "outdated" : "open",
          },
        } satisfies SelectionThread;
      const outdated = position.status === "outdated";
      const anchor =
        outdated || position.startLine === null || position.line === null
          ? original
          : {
              ...original,
              file: file ?? original.file,
              path: file ? canonicalPath(file) : original.path,
              startLine: position.startLine,
              endLine: position.line,
            };
      return {
        ...thread,
        anchor,
        status: {
          kind: outdated
            ? "outdated"
            : original.fullFile || (file && spanRows(file, anchor))
              ? "inline"
              : "detached",
        },
      } satisfies SelectionThread;
    });

    this.publishThreads(threads);
  }

  reconcile(snapshot: WorktreeSnapshot) {
    this.snapshot = snapshot;

    const selection = this.state.selection;
    if (selection?.home.kind !== "worktree" || selection.fullFile) return;

    const file = snapshot.files.find(
      (file) => canonicalPath(file) === selection.path
    );
    if (
      !file ||
      spanRows(file, selection)
        ?.map((row) => row.text)
        .join("\n") !== selection.code
    )
      this.publish({ ...this.state, selection: null });
  }
}

/** The badge a thread shows when its anchor is no longer reliable. */
export function anchorNotice(status: ThreadStatus) {
  switch (status.kind) {
    case "inline":
    case "detached":
      return null;
    case "outdated":
      return { marker: "outdated", label: "Outdated context" };
    case "unavailable":
    case "unreadable":
      return { marker: "anchor unavailable", label: "Anchor unavailable" };
  }
}
