import type { CapturedReviewAnchor, MappedReviewThread, ReviewThreadLink } from "../../bindings";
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

export const sameFullFile = (a: FullFileSource | undefined, b: FullFileSource | undefined) =>
  a?.checkout === b?.checkout &&
  a?.turn?.sessionId === b?.turn?.sessionId &&
  a?.turn?.turnId === b?.turn?.turnId;

export interface CodeSelection extends LineSpan {
  path: string;
  code: string;
  file: FilePatch;
  home: DiffCommentHome;
  fullFile?: FullFileSource;
}

export type ReviewAnchorIds = Pick<CapturedReviewAnchor, "originalCommitId" | "originalBlobId">;

export interface SelectionThread {
  id: string;
  anchor: CodeSelection;
  status: ThreadStatus;
  git: { original: CodeSelection; capture: ReviewAnchorIds };
  outdatedNoted: boolean;
  sessionId: string | null;
  links: readonly DiscussionLink[];
  entity?: CodeEntity;
  /** What was first asked, where the owner keeps it. */
  question?: string;
}

export type DiscussionLink = {
  kind: ReviewThreadLink["kind"];
  threadId: string;
  commentId?: string | null;
};

export const wireLink = ({ kind, threadId, commentId }: DiscussionLink): ReviewThreadLink => ({
  kind,
  threadId,
  commentId: commentId ?? null,
});

export const sameLink = (a: DiscussionLink, b: DiscussionLink) =>
  a.kind === b.kind && a.threadId === b.threadId && (a.commentId ?? null) === (b.commentId ?? null);

export function mergeLinks(
  links: readonly DiscussionLink[],
  added: readonly DiscussionLink[]
): DiscussionLink[] {
  const merged = [...links];
  for (const link of added) if (!merged.some((kept) => sameLink(kept, link))) merged.push(link);
  return merged;
}

export const sameLinks = (a: readonly DiscussionLink[], b: readonly DiscussionLink[]) =>
  a.length === b.length && a.every((link, i) => sameLink(link, b[i]));

export const contextThreads = ({ links }: Pick<SelectionThread, "links">) => [
  ...new Set(links.filter(({ kind }) => kind === "context").map((l) => l.threadId)),
];

export const postedLinks = (
  threadId: string,
  commentId: string | null,
  read: boolean
): DiscussionLink[] => [
  { kind: "posted", threadId, commentId },
  ...(read ? [{ kind: "context" as const, threadId, commentId: null }] : []),
];

export const linksTo = ({ links }: Pick<SelectionThread, "links">, threadId: string) =>
  links.some((link) => link.threadId === threadId);

export type ThreadStatus =
  | { kind: "inline" | "detached" | "outdated" }
  | { kind: "unreadable"; message: string }
  | { kind: "unavailable"; lastKnown: "open" | "outdated" };

export interface DiscussionDraft {
  question: string;
  comments: readonly PendingTextComment[];
}

export const EMPTY_DISCUSSION_DRAFT: DiscussionDraft = { question: "", comments: [] };

export const isOutdated = ({ status }: SelectionThread): boolean =>
  status.kind === "outdated" || (status.kind === "unavailable" && status.lastKnown === "outdated");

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
    : createDiffComment({ home: anchor.home, file: anchor.file, span: anchor, body, id });
  return (
    comment && {
      ...comment,
      selectionCode: anchor.code,
      outdated,
      ...(discussion && { discussion }),
    }
  );
}

export const anchorsInChanges = (anchor: CodeSelection): boolean =>
  anchor.home.kind === "worktree" && !anchor.fullFile;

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

export type ThreadAnchor = Pick<SelectionThread, "id" | "anchor"> & { detached: boolean };

const drawnAnchors = (threads: readonly SelectionThread[]): ThreadAnchor[] =>
  threads.map(({ id, anchor, status }) => ({ id, anchor, detached: status.kind !== "inline" }));

export function drawnOn({ anchor, detached }: ThreadAnchor, surface: ReviewSurface): boolean {
  const { home } = anchor;
  if (detached || anchor.fullFile || home.kind !== surface.kind) return false;
  return home.kind !== "tool_call" || (surface.kind === "tool_call" && home.toolUseId === surface.toolUseId);
}

export function mergeDiscussion(
  previous: SelectionThread | undefined,
  restored: SelectionThread
): SelectionThread {
  const sameCapture = previous?.git.capture.originalBlobId === restored.git.capture.originalBlobId;
  return {
    ...restored,
    sessionId: restored.sessionId ?? previous?.sessionId ?? null,
    outdatedNoted: restored.outdatedNoted || (sameCapture && previous.outdatedNoted),
  };
}

