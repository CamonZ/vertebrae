/**
 * Public writes to a PR's review threads: reply, resolve, reopen, and start
 * a thread from a private line discussion. Slots are scoped to one PR; an
 * ambiguous write is settled against reread threads before any retry so
 * nothing posts twice.
 */
import type {
  GithubFailure,
  GithubPrReviewThreads,
  GithubReviewThread,
  GithubThreadWrite,
  GithubThreadWritten,
  ReviewThreadSide,
} from "../../../../bindings";
import type { GithubOutcome } from "../../../../query/githubPrView";

export interface NewThreadPlace {
  path: string;
  side: ReviewThreadSide;
  startLine: number | null;
  line: number;
}

export type WritePlan =
  | { kind: "reply"; threadId: string; resolve: boolean }
  | { kind: "resolve" | "reopen"; threadId: string }
  | { kind: "start"; pullRequestId: string; place: NewThreadPlace };

export type FailureKind = "forbidden" | "rejected" | "ambiguous" | "unconfirmed" | "transient";

export const retryable = (kind: FailureKind) => kind === "ambiguous" || kind === "transient";

export interface WriteFailure {
  scope: string;
  plan: WritePlan;
  kind: FailureKind;
  message: string;
  replied: boolean;
  sent: GithubThreadWrite;
  before: readonly string[] | null;
}

export interface UnlinkedPost {
  scope: string;
  post: PostedWrite;
  message: string;
  linking: boolean;
}

export interface PostedWrite {
  kind: "start" | "reply";
  threadId: string;
  commentId: string | null;
}

export interface WriteSlot {
  draft: string | null;
  discarded: string | null;
  pending: GithubThreadWrite["kind"] | null;
  failure: WriteFailure | null;
  refused: readonly GithubThreadWrite["kind"][];
  unlinked: UnlinkedPost | null;
}

export const EMPTY_SLOT: WriteSlot = {
  draft: null,
  discarded: null,
  pending: null,
  failure: null,
  refused: [],
  unlinked: null,
};

export const replySlot = (githubThreadId: string) => `thread:${githubThreadId}`;
export const commentSlot = (scope: string, discussionId: string) => `comment:${scope}:${discussionId}`;
export const discussionReplySlot = (scope: string, discussionId: string, githubThreadId: string) =>
  `discussion-reply:${scope}:${discussionId}:${githubThreadId}`;

export const threadLane = (failure: WriteFailure) =>
  failure.sent.kind === "resolve" || failure.sent.kind === "reopen";

export function threadOffers(
  thread: Pick<GithubReviewThread, "resolved" | "viewerCanReply" | "viewerCanResolve" | "viewerCanUnresolve">,
  slot: Pick<WriteSlot, "draft" | "refused">,
): { reply: boolean; toggle: "resolve" | "reopen" | null; replyAndResolve: boolean } {
  const allowed = (kind: "resolve" | "reopen") => !slot.refused.includes(kind);
  const canResolve = !thread.resolved && thread.viewerCanResolve && allowed("resolve");
  const canReopen = thread.resolved && thread.viewerCanUnresolve && allowed("reopen");
  const closed = slot.draft === null;
  return {
    reply: closed && thread.viewerCanReply,
    toggle: !closed ? null : canResolve ? "resolve" : canReopen ? "reopen" : null,
    replyAndResolve: canResolve,
  };
}

export function failureKind({ kind }: GithubFailure): FailureKind {
  switch (kind) {
    case "forbidden":
    case "rejected":
    case "ambiguous":
      return kind;
    case "gh_missing":
    case "auth_expired":
    case "rate_limited":
    case "not_found":
    case "other":
      return "transient";
  }
}

const sameBody = (left: string, right: string) =>
  left.replace(/\r\n/g, "\n").trim() === right.replace(/\r\n/g, "\n").trim();

function matchingStart(
  threads: GithubPrReviewThreads,
  write: Extract<GithubThreadWrite, { kind: "start" }>,
  viewer: string | null,
): string[] | null {
  if (viewer === null || threads.truncated) return null;
  return threads.threads
    .filter(({ anchor, comments }) => {
      const first = comments.at(0);
      return (
        anchor.path === write.path &&
        anchor.side === write.side &&
        (anchor.line ?? anchor.originalLine) === write.line &&
        first !== undefined &&
        first.author?.login === viewer &&
        sameBody(first.body, write.body)
      );
    })
    .map(({ id }) => id);
}

