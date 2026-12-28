import type {
  BranchPr,
  BranchStanding,
  BranchSync,
  BranchUpdate,
  GithubCiRun,
  GithubPrCheck,
  GithubPullRequest,
  GithubReviewThread,
  GithubThreadPlacement,
  ReviewBranches,
} from "../bindings";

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

export const BRANCHES: ReviewBranches = {
  local: [{ name: "feature/x", remote: null, committed_at: "" }, { name: "feature/new", remote: null, committed_at: "" }],
  remote: [],
  remotes: [],
  fetched_at: null,
};

/** What is outside this machine: the remote, and GitHub. */
export class Outside {
  answer: BranchPr = { status: "none" };
  sync: BranchSync = { state: "in_sync" };
  remote: string | null = "origin";
  pushed: string | null = PR_HEAD;
  checks: GithubPrCheck[] = [];
  run: GithubCiRun | null = null;
  threads: GithubReviewThread[] = [];
  placements = new Map<string, GithubThreadPlacement>();
  update: BranchUpdate = { kind: "updated" };

  open(pr: Partial<GithubPullRequest> = {}) {
    this.answer = { status: "found", host: "github.com", pr: { ...pullRequest, ...pr }, head: PR_HEAD, merged: null };
  }

  standing = (): BranchStanding => ({ sync: this.sync, remote: this.remote, local: "e".repeat(40), pushed: this.pushed });

  reply(op: string, params: Record<string, unknown>): unknown {
    switch (op) {
      case "get_branch_prs":
        return { root: "/repo", prs: (params.branches as unknown[]).map(() => this.answer) };
      case "get_branch_standings":
        return (params.branches as unknown[]).map(this.standing);
      case "fetch_review_branches":
        return BRANCHES;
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
      case "get_github_ci_run":
        return this.run;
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
