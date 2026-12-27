import { type QueryFilters, queryOptions, useQueries, useQuery } from "@tanstack/react-query";
import { useShallow } from "zustand/react/shallow";
import { useEffect } from "react";
import {
  commands,
  type GithubPrPollRequest,
  type GithubRemotePoll,
  type WorktreeGithub,
  type GithubPullRequest,
} from "../bindings";
import { useChatStore } from "../stores/chatStore";
import {
  chatBranchOf,
  chatPrLinkOf,
  newerLink,
  remoteKey,
  sameLink,
  linkedPrFrom,
  prHead,
  type BranchLink,
} from "./prLinks";
import { github, GithubCommandError, githubFailureOf } from "./githubCommand";
import {
  IDLE_PR_ENTRY,
  WRITE_PENDING_MAX_MS,
  isOwnHead,
  isPendingStatus,
  needsUserFix,
  onlyOwnPr,
  type WorktreePrEntry,
  type RepoOpenPrs,
} from "./githubPrView";
import { queryKeys } from "./queryKeys";
import { queryClient } from "./queryClient";

const keys = queryKeys.github;
const keyOf = ({ host, repo }: Pick<GithubRemotePoll, "host" | "repo">) => remoteKey(host, repo);
const active = 30_000;
const idle = 300_000;

export function mergeRequests(requests: GithubPrPollRequest[]) {
  const groups = new Map<string, GithubPrPollRequest>();
  for (const request of requests) {
    const key = keyOf(request);
    const prev = groups.get(key);
    groups.set(key, {
      ...request,
      branches: [...new Set([...(prev?.branches ?? []), ...request.branches])].sort(),
      numbers: [...new Set([...(prev?.numbers ?? []), ...request.numbers])].sort((a, b) => a - b),
    });
  }
  return [...groups.values()];
}

function batchReads() {
  let requests: GithubPrPollRequest[] = [];
  let batch: ReturnType<typeof dispatch> | undefined;
  async function dispatch() {
    await Promise.resolve();
    const merged = mergeRequests(requests);
    requests = [];
    batch = undefined;
    return github(() => commands.pollGithubPrs(merged));
  }
  return (request: GithubPrPollRequest) => {
    requests.push(request);
    return (batch ??= dispatch());
  };
}

const poll = batchReads();

export const retryDelay = (attempt: number, error: unknown) => {
  const seconds = githubFailureOf(error).retryAfterSecs;
  return seconds === null ? Math.min(active * 2 ** attempt, idle) : Math.max(active, seconds * 1000);
};

function retryable(error: unknown) {
  return !error || !needsUserFix(githubFailureOf(error));
}

async function remoteRead(request: GithubPrPollRequest) {
  const batch = await poll(request);
  const remote = batch.remotes.find((r) => keyOf(r) === keyOf(request));
  if (!remote) throw new Error("Missing GitHub poll result");
  const pull = selectPull(remote, request);
  return { remote, pull, until: Date.now() + (batch.holdOffSecs ?? 0) * 1000 };
}

function selectPull(remote: GithubRemotePoll, request: GithubPrPollRequest) {
  const numbers = new Set(request.numbers);
  const pull = remote.pullRequests.find((p) => numbers.has(p.number))?.result;
  if (pull?.status === "failed" && pull.failure.kind !== "not_found")
    throw new GithubCommandError(pull.failure);
  if (!pull && remote.openPrs.status === "failed") throw new GithubCommandError(remote.openPrs.failure);
  return pull?.status === "read" ? pull : undefined;
}

export function githubPrRemoteQuery(request: GithubPrPollRequest, watching = true, pending = false) {
  return queryOptions({
    queryKey: keys.remote(keyOf(request), request.branches, request.numbers),
    queryFn: () => remoteRead(request),
    staleTime: active,
    meta: { watching, remote: keyOf(request) },
    retryOnMount: false,
    retry: (count, error) => watching && retryable(error) && count < 5,
    retryDelay,
    refetchOnWindowFocus: (q) =>
      watching && retryable(q.state.error) && Date.now() >= (q.state.data?.until ?? 0),
    refetchIntervalInBackground: false,
    refetchInterval: ({ state }) => {
      if (!watching || !retryable(state.error)) return false;
      const busy = pending || state.data?.pull?.checks.checks.some((c) => isPendingStatus(c.status));
      return Math.max(busy ? active : idle, (state.data?.until ?? 0) - Date.now());
    },
  });
}

function requestsFor(resolved: WorktreeGithub | null, link: BranchLink) {
  if (!resolved) return [];
  const pr = link?.pr;
  const requests: GithubPrPollRequest[] =
    resolved.status === "github" && (!link || pr)
      ? resolved.searchRepos.map((repo) => ({
          host: resolved.host,
          repo,
          branches: [resolved.headRef],
          numbers: [],
        }))
      : [];
  if (pr)
    requests.push({ host: pr.host, repo: pr.owner + "/" + pr.repo, branches: [], numbers: [pr.number] });
  return mergeRequests(requests);
}

export function remoteFilter(entry: WorktreePrEntry): QueryFilters {
  const remotes = new Set(requestsFor(entry.github, entry.link).map(keyOf));
  return {
    queryKey: keys.remotes,
    predicate: ({ meta }) => typeof meta?.remote === "string" && remotes.has(meta.remote),
  };
}

export function branchChats(path: string, branch: string, sessions = useChatStore.getState().sessions) {
  if (!path || !branch) return [];
  return Object.values(sessions).filter((session) => {
    const at = chatBranchOf(session);
    return at?.worktreePath === path && at.branch === branch;
  });
}

