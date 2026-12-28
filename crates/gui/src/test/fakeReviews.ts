import { act } from "@testing-library/react";
import { vi } from "vitest";
import type {
  BranchPr,
  BranchReviewDetail,
  ReviewDiscussion,
  ReviewDiscussionAnchor,
  BranchStanding,
  BranchSync,
  BranchUpdate,
  ChangeChunk,
  GithubPrCheck,
  GithubPullRequest,
  GithubReviewThread,
  GithubThreadPlacement,
  LocalChatHarnessCatalog,
  PlacedFinding,
  Placement,
  StoryState,
  WorktreeChange,
} from "../bindings";
import { emitLocalServerEvent, localServerRpcResult } from "../localServerClient";
import { isOpen } from "../pages/review/findings";
import { changed } from "./fakeFindings";
import { testProjectScope } from "./projectScope";
import { required } from "./required";
import { fnv1a64 } from "../utils/fnv1a64";

/** Each file's hunks, by their text. */
export type Files = Record<string, string[]>;

const modified = (path: string, hunks: string[]): WorktreeChange => ({
  path,
  old_path: null,
  status: "modified",
  marker: null,
  totals: { additions: hunks.length, deletions: hunks.length, binary_files: 0 },
  patch: `${[
    `diff --git a/${path} b/${path}`,
    `--- a/${path}`,
    `+++ b/${path}`,
    ...hunks.flatMap((text, i) => [
      `@@ -${String(i * 20 + 1)},1 +${String(i * 20 + 1)},1 @@`,
      "-old",
      `+${text}`,
    ]),
  ].join("\n")}\n`,
});

const binary = (path: string): WorktreeChange => ({
  path,
  old_path: null,
  status: "modified",
  marker: "binary",
  totals: { additions: 0, deletions: 0, binary_files: 1 },
  patch: "",
  content: "old..new",
});
const chunksOf = (files: Files): ChangeChunk[] =>
  Object.entries(files).flatMap(([path, hunks]) =>
    hunks.map((text) => ({ path, fingerprint: fnv1a64([path, "-old", `+${text}`].join("\n")), scope: "", lines: null })));

/** One provider with one model, which writes the stories. */
export const CATALOG: LocalChatHarnessCatalog = {
  default_harness: "claude",
  default_provider: "anthropic",
  providers: [{ id: "anthropic", label: "Anthropic", harness: "claude", custom: false, available: true, unavailable_reason: null, default_model_id: "sonnet", models: [{ id: "sonnet", label: "Sonnet", description: null }] }],
  harnesses: [{ harness: "claude", label: "Claude", available: true, unavailable_reason: null, default_model_id: "sonnet", reasoning_efforts: [], permission_modes: [], models: [{ id: "sonnet", label: "Sonnet", description: null }] }],
} as unknown as LocalChatHarnessCatalog;
export const STORY_MODEL = { harness: "claude", providerId: "anthropic", modelId: "sonnet", reasoningEffort: null };
export const NO_STORY: StoryState = { status: { kind: "none" }, title: null, stale: null };

export const PR_HEAD = "d".repeat(40);

export const pullRequest: GithubPullRequest = {
  owner: "example", repo: "demo-repo", number: 7, title: "Retry less", state: "open", headRef: "feature/x",
  headRepo: "example/demo-repo", baseRef: "main", url: "https://github.com/example/demo-repo/pull/7", author: "ada", updatedAt: null,
};

export const check = (name: string, status: GithubPrCheck["status"]): GithubPrCheck => ({
  id: name, name, provider: "GitHub Actions", status, outcome: status === "failed" ? "failure" : null, startedAt: null, completedAt: null,
  url: null, summary: null, failedStep: null, actionsJob: true, actionsRun: "1", rerun: status === "failed" ? "allowed" : "not_applicable", cancel: "not_applicable",
});

export const comment = (id: string, body: string, path = "a.rs", resolved = false): GithubReviewThread => ({
  id, resolved, viewerCanReply: true, viewerCanResolve: !resolved, viewerCanUnresolve: resolved, commentsTruncated: false,
  anchor: { path, side: "RIGHT", startSide: null, line: 1, startLine: null, originalLine: 1, originalStartLine: null, originalCommitOid: null, fileLevel: false, outdated: false },
  comments: [{ id: `${id}-1`, author: { login: "ada" }, body, createdAt: null, url: `${pullRequest.url}#${id}` }],
});

