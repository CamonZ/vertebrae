import { useEffect, useState } from "react";
import { type MutationState, useMutation, useMutationState, useQuery } from "@tanstack/react-query";
import { commands, type GithubPullRequest } from "../bindings";
import { checksFreshness, countChecks, viewChecks } from "../components/ChatWindow/workspace/prChecksView";
import { github, githubFailureOf } from "../query/githubCommand";
import { remoteFilter, checkKey, branchLink, setLink, useBranchPr } from "../query/githubPrQueries";
import { githubReviewThreadsQuery, useReview } from "../query/githubReview";
import { queryClient } from "../query/queryClient";
import { queryKeys } from "../query/queryKeys";
import {
  associationView,
  openThreadCount,
  WRITE_PENDING_MAX_MS,
  type WorktreePrEntry,
  type PrWriteState,
} from "../query/githubPrView";
import { sameLink } from "../query/prLinks";

const keys = queryKeys.github;

function useCheckWrites(path: string, branch: string, entry: WorktreePrEntry) {
  const pr = entry.link?.pr;
  const repo = pr ? pr.owner + "/" + pr.repo : "";
  const number = pr?.number ?? 0;
  const mutationKey = checkKey(path, branch, entry.link);
  const write = useMutation(
    {
      mutationKey,
      gcTime: WRITE_PENDING_MAX_MS,
      mutationFn: ({ cancel, id }: { cancel: boolean; id: string }) =>
        github(() =>
          cancel
            ? commands.cancelGithubPrCheck(path, branch, repo, number, id)
            : commands.rerunGithubPrCheck(path, branch, repo, number, id)
        ),
      onSettled: () => {
        void queryClient.invalidateQueries(remoteFilter(entry));
      },
    },
    queryClient
  );
  const states = useMutationState({ filters: { mutationKey } }, queryClient);

  const send = async (id: string, cancel: boolean) => {
    if (!write.isPending) await write.mutateAsync({ id, cancel }).catch(() => undefined);
  };
  return {
    projected: projectWrites(entry, states),
    rerun: (id: string) => send(id, false),
    cancel: (id: string) => send(id, true),
  };
}

function isWrite(value: unknown): value is { id: string; cancel: unknown } {
  return (
    !!value && typeof value === "object" && "id" in value && typeof value.id === "string" && "cancel" in value
  );
}

function writeState(status: string, error: unknown, at: number): PrWriteState {
  if (status === "pending") return { status: "requesting" };
  if (error) return { status: "failed", message: githubFailureOf(error).message };
  return { status: "requested", at };
}

function projectWrites(entry: WorktreePrEntry, states: MutationState[]) {
  const reruns: Record<string, PrWriteState> = {};
  const cancels: Record<string, PrWriteState> = {};
  const checks = new Map(entry.snapshot?.checks.map((check) => [check.id, check]));
  for (const { variables, status, error, submittedAt } of states) {
    if (!isWrite(variables)) continue;
    const check = checks.get(variables.id);
    const key = variables.cancel ? check?.actionsRun : check?.id;
    if (!key || Date.now() - submittedAt >= WRITE_PENDING_MAX_MS) continue;
    const target = variables.cancel ? cancels : reruns;
    target[key] = writeState(status, error, submittedAt);
  }
  return { reruns, cancels };
}

type PublishedHead = { sha: string | null; changed: boolean };

function usePublishedHead(path: string, branch: string, entry: WorktreePrEntry) {
  const key = keys.head(path, branch);
  return useQuery(
    {
      queryKey: key,
      enabled: !!path && !!branch,
      refetchInterval: 10_000,
      select: (head: PublishedHead) => (head.changed ? head.sha : null),
      queryFn: async ({ signal }) => {
        const previous = queryClient.getQueryData<PublishedHead>(key);
        if (previous !== undefined)
          await queryClient.invalidateQueries({ queryKey: keys.worktree(path, branch) });
        const next = await github(() => commands.getWorktreePublishedHead(path, branch));
        signal.throwIfAborted();
        const changed = previous !== undefined && next !== previous.sha;
        if (changed && next) void queryClient.invalidateQueries(remoteFilter(entry));
        return { sha: next, changed: changed || previous?.changed === true };
      },
    },
    queryClient
  );
}