export function matching(threads: GithubPrReviewThreads | null, write: GithubThreadWrite): string[] | null {
  if (!threads) return null;
  const viewer = threads.viewerLogin;
  if (write.kind === "start") return matchingStart(threads, write, viewer);
  const thread = threads.threads.find(({ id }) => id === write.threadId);
  if (!thread) return null;
  switch (write.kind) {
    case "resolve": return thread.resolved ? [thread.id] : [];
    case "reopen": return thread.resolved ? [] : [thread.id];
    case "reply":
      if (viewer === null || thread.commentsTruncated) return null;
      return thread.comments.filter((c) => c.author?.login === viewer && sameBody(c.body, write.body)).map((c) => c.id);
  }
}

export type Landed =
  | { kind: "landed"; threadId: string; nodeId: string }
  | { kind: "absent" }
  | { kind: "unknown" };

export function landed(
  threads: GithubPrReviewThreads,
  write: GithubThreadWrite,
  before: readonly string[] | null,
): Landed {
  const now = matching(threads, write);
  if (now === null || before === null) return { kind: "unknown" };
  const fresh = now.find((id) => !before.includes(id));
  if (fresh === undefined) return { kind: "absent" };
  return { kind: "landed", threadId: write.kind === "start" ? fresh : write.threadId, nodeId: fresh };
}

export function writesOf(plan: WritePlan, draft: string | null): GithubThreadWrite[] | null {
  const body = draft?.trim() ?? "";
  switch (plan.kind) {
    case "resolve":
    case "reopen":
      return [{ kind: plan.kind, threadId: plan.threadId }];
    case "reply":
      if (!body) return null;
      return [
        { kind: "reply", threadId: plan.threadId, body },
        ...(plan.resolve ? [{ kind: "resolve" as const, threadId: plan.threadId }] : []),
      ];
    case "start":
      return body ? [{ kind: "start", pullRequestId: plan.pullRequestId, ...plan.place, body }] : null;
  }
}

export interface WriteAnswer {
  outcome: GithubOutcome<GithubThreadWritten>;
  threads: GithubPrReviewThreads | null;
}

export interface WritePort {
  scope: string;
  shown(): GithubPrReviewThreads | null;
  send(write: GithubThreadWrite): Promise<WriteAnswer>;
  reread(): Promise<GithubPrReviewThreads | null>;
  posted?(post: PostedWrite): Promise<void> | void;
}

const isEmptySlot = (s: WriteSlot) =>
  s.draft === null && s.discarded === null && s.pending === null &&
  s.failure === null && s.refused.length === 0 && s.unlinked === null;

export class ThreadWrites {
  /** Two chats can write to the same threads, each with its own drafts. */
  readonly id = crypto.randomUUID();
  private slots = new Map<string, WriteSlot>();
  private listeners = new Set<() => void>();

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  slot(key: string): WriteSlot {
    return this.slots.get(key) ?? EMPTY_SLOT;
  }

  private set(key: string, patch: Partial<WriteSlot>) {
    const next = { ...this.slot(key), ...patch };
    if (isEmptySlot(next)) this.slots.delete(key);
    else this.slots.set(key, next);
    this.listeners.forEach((listener) => { listener(); });
  }

  open(key: string, seed = "") {
    if (this.slot(key).draft === null) this.set(key, { draft: seed, discarded: null });
  }

  edit(key: string, text: string) {
    if (this.slot(key).draft !== null) this.set(key, { draft: text });
  }

  discard(key: string) {
    const { draft, pending, failure } = this.slot(key);
    if (draft === null || pending) return;
    this.set(key, { draft: null, discarded: draft, failure: failure && threadLane(failure) ? failure : null });
  }

  forget(key: string) {
    const { pending, refused, unlinked } = this.slot(key);
    if (pending || !this.slots.has(key)) return;
    if (refused.length > 0 || unlinked) this.set(key, { ...EMPTY_SLOT, refused, unlinked });
    else {
      this.slots.delete(key);
      this.listeners.forEach((listener) => { listener(); });
    }
  }

  undo(key: string) {
    const { discarded, draft } = this.slot(key);
    if (discarded !== null && draft === null) this.set(key, { draft: discarded, discarded: null });
  }

  async post(key: string, plan: WritePlan, port: WritePort) {
    const slot = this.slot(key);
    const writes = writesOf(plan, slot.draft);
    if (slot.pending || !writes) return;
    await this.send(key, plan, writes, port, false);
  }

