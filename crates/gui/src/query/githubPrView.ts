import type {
  GithubFailure,
  GithubPrChecks,
  GithubPrReviewThreads,
  GithubPullRequest,
  WorktreeGithub,
} from "../bindings";
import type { BranchLink } from "./prLinks";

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
  openPrs: Readonly<Partial<Record<string, RepoOpenPrs>>>;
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
  openPrs: {},
};

export function needsUserFix(failure: GithubFailure): boolean {
  return failure.kind === "gh_missing" || failure.kind === "auth_expired";
}

export const isPendingStatus = (status: string) => status === "running" || status === "queued";

function branchCandidates(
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

export {
  GithubCommandError,
  githubFailureOf,
  settleGithubCommand,
  type GithubOutcome,
} from "./githubCommand";