function useActions(path: string, branch: string, entry: WorktreePrEntry) {
  const [dismissed, dismiss] = useState<number>();
  const pr = entry.link?.pr;
  const mutation = useMutation(
    {
      mutationFn: async (value: GithubPullRequest | null | { id: number; repo: string | null }) => {
        const next =
          value && "id" in value
            ? await github(() => commands.getGithubPr(path, branch, value.repo, value.id))
            : value;
        if (!sameLink(entry.link, branchLink(path, branch))) return false;
        setLink(path, branch, entry.github, next);
        return true;
      },
      onSuccess: (linked) => {
        if (linked) void queryClient.invalidateQueries(remoteFilter(entry));
      },
    },
    queryClient
  );
  const refresh = useMutation(
    {
      mutationFn: async () => {
        mutation.reset();
        await queryClient.invalidateQueries({ queryKey: keys.worktree(path, branch) });
        await queryClient.cancelQueries(remoteFilter(entry));
        const reads = [queryClient.invalidateQueries(remoteFilter(entry))];
        if (pr) {
          const options = githubReviewThreadsQuery(path, branch, pr, true);
          await queryClient.cancelQueries(options);
          reads.push(queryClient.fetchQuery(options).then(() => undefined));
        }
        await Promise.all(reads);
        return true;
      },
    },
    queryClient
  );
  const busy = mutation.isPending || refresh.isPending;
  const projected: Partial<WorktreePrEntry> = {
    linking: mutation.isPending,
    error: mutation.error ? githubFailureOf(mutation.error) : null,
    newer: entry.newer?.number === dismissed ? null : entry.newer,
    read: refresh.isPending ? { status: "refreshing" } : entry.read,
  };
  const apply = (value: Parameters<typeof mutation.mutateAsync>[0]) =>
    busy ? Promise.resolve(false) : mutation.mutateAsync(value).catch(() => false);
  return {
    projected,
    busy,
    refresh: () => refresh.mutateAsync().catch(() => false),
    linkPr: (id: number, repo: string | null) => apply({ id, repo }),
    unlinkPr: () => apply(null),
    acceptNewer: () => apply(entry.newer),
    dismissNewer: () => {
      dismiss(entry.newer?.number);
    },
    listOpenPrs: () => github(() => commands.listGithubOpenPrs(path, branch, null)),
  };
}

export function useWorktreePr(worktreePath?: string | null, ref?: string | null) {
  const path = worktreePath ?? "";
  const branch = ref ?? "";
  const base = useBranchPr(path, branch);
  const head = usePublishedHead(path, branch, base).data;
  const reviewThreads = useReview(
    path,
    branch,
    base.link?.pr ?? null,
    base.fetchedAt,
    base.snapshot?.headSha
  );
  const { projected, ...actions } = useActions(path, branch, base);
  const { projected: checksState, ...writes } = useCheckWrites(path, branch, base);
  const entry: WorktreePrEntry = {
    ...base,
    ...projected,
    ...checksState,
    reviewThreads,
    awaitingHead: head && base.snapshot && head !== base.snapshot.headSha ? head : base.awaitingHead,
  };
  const checks = viewChecks(entry);

  return {
    entry,
    association: associationView(entry),
    checks,
    counts: countChecks(checks),
    reviewThreads: entry.reviewThreads,
    openThreads: openThreadCount(entry.reviewThreads),
    ...actions,
    ...writes,
  };
}

export function useNow(intervalMs: number | null): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    setNow(Date.now());
    if (intervalMs === null) return;
    const timer = setInterval(() => {
      setNow(Date.now());
    }, intervalMs);
    return () => {
      clearInterval(timer);
    };
  }, [intervalMs]);
  return now;
}

export type WorktreePr = ReturnType<typeof useWorktreePr>;

/**
 * Freshness on a clock that ticks fast only while a countdown is shown, and
 * not at all while nothing on screen is relative to now.
 */
export function useChecksFreshness(entry: WorktreePrEntry) {
  const counting = entry.read.status === "failed" && entry.read.retryAt !== null;
  const now = useNow(counting ? 1_000 : entry.fetchedAt === null ? null : 15_000);
  return { now, freshness: checksFreshness(entry, now) };
}