/** What is outside this machine: the remote, and GitHub. */
class Outside {
  answer: BranchPr = { status: "none" };
  sync: BranchSync = { state: "in_sync" };
  remote: string | null = "origin";
  pushed: string | null = PR_HEAD;
  checks: GithubPrCheck[] = [];
  threads: GithubReviewThread[] = [];
  placements = new Map<string, GithubThreadPlacement>();
  update: BranchUpdate = { kind: "updated" };

  open(pr: Partial<GithubPullRequest> = {}) {
    this.answer = { status: "found", host: "github.com", pr: { ...pullRequest, ...pr }, head: PR_HEAD };
  }

  standing = (): BranchStanding => ({ sync: this.sync, remote: this.remote, local: "e".repeat(40), pushed: this.pushed });

  reply(op: string, params: Record<string, unknown>): unknown {
    switch (op) {
      case "get_branch_prs":
        return { root: "/repo", prs: (params.branches as unknown[]).map(() => this.answer) };
      case "get_branch_standings":
        return (params.branches as unknown[]).map(this.standing);
      case "fetch_review_branch":
        if (this.sync.state === "not_fetched") this.sync = { state: "behind", behind: 1 };
        return this.standing();
      case "update_review_branch":
        if (this.update.kind === "updated") this.sync = { state: "in_sync" };
        return this.update;
      default:
        return this.github(op, params);
    }
  }

  private github(op: string, params: Record<string, unknown>): unknown {
    const { repo, number: prNumber } = pullRequest;
    const name = `example/${repo}`;
    switch (op) {
      case "poll_github_prs": {
        const pr = this.answer.status === "found" ? this.answer.pr : pullRequest;
        const checks = { prNumber, repo: name, headSha: PR_HEAD, checks: this.checks, truncated: false };
        return {
          remotes: [{ host: "github.com", repo: name, openPrs: { status: "not_requested" }, pullRequests: [{ number: prNumber, result: { status: "read", pr, checks } }] }],
          holdOffSecs: null,
        };
      }
      case "get_github_pr_review_threads":
        return { repo: name, prNumber, pullRequestId: "PR_1", headOid: PR_HEAD, baseOid: "f".repeat(40), viewerLogin: "me", threads: this.threads, truncated: false };
      case "map_worktree_pr_review_threads":
        return this.threads.map(({ id }) => ({ threadId: id, placement: this.placements.get(id) ?? { kind: "anchored", startLine: 1, line: 1, publishedLine: 1 } }));
      case "write_github_pr_review_thread": {
        const { threadId } = (params as { write: { threadId: string } }).write;
        this.threads = this.threads.map((thread) => (thread.id === threadId ? { ...thread, resolved: true } : thread));
        return { threadId, commentId: null };
      }
      default:
        return null;
    }
  }
}

/** A daemon holding one review, whose branch moves as the test says. */
export class Daemon {
  marks = new Set<string>();
  worktree: BranchReviewDetail["worktree"] = { path: "/w/feature", main: false, rebasing: false };
  uncommitted = false;
  /** Paths whose contents are binary: listed without a patch. */
  binary = new Set<string>();
  failing = new Map<string, string>();
  revisions: Files[] = [];
  outside = new Outside();
  discussions: ReviewDiscussion[] = [];
  story: StoryState = NO_STORY;
  told: BranchReviewDetail["told"] = null;
  findings: PlacedFinding[] = [];

  constructor(files: Files) {
    this.revisions.push(files);
  }

  detail(): BranchReviewDetail {
    const number = this.revisions.length;
    const files = required(this.revisions.at(-1));
    return {
      review: {
        id: "r1",
        project_id: testProjectScope.project_id,
        branch: "feature/x",
        base: "refs/remotes/origin/main",
        ticket_id: null,
        pr: null,
        reviewed_count: this.marks.size,
        open_finding_count: this.findings.filter(isOpen).length,
        created_at: "",
        updated_at: "",
        revision: {
          id: `rev-${String(number)}`,
          review_id: "r1",
          number,
          capture: { merge_base: "aaaaaaaaaaaa", head: "bbbbbbbbbbbb", snapshot: this.uncommitted ? "cccc" : null, omitted: [] },
          chunk_count: Object.values(files).flat().length,
          created_at: "",
        },
      },
      worktree: this.worktree,
      story: this.story,
      told: this.told,
      chunks: chunksOf(files),
      reviewed: [...this.marks],
      discussions: this.discussions,
      findings: this.findings,
    };
  }

