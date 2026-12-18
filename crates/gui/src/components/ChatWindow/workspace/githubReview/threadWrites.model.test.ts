import { required } from "../../../../test/required";
import { describe, expect, it } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { GithubFailure, GithubPrReviewThreads, GithubReviewThread, GithubThreadWrite } from "../../../../bindings";
import { applyThreadWrite, reviewThread } from "./fixture";
import {
  ThreadWrites, commentSlot, discussionReplySlot, landed, matching, replySlot, threadOffers,
  type FailureKind, type PostedWrite, type WriteAnswer, type WritePlan, type WritePort,
} from "./threadWrites";

const VIEWER = "octo-viewer";
const SCOPE = "example/demo-repo#7";
const PR_ID = "PR_kwDOsynthetic7";
const BODIES = ["Fixed.", "Thanks!", "Fixed.  "];
const REPLY = replySlot("PRRT_a");
const COMMENT = commentSlot(SCOPE, "discussion-1");
const PLACE = { path: "src/lib.rs", side: "RIGHT" as const, startLine: null, line: 20 };

const prThreads = (threads: GithubReviewThread[], viewerLogin: string | null = VIEWER, truncated = false): GithubPrReviewThreads =>
  ({ repo: "example/demo-repo", prNumber: 7, pullRequestId: PR_ID, viewerLogin, headOid: "1".repeat(40), baseOid: "2".repeat(40), threads, truncated });

type Answer = "posted" | "forbidden" | "rejected" | "transient" | "lost_landed" | "lost_absent" | "threw_landed" | "threw_absent";
type Read = "fresh" | "failed" | "blind";
type PlanKind = "reply" | "reply_resolve" | "resolve" | "reopen" | "start";
type WriteKind = GithubThreadWrite["kind"];

const ANSWERS: Answer[] = ["posted", "forbidden", "rejected", "transient", "lost_landed", "lost_absent", "threw_landed", "threw_absent"];
const READS: Read[] = ["fresh", "failed", "blind"];
const WIRE: Record<"forbidden" | "rejected" | "transient" | "lost_landed" | "lost_absent", GithubFailure["kind"]> =
  { forbidden: "forbidden", rejected: "rejected", transient: "other", lost_landed: "ambiguous", lost_absent: "ambiguous" };
const lands = (a: Answer) => a === "posted" || a === "lost_landed" || a === "threw_landed";
const isText = (k: WriteKind) => k === "reply" || k === "start";
const trimmed = (t: string | null) => t?.trim() ?? "";

const planOf = (kind: PlanKind): WritePlan =>
  kind === "start" ? { kind: "start", pullRequestId: PR_ID, place: PLACE }
    : kind === "reply" || kind === "reply_resolve" ? { kind: "reply", threadId: "PRRT_a", resolve: kind === "reply_resolve" }
      : { kind, threadId: "PRRT_a" };

class FakeGithub {
  sends: GithubThreadWrite[] = [];
  rereads = 0;
  private nodes = 0;
  constructor(public threads: GithubReviewThread[], private next: () => { answer: Answer; read: Read }, private recheck: () => Read) {}
  private view(read: Read) { return read === "failed" ? null : prThreads(this.threads, read === "blind" ? null : VIEWER); }
  port(scope = SCOPE, posted?: (p: PostedWrite) => void): WritePort {
    return {
      scope, shown: () => prThreads(this.threads), posted,
      send: async (write): Promise<WriteAnswer> => {
        this.sends.push(write);
        const { answer, read } = this.next();
        const id = `PRRT_n${String(++this.nodes)}`;
        if (lands(answer)) this.threads = applyThreadWrite(this.threads, write, VIEWER, id);
        if (answer === "threw_landed" || answer === "threw_absent") throw new Error("port threw");
        const threads = this.view(read);
        if (answer === "posted") return { outcome: { ok: true, data: { threadId: write.kind === "start" ? id : write.threadId, commentId: write.kind === "reply" ? id : null } }, threads };
        return { outcome: { ok: false, failure: { kind: WIRE[answer], message: answer, retryAfterSecs: null } }, threads };
      },
      reread: async () => { this.rereads += 1; return this.view(this.recheck()); },
    };
  }
}

interface Model {
  remaining: WriteKind[]; draft: string | null; discarded: string | null;
  failure: { kind: FailureKind; write: WriteKind; applied: boolean; body: string | null } | null;
  refused: WriteKind[]; posted: string[]; sends: number; rereads: number;
}