export interface DiscussionState {
  selection: CodeSelection | null;
  threads: SelectionThread[];
  activeId: string | null;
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
  const side = range.side ?? "additions";
  const span = resolveSelection(
    file,
    { side, line: range.start },
    { side: range.endSide ?? side, line: range.end }
  );
  const rows = span && spanRows(file, span);
  if (!span || !rows) return null;
  return { ...span, path: canonicalPath(file), code: rows.map((r) => r.text).join("\n"), file, home };
}

const sameSelection = (left: CodeSelection | null, right: CodeSelection | null) =>
  left === right || (!!left && !!right && left.file === right.file && sameAnchor(left, right));

function sameHome(a: DiffCommentHome, b: DiffCommentHome): boolean {
  return a.kind === "worktree"
    ? b.kind === "worktree" && a.wholeBranch === b.wholeBranch && a.comparisonIdentity === b.comparisonIdentity
    : b.kind === "tool_call" && a.toolUseId === b.toolUseId && a.toolName === b.toolName;
}

function sameAnchor(left: CodeSelection, right: CodeSelection) {
  return (
    left.path === right.path &&
    left.side === right.side &&
    left.startLine === right.startLine &&
    left.endLine === right.endLine &&
    left.code === right.code &&
    sameFullFile(left.fullFile, right.fullFile) &&
    sameHome(left.home, right.home)
  );
}

export function selectionLabel(anchor: CodeSelection): string {
  const end = anchor.endLine === anchor.startLine ? "" : `-${String(anchor.endLine)}`;
  return `${anchor.path}:${String(anchor.startLine)}${end}${anchor.fullFile ? "" : ` (${anchor.side})`}`;
}

export const DISCUSSION_CONTEXT_ROWS = 3;

export type DiscussedCode =
  | {
      kind: "diff";
      patch: string;
      selection: { start: number; end: number; side: "additions" | "deletions" };
    }
  | { kind: "code"; path: string; code: string };

export function languageOf(path: string): string {
  const name = path.split("/").pop() ?? "";
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1) : "text";
}

export function codeUnderDiscussion(anchor: CodeSelection): DiscussedCode {
  const chunk = anchor.fullFile ? null : spanChunk(anchor.file, anchor, DISCUSSION_CONTEXT_ROWS);
  if (!chunk) return { kind: "code", path: anchor.path, code: anchor.code };
  return {
    kind: "diff",
    patch: chunkPatch(anchor.file, chunk),
    selection: {
      start: anchor.startLine,
      end: anchor.endLine,
      side: anchor.side === "old" ? "deletions" : "additions",
    },
  };
}

export const OUTDATED_CONTEXT_NOTE =
  "Note: the selected code has changed since this discussion started, so the original snapshot may be outdated.";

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
  const context = { ...subject, outdated, ...(github.length ? { githubThreads: github } : {}) };
  return `Context: ${JSON.stringify(context)}\nQuestion: ${question}`;
}

export function discussionFollowUp(
  question: string,
  noteOutdated: boolean,
  github: readonly GithubDiscussionContext[] = []
) {
  const threads = github.length ? `GitHub threads now: ${JSON.stringify(github)}\n\n` : "";
  return `${noteOutdated ? `${OUTDATED_CONTEXT_NOTE}\n\n` : ""}${threads}${question}`;
}

export function discussionTurn(
  thread: SelectionThread,
  continues: boolean,
  question: string,
  github: readonly GithubDiscussionContext[] = []
): { payload: string; notesOutdated: boolean } {
  const outdated = isOutdated(thread);
  if (!continues) {
    return { payload: discussionFirstTurn(thread, outdated, question, github), notesOutdated: outdated };
  }
  const noteOutdated = outdated && !thread.outdatedNoted;
  return { payload: discussionFollowUp(question, noteOutdated, github), notesOutdated: noteOutdated };
}

function mapThreadPosition(
  thread: SelectionThread,
  position: MappedReviewThread | undefined,
  snapshot: WorktreeSnapshot | null
): SelectionThread {
  if (!position || thread.status.kind === "unreadable" || thread.git.original.home.kind !== "worktree")
    return thread;
  if (position.status === "unavailable") {
    return {
      ...thread,
      status: { kind: "unavailable", lastKnown: isOutdated(thread) ? "outdated" : "open" },
    };
  }
  const original = thread.git.original;
  const file = original.fullFile
    ? undefined
    : snapshot?.files.find((f) =>
        original.side === "old" ? f.oldPath === original.file.oldPath : f.newPath === original.path
      );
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
  const kind = outdated ? "outdated" : original.fullFile || (file && spanRows(file, anchor)) ? "inline" : "detached";
  return { ...thread, anchor, status: { kind } };
}