  answer(op: string, params: Record<string, unknown>): unknown {
    switch (op) {
      case "list_reviews":
        return [this.detail()];
      case "list_review_branches":
        return {
          local: [{ name: "feature/x", remote: null, committed_at: "" }, { name: "feature/new", remote: null, committed_at: "" }],
          remote: [],
          remotes: [],
          fetched_at: null,
        };
      case "measure_review_branch":
        return { files: 1, chunks: 1, uncommitted: 0 };
      case "get_review":
        return this.detail();
      case "get_review_changes":
        return this.changes(params);
      case "set_chunk_reviewed": {
        const fingerprint = String(params.fingerprint);
        if (params.reviewed) this.marks.add(fingerprint);
        else this.marks.delete(fingerprint);
        return null;
      }
      case "open_review":
        this.worktree = { path: "/w/feature", main: false, rebasing: false };
        return this.detail();
      default:
        return this.answerDiscussion(op, params);
    }
  }

  private answerDiscussion(op: string, params: Record<string, unknown>): unknown {
    switch (op) {
      case "start_review_discussion":
        return this.start(params.anchor as ReviewDiscussionAnchor, String(params.question));
      case "delete_review_discussion":
        this.discussions = this.discussions.filter(({ discussion }) => discussion.id !== params.discussion_id);
        return undefined;
      case "dismiss_review_finding":
      case "reopen_review_finding":
        this.findings = this.findings.map((placed) => changed(placed, params));
        return undefined;
      default:
        return this.storyAnswer(op, params);
    }
  }

  private storyAnswer(op: string, params: Record<string, unknown>): unknown {
    switch (op) {
      case "get_supported_local_chat_harnesses":
        return CATALOG;
      case "update_branch_story":
        this.story = { ...this.story, status: { kind: "writing", mode: params.mode as "fit" | "rewrite" } };
        return null;
      case "stop_branch_story":
        this.story = { ...this.story, status: { kind: this.told ? "ready" : "none" } };
        return null;
      default:
        return this.outside.reply(op, params);
    }
  }

  start(anchor: ReviewDiscussionAnchor, question: string): ReviewDiscussion {
    const { path, range } = anchor;
    const started: ReviewDiscussion = {
      discussion: {
        id: `review-discussion-${String(this.discussions.length + 1)}`,
        review_id: "r1",
        anchor,
        question,
        agent: null,
        created_at: "",
      },
      lines: { path, range },
    };
    this.discussions = [...this.discussions, started];
    return started;
  }

  private changes(params: Record<string, unknown>) {
    const files = required(this.revisions[Number(String(params.revision_id).slice(4)) - 1]);
    return {
      root: "/repo",
      changes: {
        base_branch: null,
        base_unavailable: null,
        files: Object.entries(files).map(([path, hunks]) => (this.binary.has(path) ? binary(path) : modified(path, hunks))),
        comparison: { base_commit: "a", selected_base_commit: "a", target_commit: "b", working_tree: false, merge_base: false },
        totals: { additions: 0, deletions: 0, binary_files: 0 },
      },
    };
  }

  /** The story is there, or placed anew: `chapters` name their chunks by position. */
  tell(chapters: Record<string, number[]>, rest: Partial<Placement> & Partial<StoryState> & { unverified?: string[] } = {}) {
    const { left_out = [], new: added = [], gone = 0, diagrams = [], unverified = [], stale = null, status = { kind: "ready" } } = rest;
    const placed = Object.entries(chapters).map(([title, at]) => ({
      title,
      summary: "",
      chunks: at.map((chunk) => ({ chunk, why: `why ${String(chunk)}`, changed: false })),
    }));
    this.story = { status, title: "Spin the widgets", stale };
    this.told = { explanation: "Widgets spin.", unverified, model: "sonnet", written_at: "", placement: { chapters: placed, left_out, new: added, gone, diagrams } };
  }

  move(files: Files) {
    this.revisions.push(files);
    this.push("updated");
  }

  push(change: string) {
    act(() => {
      emitLocalServerEvent("branch-review-changed", { projectId: testProjectScope.project_id, reviewId: "r1", change });
    });
  }

  calls = (op: string) => vi.mocked(localServerRpcResult).mock.calls.filter(([name]) => name === op);
}
