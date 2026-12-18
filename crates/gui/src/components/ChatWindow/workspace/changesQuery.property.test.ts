import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { ComparisonEndpoint, ComparisonRequest, GithubFailure, GithubPrReviewThreads } from "../../../bindings";
import { publishedPrRead, type PrReviewThreadsState, type PublishedPrRead } from "../../../query/githubPrView";
import type { LinkedPr } from "../../../query/prLinks";
import type { ChangesSource } from "../../../stores/panels";
import { required } from "../../../test/required";
import { localWorkText, scoreTargetFor, shownComparison } from "./changesQuery";

const ENDPOINTS: ComparisonEndpoint[] = [{ kind: "working_tree" }, { kind: "head" }, { kind: "ref", value: "refs/heads/main" }, { kind: "worktree", value: "/elsewhere" }];
const FAILURE: GithubFailure = { kind: "rate_limited", message: "Slow down", retryAfterSecs: 30 };
const oid = (d: number) => String(d).repeat(40);
const drawRequest = (tc: hegel.TestCase): ComparisonRequest => ({ base: tc.draw(gs.booleans()) ? null : tc.draw(gs.sampledFrom(ENDPOINTS)), target: tc.draw(gs.sampledFrom(ENDPOINTS)), merge_base: tc.draw(gs.booleans()) });
const drawRead = (tc: hegel.TestCase): PublishedPrRead | null => {
  const prNumber = tc.draw(gs.integers({ minValue: 1, maxValue: 9 }));
  const kind = tc.draw(gs.sampledFrom(["none", "reading", "failed", "ready"] as const));
  if (kind === "none") return null;
  if (kind === "reading") return { status: "reading", prNumber };
  if (kind === "failed") return { status: "failed", prNumber, failure: FAILURE };
  return { status: "ready", prNumber, pr: { repo: "example/demo-repo", number: prNumber, headOid: oid(tc.draw(gs.integers({ minValue: 1, maxValue: 4 }))), baseOid: oid(tc.draw(gs.integers({ minValue: 5, maxValue: 9 }))) } };
};

test("Changes shows PR commits only when linked and chosen, ignoring comparison request", () => {
  hegel.test((tc) => {
    const source = tc.draw(gs.sampledFrom<ChangesSource>(["pr", "worktree"])), read = drawRead(tc), branch = tc.draw(gs.sampledFrom([null, "feature/total"])), request = drawRequest(tc);
    const shown = shownComparison(source, read, branch, request), linked = read !== null && branch !== null;
    if (!linked || source === "worktree") { expect(shown).toEqual({ view: "worktree", query: { kind: "comparison", request }, prNumber: linked ? read.prNumber : null }); return; }
    expect(shown).toEqual({ view: "pr", prNumber: read.prNumber, query: read.status === "ready" ? { kind: "pr", branch, pr: read.pr } : null, failure: read.status === "failed" ? read.failure : null });
    expect(shownComparison(source, read, branch, drawRequest(tc))).toEqual(shown);
  }, { testCases: 200 });
});

test("publishedPrRead matches own repo/number and tracks ready/failed/reading", () => {
  hegel.test((tc) => {
    const num = tc.draw(gs.integers({ minValue: 1, maxValue: 3 })), readNum = tc.draw(gs.integers({ minValue: 1, maxValue: 3 }));
    const repo = tc.draw(gs.sampledFrom(["example/demo-repo", "Example/Demo-Repo", "bob/demo"]));
    const data: GithubPrReviewThreads | null = tc.draw(gs.booleans()) ? { repo, prNumber: readNum, pullRequestId: `PR_${String(readNum)}`, viewerLogin: null, headOid: oid(1), baseOid: oid(2), threads: [], truncated: false } : null;
    const threads: PrReviewThreadsState = { data, loading: tc.draw(gs.booleans()), error: tc.draw(gs.booleans()) ? FAILURE : null };
    const pr: LinkedPr = { host: "github.com", owner: "example", repo: "demo-repo", number: num, title: "", state: "open", url: `https://github.com/example/demo-repo/pull/${String(num)}` };
    const own = data !== null && readNum === num && repo.toLowerCase() === "example/demo-repo";
    expect(publishedPrRead(pr, threads)).toEqual(
      own ? { status: "ready", prNumber: num, pr: { repo, number: num, headOid: oid(1), baseOid: oid(2) } }
        : threads.error && !threads.loading ? { status: "failed", prNumber: num, failure: FAILURE } : { status: "reading", prNumber: num }
    );
  }, { testCases: 200 });
});

test("localWorkText and scoreTargetFor handle local work and PR snapshot matching", () => {
  hegel.test((tc) => {
    const commits = tc.draw(gs.integers({ minValue: 0, maxValue: 12 })), uncommitted = tc.draw(gs.booleans()), text = localWorkText({ commits, uncommitted });
    if (commits === 0 && !uncommitted) { expect(text).toBeNull(); return; }
    const s = required(text);
    expect([s[0], s.includes(`${String(commits)} local ${commits === 1 ? "commit" : "commits"}`), s.toLowerCase().includes("uncommitted edits"), s.endsWith("on the PR head yet.")]).toEqual([required(s[0]).toUpperCase(), commits > 0, uncommitted, true]);
  }, { testCases: 80 });

  const query = { kind: "pr", branch: "feature", pr: { repo: "owner/repo", number: 7, baseOid: "base", headOid: "head" } } as const;
  const snap = { base_commit: "mb", selected_base_commit: "base", target_commit: "head", working_tree: false, merge_base: true };
  expect(scoreTargetFor(query, snap, "ticket")).toEqual({ kind: "pull_request", ticket_id: "ticket", pr: { owner: "owner", repo: "repo", number: 7 } });
  for (const mismatch of [{ working_tree: true }, { selected_base_commit: "old" }, { target_commit: "old" }])
    expect(scoreTargetFor(query, { ...snap, ...mismatch }, "ticket")).toEqual({ kind: "ticket", ticket_id: "ticket" });
  expect([scoreTargetFor(null, snap, "ticket"), scoreTargetFor(query, null, "ticket"), scoreTargetFor(query, snap, null)]).toEqual([{ kind: "ticket", ticket_id: "ticket" }, { kind: "ticket", ticket_id: "ticket" }, null]);
});
