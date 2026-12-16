import type {
  GithubFailure,
  GithubPrChecks,
  GithubPrReviewThreads,
  GithubPullRequest,
  PublishedPr,
  WorktreeGithub,
} from "../bindings";
import type { BranchLink, LinkedPr } from "../stores/prLinks";

export const CHECKS_STALE_AFTER_MS = 10 * 60_000;
export const WRITE_PENDING_MAX_MS = 3 * 60_000;

export type PrRead =
  | { status: "idle" }
  | { status: "refreshing" }
  | {
      status: "failed";
      failure: GithubFailure;
      retryAt: number | null;
      attempt: number;
    };

export type PrWriteState =
  | { status: "requesting" }
  | { status: "requested"; at: number }
  | { status: "failed"; message: string };

export interface RepoOpenPrs {
  prs: GithubPullRequest[];
  complete: boolean;
}

export interface PrReviewThreadsState {
  data: GithubPrReviewThreads | null;
  loading: boolean;
  error: GithubFailure | null;
}

const IDLE_REVIEW_THREADS: PrReviewThreadsState = {
  data: null,
  loading: false,
  error: null,
};

export function openThreadCount(threads: PrReviewThreadsState): number {
  return threads.data?.threads.filter((thread) => !thread.resolved).length ?? 0;
}

export type PublishedPrRead =
  | { status: "reading"; prNumber: number }
  | { status: "failed"; prNumber: number; failure: GithubFailure }
  | { status: "ready"; prNumber: number; pr: PublishedPr };

export function publishedPrRead(pr: LinkedPr, threads: PrReviewThreadsState): PublishedPrRead {
  const prNumber = pr.number;
  const data = threads.data;
  if (data?.prNumber === prNumber && data.repo.toLowerCase() === `${pr.owner}/${pr.repo}`.toLowerCase())
    return {
      status: "ready",
      prNumber,
      pr: {
        repo: data.repo,
        number: prNumber,
        headOid: data.headOid,
        baseOid: data.baseOid,
      },
    };
  return threads.error && !threads.loading
    ? { status: "failed", prNumber, failure: threads.error }
    : { status: "reading", prNumber };
}

export interface PrChecksState {
  snapshot: GithubPrChecks | null;
  fetchedAt: number | null;
  reruns: Readonly<Record<string, PrWriteState>>;
  cancels: Readonly<Record<string, PrWriteState>>;
  awaitingHead: string | null;
  reviewThreads: PrReviewThreadsState;
}

export interface WorktreePrEntry extends PrChecksState {
  link: BranchLink;
  github: WorktreeGithub | null;
  read: PrRead;
  linking: boolean;
  error: GithubFailure | null;
  openPrs: Readonly<Partial<Record<string, RepoOpenPrs>>>;
  newer: GithubPullRequest | null;
}

export const IDLE_CHECKS: PrChecksState = {
  snapshot: null,
  fetchedAt: null,
  reruns: {},
  cancels: {},
  awaitingHead: null,
  reviewThreads: IDLE_REVIEW_THREADS,
};

export const IDLE_PR_ENTRY: WorktreePrEntry = {
  ...IDLE_CHECKS,
  link: undefined,
  github: null,
  read: { status: "idle" },
  linking: false,
  error: null,
  openPrs: {},
  newer: null,
};

export type WorktreePrAssociation =
  | {
      status: "linked";
      branch: string;
      repo: string;
      pr: LinkedPr;
      readOnly: boolean;
    }
  | { status: "none"; branch: string; repo: string; createPrUrl: string }
  | {
      status: "ambiguous";
      branch: string;
      repo: string;
      candidates: GithubPullRequest[];
    }
  | { status: "gh_missing" }
  | { status: "auth_expired"; reason: string }
  | { status: "unavailable"; error: GithubFailure }
  | { status: "not_applicable"; branch: string | null; reason: string };

export function linkedPullRequest(association: WorktreePrAssociation | null): LinkedPr | null {
  return association?.status === "linked" ? association.pr : null;
}

export function needsUserFix(failure: GithubFailure): boolean {
  return failure.kind === "gh_missing" || failure.kind === "auth_expired";
}

export const isPendingStatus = (status: string) => status === "running" || status === "queued";

export function branchCandidates(
  entry: WorktreePrEntry
): { repo: string; open: RepoOpenPrs } | null | undefined {
  const github = entry.github;
  if (github?.status !== "github") return undefined;
  for (const repo of github.searchRepos) {
    const open = entry.openPrs[repo];
    if (!open) return undefined;
    if (open.prs.length > 0 || !open.complete) return { repo, open };
  }
  return null;
}

export function isOwnHead(github: WorktreeGithub, pr: GithubPullRequest) {
  return (
    github.status === "github" &&
    pr.headRef === github.headRef &&
    pr.headRepo !== null &&
    pr.headRepo.toLowerCase() === github.headRepo.toLowerCase()
  );
}

export function onlyOwnPr(entry: WorktreePrEntry): GithubPullRequest | null {
  const found = branchCandidates(entry);
  const { github } = entry;
  if (!found || !github) return null;
  const { prs, complete } = found.open;
  if (!complete || prs.length !== 1) return null;
  return prs.find((candidate) => isOwnHead(github, candidate)) ?? null;
}

function failureView(failure: GithubFailure): WorktreePrAssociation {
  if (failure.kind === "gh_missing") return { status: "gh_missing" };
  if (failure.kind === "auth_expired") return { status: "auth_expired", reason: failure.message };
  return { status: "unavailable", error: failure };
}

export function associationView(entry: WorktreePrEntry): WorktreePrAssociation | null {
  const { github, link, read } = entry;
  if (link?.pr)
    return {
      status: "linked",
      branch: link.branch,
      repo: `${link.pr.owner}/${link.pr.repo}`,
      pr: link.pr,
      readOnly: github?.status === "not_applicable",
    };
  const unavailable = () => (read.status === "failed" ? failureView(read.failure) : null);
  if (!github) return unavailable();
  if (github.status === "not_applicable")
    return {
      status: "not_applicable",
      branch: github.branch,
      reason: github.reason,
    };
  const { branch, baseRepo, createPrUrl } = github;
  const none: WorktreePrAssociation = {
    status: "none",
    branch,
    repo: baseRepo,
    createPrUrl,
  };
  if (link) return none;
  const found = branchCandidates(entry);
  if (found)
    return {
      status: "ambiguous",
      branch,
      repo: found.repo,
      candidates: found.open.prs,
    };
  if (found === null) return none;
  return unavailable();
}

export {
  GithubCommandError,
  githubFailureOf,
  settleGithubCommand,
  type GithubOutcome,
} from "./githubCommand";