function modelSend(m: Model, next: () => { answer: Answer; read: Read }) {
  while (m.remaining.length > 0) {
    const write = required(m.remaining[0]);
    const body = isText(write) ? trimmed(m.draft) : null;
    if (body === "") return;
    const { answer, read } = next();
    m.sends += 1;
    const applied = lands(answer);
    if (applied && body !== null) m.posted.push(body);
    let failed: FailureKind | null = answer === "forbidden" || answer === "rejected" || answer === "transient" ? answer : null;
    if (!failed && answer !== "posted") {
      if (answer.startsWith("threw") || read === "failed") failed = "ambiguous";
      else if (read === "blind" && isText(write)) failed = "unconfirmed";
      else if (!applied) failed = "ambiguous";
    }
    if (failed) { m.failure = { kind: failed, write, applied, body }; if (failed === "forbidden" && !m.refused.includes(write)) m.refused.push(write); return; }
    m.failure = null; m.remaining.shift();
    if (body !== null) { m.draft = null; m.discarded = null; }
  }
}

function modelRetry(m: Model, retryRead: Read, next: () => { answer: Answer; read: Read }) {
  const f = m.failure;
  if (!f || (f.kind !== "ambiguous" && f.kind !== "transient")) return;
  if (f.kind === "ambiguous") {
    m.rereads += 1;
    if (retryRead === "failed") return;
    if (retryRead === "blind" && isText(f.write)) { m.failure = { ...f, kind: "unconfirmed" }; return; }
    if (f.applied) {
      m.failure = null; m.remaining.shift();
      if (f.body !== null) { m.discarded = m.draft !== null && trimmed(m.draft) !== f.body ? m.draft : null; m.draft = null; }
    }
  }
  modelSend(m, next);
}