  private async resolveAmbiguous(key: string, failure: WriteFailure, port: WritePort): Promise<boolean> {
    this.set(key, { pending: failure.sent.kind });
    const threads = await port.reread().catch(() => null);
    if (!threads) {
      this.set(key, { pending: null, failure: { ...failure, message: "Couldn’t read the thread to check whether it posted." } });
      return true;
    }
    const result = landed(threads, failure.sent, failure.before);
    if (result.kind === "unknown") {
      this.set(key, { pending: null, failure: { ...failure, kind: "unconfirmed", message: UNSETTLED } });
      return true;
    }
    if (result.kind !== "landed") return false;
    await this.wrote(key, failure.sent, result.threadId, result.nodeId, port);
    const { plan } = failure;
    if (plan.kind === "reply" && plan.resolve) {
      const rest = restPlan(plan);
      const restWrites = writesOf(rest, null);
      if (restWrites) await this.send(key, rest, restWrites, port, true);
    } else {
      this.set(key, { pending: null, failure: null });
    }
    return true;
  }

  async retry(key: string, port: WritePort) {
    const { failure, pending, draft } = this.slot(key);
    if (!failure || pending || failure.scope !== port.scope || !retryable(failure.kind)) return;
    if (failure.kind === "ambiguous" && await this.resolveAmbiguous(key, failure, port)) return;
    const writes = writesOf(failure.plan, draft);
    if (!writes) { this.set(key, { pending: null }); return; }
    await this.send(key, failure.plan, writes, port, failure.replied);
  }

  private async send(key: string, plan: WritePlan, writes: GithubThreadWrite[], port: WritePort, replied: boolean) {
    for (const [index, write] of writes.entries()) {
      const before = matching(port.shown(), write);
      this.set(key, { pending: write.kind, failure: null });
      const { outcome, threads } = await port.send(write).catch((error: unknown): WriteAnswer => ({
        outcome: { ok: false, failure: { kind: "ambiguous", message: error instanceof Error ? error.message : String(error), retryAfterSecs: null } },
        threads: null,
      }));
      const settled = settle(outcome, threads, write, before);
      if (settled.kind === "failed") {
        const { failure } = settled;
        const refused = failure.kind === "forbidden" ? [...new Set([...this.slot(key).refused, write.kind])] : this.slot(key).refused;
        this.set(key, {
          pending: null,
          failure: { scope: port.scope, plan: index === 0 ? plan : restPlan(plan), kind: failure.kind, message: failure.message, replied: replied || index > 0, sent: write, before },
          refused,
        });
        return;
      }
      await this.wrote(key, write, settled.threadId, settled.nodeId, port);
    }
    this.set(key, { pending: null, failure: null });
  }

  private async wrote(key: string, write: GithubThreadWrite, threadId: string, nodeId: string | null, port: WritePort) {
    if (write.kind !== "reply" && write.kind !== "start") return;
    const { draft } = this.slot(key);
    const edited = draft !== null && !sameBody(draft, write.body);
    this.set(key, { draft: null, discarded: edited ? draft : null });
    if (!port.posted || (write.kind === "reply" && nodeId === null)) return;
    await this.link(key, port, {
      scope: port.scope,
      post: { kind: write.kind, threadId, commentId: write.kind === "reply" ? nodeId : null },
      message: "",
      linking: false,
    });
  }

  private async link(key: string, port: WritePort, unlinked: UnlinkedPost) {
    this.set(key, { unlinked: { ...unlinked, linking: true } });
    try {
      await port.posted?.(unlinked.post);
      this.set(key, { unlinked: null });
    } catch (error) {
      this.set(key, { unlinked: { ...unlinked, linking: false, message: error instanceof Error ? error.message : String(error) } });
    }
  }

  async relink(key: string, port: WritePort) {
    const { unlinked } = this.slot(key);
    if (!unlinked || unlinked.linking || unlinked.scope !== port.scope) return;
    await this.link(key, port, unlinked);
  }
}

const UNSETTLED = "GitHub’s threads here can’t show whether it posted; check on GitHub.";

export function settle(
  outcome: GithubOutcome<GithubThreadWritten>,
  threads: GithubPrReviewThreads | null,
  write: GithubThreadWrite,
  before: readonly string[] | null,
): { kind: "posted"; threadId: string; nodeId: string | null } | { kind: "failed"; failure: { kind: FailureKind; message: string } } {
  if (outcome.ok) return { kind: "posted", threadId: outcome.data.threadId, nodeId: outcome.data.commentId };
  const kind = failureKind(outcome.failure);
  const { message } = outcome.failure;
  if (kind !== "ambiguous" || !threads) return { kind: "failed", failure: { kind, message } };
  const result = landed(threads, write, before);
  switch (result.kind) {
    case "landed": return { kind: "posted", threadId: result.threadId, nodeId: result.nodeId };
    case "unknown": return { kind: "failed", failure: { kind: "unconfirmed", message: UNSETTLED } };
    case "absent": return { kind: "failed", failure: { kind, message } };
  }
}

function restPlan(plan: WritePlan): WritePlan {
  return plan.kind === "reply" ? { kind: "resolve", threadId: plan.threadId } : plan;
}
