import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type {
  ComparisonEndpoint,
  ComparisonRequest,
  GithubFailure,
  GithubPrReviewThreads,
} from "../../../bindings";
import type { LinkedPr } from "../../../stores/prLinks";
import {
  publishedPrRead,
  type PrReviewThreadsState,
  type PublishedPrRead,
} from "../../../stores/worktreePrStore";
import type { ChangesSource } from "../../../stores/chatSideColumnStore";
import { localWorkText, scoreTargetFor, shownComparison } from "./changesQuery";

/*
 * What Changes compares, as a pure function of the chosen source, the
 * linked PR's last read and the worktree's chosen comparison:
 *
 * - without a linked PR (or a branch), it is the chosen comparison, as
 *   before PR views existed, whatever the saved source says;
 * - the PR view loads only the PR's published commits, never the chosen
 *   base or target, and waits (no query) until they are read;
 * - the worktree view keeps naming the PR, so the switch can go back.
 */

const ENDPOINTS: ComparisonEndpoint[] = [
  { kind: "working_tree" },
  { kind: "head" },
  { kind: "ref", value: "refs/heads/main" },
  { kind: "worktree", value: "/elsewhere" },
];
const FAILURE: GithubFailure = {
  kind: "rate_limited",
  message: "Slow down",
  retryAfterSecs: 30,
};
const oid = (digit: number) => String(digit).repeat(40);

const drawRequest = (tc: hegel.TestCase): ComparisonRequest => ({
  base: tc.draw(gs.booleans()) ? null : tc.draw(gs.sampledFrom(ENDPOINTS)),
  target: tc.draw(gs.sampledFrom(ENDPOINTS)),
  merge_base: tc.draw(gs.booleans()),
});

function drawRead(tc: hegel.TestCase): PublishedPrRead | null {
  const prNumber = tc.draw(gs.integers({ minValue: 1, maxValue: 9 }));
  switch (tc.draw(gs.sampledFrom(["none", "reading", "failed", "ready"]))) {
    case "none":
      return null;
    case "reading":
      return { status: "reading", prNumber };
    case "failed":
      return { status: "failed", prNumber, failure: FAILURE };
    default:
      return {
        status: "ready",
        prNumber,
        pr: {
          repo: "example/demo-repo",
          number: prNumber,
          headOid: oid(tc.draw(gs.integers({ minValue: 1, maxValue: 4 }))),
          baseOid: oid(tc.draw(gs.integers({ minValue: 5, maxValue: 9 }))),
        },
      };
  }
}

test("Changes shows the PR's own commits only when a PR is linked and chosen", () =>
  hegel.test(
    (tc) => {
      const source = tc.draw(gs.sampledFrom<ChangesSource>(["pr", "worktree"]));
      const read = drawRead(tc);
      const branch = tc.draw(gs.sampledFrom([null, "feature/total"]));
      const request = drawRequest(tc);
      const shown = shownComparison(source, read, branch, request);
      const linked = read !== null && branch !== null;

      if (!linked || source === "worktree") {
        expect(shown).toEqual({
          view: "worktree",
          query: { kind: "comparison", request },
          prNumber: linked ? read.prNumber : null,
        });
        return;
      }
      expect(shown.view).toBe("pr");
      expect(shown.prNumber).toBe(read.prNumber);
      if (shown.view !== "pr") return;
      expect(shown.query).toEqual(
        read.status === "ready" ? { kind: "pr", branch, pr: read.pr } : null
      );
      expect(shown.failure).toBe(
        read.status === "failed" ? read.failure : null
      );
      // The chosen comparison never reaches the PR view.
      expect(shownComparison(source, read, branch, drawRequest(tc))).toEqual(
        shown
      );
    },
    { testCases: 300 }
  ));

const linkedPr = (number: number): LinkedPr => ({
  host: "github.com",
  owner: "example",
  repo: "demo-repo",
  number,
  title: "",
  state: "open",
  url: `https://github.com/example/demo-repo/pull/${number}`,
});