export class SelectionDiscussions {
  private state: DiscussionState = { selection: null, threads: [], activeId: null, reveal: null };
  private snapshot: WorktreeSnapshot | null = null;
  private anchors: readonly ThreadAnchor[] = [];
  private revealNonce = 0;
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
    this.listeners.forEach((listener) => {
      listener();
    });
  }

  private publishThreads(threads: SelectionThread[], extra?: Partial<DiscussionState>) {
    this.anchors = drawnAnchors(threads);
    this.publish({ ...this.state, ...extra, threads });
  }

  select(selection: CodeSelection | null) {
    if (!sameSelection(selection, this.state.selection)) this.publish({ ...this.state, selection });
  }

  ask(
    anchor: CodeSelection,
    id: string,
    capture: ReviewAnchorIds,
    links: readonly DiscussionLink[] = [],
    entity?: CodeEntity
  ): string {
    if (this.thread(id)) {
      this.publish({ ...this.state, activeId: id });
      return id;
    }
    const thread: SelectionThread = {
      id,
      anchor,
      git: { original: anchor, capture: { originalCommitId: capture.originalCommitId, originalBlobId: capture.originalBlobId } },
      status: { kind: "inline" },
      outdatedNoted: false,
      sessionId: null,
      links,
      ...(entity && { entity }),
    };
    this.publishThreads([...this.state.threads, thread], { activeId: id });
    return id;
  }

  restore(restored: readonly SelectionThread[]) {
    if (!restored.length) return;
    const byId = new Map(this.state.threads.map((t) => [t.id, t]));
    for (const thread of restored) byId.set(thread.id, mergeDiscussion(byId.get(thread.id), thread));
    this.publishThreads([...byId.values()]);
  }

  remove(id: string) {
    const thread = this.thread(id);
    if (!thread) return undefined;
    this.drafts.delete(id);
    const extra =
      this.state.activeId === id
        ? { activeId: null, selection: this.state.selection === thread.anchor ? null : this.state.selection }
        : undefined;
    this.publishThreads(
      this.state.threads.filter((item) => item.id !== id),
      extra
    );
    return thread;
  }

  reopen(id: string | null, reveal = false) {
    const thread = this.state.threads.find((t) => t.id === id);
    if (id !== null && !thread) return;
    const shown = reveal && thread && anchorsInChanges(thread.anchor);
    this.publish({
      ...this.state,
      activeId: id,
      selection: thread?.status.kind === "inline" ? thread.anchor : this.state.selection,
      reveal: shown ? { kind: "discussion", id: thread.id, nonce: ++this.revealNonce } : this.state.reveal,
    });
  }

  threadFor(entity: CodeEntity): SelectionThread | undefined {
    return this.state.threads.find((t) => t.entity && sameEntity(t.entity, entity));
  }

  revealGithub(githubThreadId: string) {
    this.publish({
      ...this.state,
      reveal: { kind: "github", githubThreadId, nonce: ++this.revealNonce },
    });
  }

  revealed(nonce: number) {
    if (this.state.reveal?.nonce === nonce) this.publish({ ...this.state, reveal: null });
  }

  link(id: string, links: readonly DiscussionLink[]) {
    this.update(id, (t) => ({ ...t, links: mergeLinks(t.links, links) }));
  }

  unlink(id: string, link: DiscussionLink) {
    this.update(id, (t) => ({ ...t, links: t.links.filter((kept) => !sameLink(kept, link)) }));
  }

  linkedTo(githubThreadId: string): SelectionThread[] {
    return this.state.threads.filter((t) => linksTo(t, githubThreadId));
  }

  draft(id: string): DiscussionDraft {
    return this.drafts.get(id) ?? EMPTY_DISCUSSION_DRAFT;
  }

  setDraft(id: string, draft: DiscussionDraft) {
    if (draft.question || draft.comments.length) this.drafts.set(id, draft);
    else this.drafts.delete(id);
  }

  thread(id: string): SelectionThread | undefined {
    return this.state.threads.find((t) => t.id === id);
  }

  private update(id: string, fn: (thread: SelectionThread) => SelectionThread) {
    this.publish({
      ...this.state,
      threads: this.state.threads.map((t) => (t.id === id ? fn(t) : t)),
    });
  }

  sent(id: string, sessionId: string, notedOutdated: boolean) {
    this.update(id, (t) => ({ ...t, sessionId, outdatedNoted: t.outdatedNoted || notedOutdated }));
  }

  applyMappings(snapshot: WorktreeSnapshot | null, mappings: readonly MappedReviewThread[]) {
    if (this.snapshot !== snapshot) return;
    const positions = new Map(mappings.map((row) => [row.threadId, row]));
    this.publishThreads(this.state.threads.map((t) => mapThreadPosition(t, positions.get(t.id), snapshot)));
  }

  reconcile(snapshot: WorktreeSnapshot) {
    this.snapshot = snapshot;
    const { selection } = this.state;
    if (selection?.home.kind !== "worktree" || selection.fullFile) return;
    const file = snapshot.files.find((f) => canonicalPath(f) === selection.path);
    if (!file || spanRows(file, selection)?.map((r) => r.text).join("\n") !== selection.code)
      this.publish({ ...this.state, selection: null });
  }
}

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