export function branchLink(path: string, branch: string, sessions = useChatStore.getState().sessions) {
  return branchChats(path, branch, sessions).reduce<BranchLink>(
    (link, s) => newerLink(link, chatPrLinkOf(s)),
    undefined
  );
}

function save(path: string, branch: string, link: BranchLink) {
  if (!link) return;
  for (const session of branchChats(path, branch))
    if (!sameLink(chatPrLinkOf(session), link)) useChatStore.getState().setSessionPrLink(session.id, link);
}

export function setLink(
  path: string,
  branch: string,
  repo: WorktreeGithub | null,
  pr: GithubPullRequest | null
) {
  if (repo?.status !== "github") return;
  save(path, branch, {
    worktreePath: path,
    branch,
    head: !pr || isOwnHead(repo, pr) ? prHead(repo) : null,
    pr: pr ? linkedPrFrom(repo.host, pr) : null,
    changedAt: new Date().toISOString(),
  });
}

export function worktreeGithubQuery(path: string, branch: string) {
  return queryOptions({
    queryKey: keys.worktree(path, branch),
    enabled: Boolean(path && branch),
    staleTime: Infinity,
    queryFn: () => github(() => commands.resolveWorktreeGithub(path, branch)),
  });
}

function useCheckout(path: string, branch: string) {
  const repo = useQuery(worktreeGithubQuery(path, branch), queryClient);
  useEffect(() => {
    const data = repo.data;
    if (!data?.branch) return;
    for (const session of branchChats(path, branch))
      useChatStore.getState().setSessionPrCheckout(session.id, path, data.branch, data);
  }, [repo.data, path, branch]);
  return repo;
}

export function checkKey(path: string, branch: string, link: BranchLink) {
  const pr = link?.pr;
  return keys.checks(path, branch, pr ? pr.owner + "/" + pr.repo : "", pr?.number ?? 0);
}

/** GitHub takes a moment to show what was asked of it. */
export const recentlyWritten = (mutationKey: ReturnType<typeof checkKey>) =>
  queryClient
    .getMutationCache()
    .findAll({ mutationKey })
    .some(({ state }) => state.status !== "error" && Date.now() - state.submittedAt < WRITE_PENDING_MAX_MS);

function useRemoteResults(path: string, branch: string) {
  const link = useChatStore(useShallow((state) => branchLink(path, branch, state.sessions)));
  const repo = useCheckout(path, branch);
  const resolved = repo.data ?? null;
  const pr = link?.pr;
  const requests = requestsFor(resolved, link);
  const live = pr?.state !== "merged" && pr?.state !== "closed";
  const mutationKey = checkKey(path, branch, link);
  const recent = recentlyWritten(mutationKey);
  const results = useQueries(
    { queries: requests.map((r) => githubPrRemoteQuery(r, live, recent)) },
    queryClient
  );
  return { link, resolved, repo, results };
}

function failedRead(error: unknown, attempt: number, local: boolean): WorktreePrEntry["read"] {
  const retryAt =
    error instanceof GithubCommandError && retryable(error) && !local
      ? error.failedAt + retryDelay(attempt - 1, error)
      : null;
  return { status: "failed", failure: githubFailureOf(error), attempt, retryAt };
}

/** What the reads failed with, if one did; `local` is a failure to read Git. */
export function readStatus(
  local: Error | null,
  results: readonly { failureReason: unknown; failureCount: number }[]
): WorktreePrEntry["read"] {
  if (local) return failedRead(local, 1, true);
  const failed = results.find((r) => r.failureReason);
  return failed?.failureReason
    ? failedRead(failed.failureReason, failed.failureCount, false)
    : IDLE_PR_ENTRY.read;
}

function projectResults({ link, resolved, repo, results }: ReturnType<typeof useRemoteResults>) {
  const current = results.find((r) => r.data?.pull);
  const pull = current?.data?.pull;

  const openPrs = branchListings(resolved, results);
  const entry: WorktreePrEntry = {
    ...IDLE_PR_ENTRY,
    github: resolved,
    link,
    openPrs,
    snapshot: pull?.checks ?? null,
    fetchedAt: current?.dataUpdatedAt ?? null,
  };
  entry.read = readStatus(repo.error, results);
  return { entry, fresh: pull?.pr };
}

function branchListings(
  resolved: WorktreeGithub | null,
  results: ReturnType<typeof useRemoteResults>["results"]
) {
  const openPrs: Record<string, RepoOpenPrs> = {};
  if (resolved?.status !== "github") return openPrs;
  for (const { data } of results) {
    const remote = data?.remote;
    if (remote?.openPrs.status !== "read") continue;
    const listed = remote.openPrs.branches.find((b) => b.branch === resolved.headRef);
    if (listed) openPrs[remote.repo] = listed;
  }
  return openPrs;
}

function newerCandidate(entry: WorktreePrEntry) {
  const only = onlyOwnPr(entry);
  return only && only.number !== entry.link?.pr?.number ? only : null;
}

export function useBranchPr(path: string, branch: string) {
  const { entry, fresh } = projectResults(useRemoteResults(path, branch));
  const { link, github: resolved } = entry;
  const pr = link?.pr;
  const candidate = newerCandidate(entry);

  useEffect(() => {
    if (!sameLink(link, branchLink(path, branch))) return;
    if (candidate && (!link || pr?.state === "closed")) setLink(path, branch, resolved, candidate);
    else save(path, branch, link && fresh && pr ? { ...link, pr: linkedPrFrom(pr.host, fresh) } : link);
  }, [path, branch, link, pr, resolved, candidate, fresh]);
  if (candidate && !link && resolved?.status === "github")
    entry.link = { pr: linkedPrFrom(resolved.host, candidate), worktreePath: path, branch, changedAt: null };
  if (pr?.state === "merged") entry.newer = candidate;
  return entry;
}