const threadsRead = (
  repo: string,
  prNumber: number
): GithubPrReviewThreads => ({
  repo,
  prNumber,
  pullRequestId: `PR_${prNumber}`,
  viewerLogin: null,
  headOid: oid(1),
  baseOid: oid(2),
  threads: [],
  truncated: false,
});

test("a PR's commits come from its own thread read, kept through later reads", () =>
  hegel.test(
    (tc) => {
      const number = tc.draw(gs.integers({ minValue: 1, maxValue: 3 }));
      const readNumber = tc.draw(gs.integers({ minValue: 1, maxValue: 3 }));
      const repo = tc.draw(
        gs.sampledFrom(["example/demo-repo", "Example/Demo-Repo", "bob/demo"])
      );
      const threads: PrReviewThreadsState = {
        data: tc.draw(gs.booleans()) ? threadsRead(repo, readNumber) : null,
        loading: tc.draw(gs.booleans()),
        error: tc.draw(gs.booleans()) ? FAILURE : null,
      };
      const read = publishedPrRead(linkedPr(number), threads);
      const own =
        threads.data !== null &&
        readNumber === number &&
        repo.toLowerCase() === "example/demo-repo";

      expect(read.prNumber).toBe(number);
      if (own) {
        expect(read).toEqual({
          status: "ready",
          prNumber: number,
          pr: { repo, number, headOid: oid(1), baseOid: oid(2) },
        });
      } else if (threads.error && !threads.loading) {
        expect(read).toEqual({
          status: "failed",
          prNumber: number,
          failure: FAILURE,
        });
      } else {
        expect(read).toEqual({ status: "reading", prNumber: number });
      }
    },
    { testCases: 300 }
  ));

test("the left-out local work is described exactly when there is some", () =>
  hegel.test(
    (tc) => {
      const commits = tc.draw(gs.integers({ minValue: 0, maxValue: 12 }));
      const uncommitted = tc.draw(gs.booleans());
      const text = localWorkText({ commits, uncommitted });
      if (commits === 0 && !uncommitted) {
        expect(text).toBeNull();
        return;
      }
      expect(text).not.toBeNull();
      expect(text!.includes(`${commits} local commit`)).toBe(commits > 0);
      expect(text![0]).toBe(text![0].toUpperCase());
      expect(text!.includes(commits === 1 ? "commit " : "commits ")).toBe(
        commits > 0
      );
      expect(text!.toLowerCase().includes("uncommitted edits")).toBe(
        uncommitted
      );
      expect(text!.endsWith("on the PR head yet.")).toBe(true);
    },
    { testCases: 100 }
  ));

test("scores go to the linked ticket, naming the PR only for its published snapshot", () => {
  const pr = {
    repo: "owner/repo",
    number: 7,
    baseOid: "base",
    headOid: "head",
  };
  const query = { kind: "pr", branch: "feature", pr } as const;
  const snapshot = {
    base_commit: "merge-base",
    selected_base_commit: "base",
    target_commit: "head",
    working_tree: false,
    merge_base: true,
  };
  expect(scoreTargetFor(query, snapshot, "ticket")).toEqual({
    kind: "pull_request",
    ticket_id: "ticket",
    pr: { owner: "owner", repo: "repo", number: 7 },
  });
  const unnamed = { kind: "ticket", ticket_id: "ticket" };
  for (const mismatch of [
    { working_tree: true },
    { selected_base_commit: "old" },
    { target_commit: "old" },
  ]) {
    expect(
      scoreTargetFor(query, { ...snapshot, ...mismatch }, "ticket")
    ).toEqual(unnamed);
  }
  expect(scoreTargetFor(null, snapshot, "ticket")).toEqual(unnamed);
  expect(scoreTargetFor(query, null, "ticket")).toEqual(unnamed);
  expect(scoreTargetFor(query, snapshot, null)).toBeNull();
  for (const id of ["epic-1", "ticket-1", "task-1"]) {
    expect(scoreTargetFor(null, snapshot, id)).toEqual({
      kind: "ticket",
      ticket_id: id,
    });
  }
});