describe("ThreadWrites model and contracts", () => {
  it("landed() agrees with applyThreadWrite and reports unknown when blind", () => {
    hegel.test((tc) => {
      const threads = ["PRRT_a", "PRRT_b"].map((id) => reviewThread(id, { resolved: tc.draw(gs.booleans()), line: tc.draw(gs.sampledFrom([13, 20])), author: tc.draw(gs.sampledFrom([VIEWER, "alice"])), body: tc.draw(gs.sampledFrom(BODIES)) }));
      const kind = tc.draw(gs.sampledFrom(["reply", "resolve", "reopen", "start"] as const));
      const threadId = tc.draw(gs.sampledFrom(["PRRT_a", "PRRT_b"]));
      const body = tc.draw(gs.sampledFrom(BODIES)).trim();
      const write: GithubThreadWrite = kind === "start" ? { kind, pullRequestId: PR_ID, path: "src/lib.rs", side: tc.draw(gs.sampledFrom(["LEFT", "RIGHT"] as const)), startLine: null, line: tc.draw(gs.sampledFrom([13, 20])), body } : kind === "reply" ? { kind, threadId, body } : { kind, threadId };
      const viewer = tc.draw(gs.sampledFrom([VIEWER, null]));
      const truncated = tc.draw(gs.booleans());
      const before = matching(prThreads(threads, viewer, truncated), write);
      const after = prThreads(applyThreadWrite(threads, write, VIEWER, "PRRT_new"), viewer, truncated);
      const toggle = kind === "resolve" || kind === "reopen";
      if (!toggle && (viewer === null || (kind === "start" && truncated))) { expect(before).toBeNull(); expect(landed(after, write, before)).toEqual({ kind: "unknown" }); return; }
      expect(landed(prThreads(threads, viewer, truncated), write, before)).toEqual({ kind: "absent" });
      const noop = toggle && threads.find((t) => t.id === threadId)?.resolved === (kind === "resolve");
      expect(landed(after, write, before)).toMatchObject(noop ? { kind: "absent" } : { kind: "landed", threadId: kind === "start" ? "PRRT_new" : threadId });
    }, { testCases: 200 });
  });

  it("matches the reference model across failure sequences without duplicate posts", () =>
    hegel.testAsync(async (tc) => {
      const kind = tc.draw(gs.sampledFrom<PlanKind>(["reply", "reply_resolve", "resolve", "reopen", "start"]));
      const key = kind === "start" ? COMMENT : REPLY;
      let queued: { answer: Answer; read: Read }[] = [];
      let retryRead: Read = "fresh";
      const gh = new FakeGithub([reviewThread("PRRT_a", { body: "Fix", resolved: kind === "reopen", viewerCanUnresolve: true })], () => { const d = { answer: tc.draw(gs.sampledFrom(ANSWERS)), read: tc.draw(gs.sampledFrom(READS)) }; queued.push(d); return d; }, () => retryRead);
      const store = new ThreadWrites();
      const remaining: WriteKind[] = kind === "reply_resolve" ? ["reply", "resolve"] : [kind === "reply" ? "reply" : kind];
      const text = remaining.some(isText);
      const m: Model = { remaining, draft: text ? "Fixed." : null, discarded: null, failure: null, refused: [], posted: [], sends: 0, rereads: 0 };
      if (text) store.open(key, "Fixed.");
      for (let r = 0; r < tc.draw(gs.integers({ minValue: 1, maxValue: 5 })); r += 1) {
        if (r > 0 && m.draft !== null) { const next = tc.draw(gs.sampledFrom([m.draft, "Fixed, thanks.", ""])); store.edit(key, next); m.draft = next; }
        queued = [];
        if (m.remaining.length === 0 || (m.failure?.kind === "rejected" && !isText(m.failure.write))) break;
        if (!m.failure || m.failure.kind === "rejected") { await store.post(key, planOf(kind), gh.port()); modelSend(m, () => required(queued.shift())); }
        else { retryRead = tc.draw(gs.sampledFrom(READS)); await store.retry(key, gh.port()); modelRetry(m, retryRead, () => required(queued.shift())); }
        const slot = store.slot(key);
        expect({ pending: slot.pending, draft: slot.draft, discarded: slot.discarded, kind: slot.failure?.kind ?? null, sent: slot.failure?.sent.kind ?? null, refused: [...slot.refused].sort(), sends: gh.sends.length, rereads: gh.rereads })
          .toEqual({ pending: null, draft: m.draft, discarded: m.discarded, kind: m.failure?.kind ?? null, sent: m.failure?.write ?? null, refused: [...m.refused].sort(), sends: m.sends, rereads: m.rereads });
        const posted = required(gh.threads[0]).comments.filter((c) => c.author?.login === VIEWER).map((c) => c.body)
          .concat(gh.threads.filter((t) => t.comments[0]?.author?.login === VIEWER).map((t) => required(t.comments[0]).body));
        expect(posted.length).toBeLessThanOrEqual(1);
        expect(posted).toEqual(m.posted);
      }
    }, { testCases: 250 }));

  it("enforces PR scope, 403 refusal memory, discard/undo, and relink without re-posting", async () => {
    const gh = new FakeGithub([reviewThread("PRRT_a")], () => ({ answer: "forbidden", read: "fresh" }), () => "fresh");
    const store = new ThreadWrites();
    await store.post(REPLY, planOf("resolve"), gh.port());
    expect(threadOffers(required(gh.threads[0]), store.slot(REPLY))).toEqual({ reply: true, toggle: null, replyAndResolve: false });
    store.forget(REPLY); expect(store.slot(REPLY).refused).toEqual(["resolve"]);
    store.open(REPLY, "Draft"); store.discard(REPLY); store.undo(REPLY); expect(store.slot(REPLY).draft).toBe("Draft");
    const gh2 = new FakeGithub([reviewThread("PRRT_a")], () => ({ answer: "posted", read: "failed" }), () => "fresh");
    const key = discussionReplySlot(SCOPE, "d-1", "PRRT_a");
    let failSave = true; const saves: PostedWrite[] = [];
    const port = gh2.port(SCOPE, (p) => { saves.push(p); if (failSave) throw new Error("catalog down"); });
    store.open(key, "Thanks"); await store.post(key, planOf("reply"), port);
    expect(store.slot(key).unlinked).toMatchObject({ scope: SCOPE, message: "catalog down", post: { kind: "reply", commentId: "PRRT_n1" } });
    await store.relink(key, gh2.port("example/demo-repo#8")); expect(saves).toHaveLength(1);
    failSave = false; await store.relink(key, port);
    expect(saves).toHaveLength(2); expect(store.slot(key).unlinked).toBeNull(); expect(gh2.sends).toHaveLength(1);
  });
});
