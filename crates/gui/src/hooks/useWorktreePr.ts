import { useEffect, useState } from "react";
import { type MutationState, useMutation, useMutationState, useQuery } from "@tanstack/react-query";
import { commands } from "../bindings";
import { checksFreshness, countChecks, viewChecks } from "../components/ChatWindow/workspace/prChecksView";
import { github, githubFailureOf } from "../query/githubCommand";
import { remoteFilter, checkKey, useBranchPr } from "../query/githubPrQueries";
import { useReview } from "../query/githubReview";
import { queryClient } from "../query/queryClient";
import { queryKeys } from "../query/queryKeys";
import { openThreadCount, WRITE_PENDING_MAX_MS, type WorktreePrEntry, type PrWriteState } from "../query/githubPrView";

const keys = queryKeys.github;

const isWrite = (value: unknown): value is { id: string; cancel: unknown } =>
  !!value && typeof value === "object" && "id" in value && typeof value.id === "string" && "cancel" in value;

function writeState(status: string, error: unknown, at: number): PrWriteState {
  if (status === "pending") return { status: "requesting" };
  return error ? { status: "failed", message: githubFailureOf(error).message } : { status: "requested", at };
}

function projectWrites(entry: WorktreePrEntry, states: MutationState[]) {
  const reruns: Record<string, PrWriteState> = {};
  const cancels: Record<string, PrWriteState> = {};
  const checks = new Map(entry.snapshot?.checks.map((c) => [c.id, c]));
  for (const { variables, status, error, submittedAt } of states) {
    if (!isWrite(variables) || Date.now() - submittedAt >= WRITE_PENDING_MAX_MS) continue;
    const check = checks.get(variables.id);
    const key = variables.cancel ? check?.actionsRun : check?.id;
    if (key) (variables.cancel ? cancels : reruns)[key] = writeState(status, error, submittedAt);
  }
  return { reruns, cancels };
}

/** Re-runs and cancels a PR's checks; `refresh` reads them again after. */
export function useCheckWrites(
  path: string, branch: string, entry: WorktreePrEntry,
  refresh = () => { void queryClient.invalidateQueries(remoteFilter(entry)); }
) {
  const pr = entry.link?.pr;
  const repo = pr ? `${pr.owner}/${pr.repo}` : "";
  const number = pr?.number ?? 0;
  const mutationKey = checkKey(path, branch, entry.link);
  const write = useMutation({
    mutationKey, gcTime: WRITE_PENDING_MAX_MS,
    mutationFn: ({ cancel, id }: { cancel: boolean; id: string }) =>
      github(() => cancel ? commands.cancelGithubPrCheck(path, branch, repo, number, id) : commands.rerunGithubPrCheck(path, branch, repo, number, id)),
    onSettled: refresh,
  }, queryClient);
  const states = useMutationState({ filters: { mutationKey } }, queryClient);
  const send = async (id: string, cancel: boolean) => {
    if (!write.isPending) await write.mutateAsync({ id, cancel }).catch(() => undefined);
  };
  return { projected: projectWrites(entry, states), rerun: (id: string) => send(id, false), cancel: (id: string) => send(id, true) };
}

type PublishedHead = { sha: string | null; changed: boolean };

function usePublishedHead(path: string, branch: string, entry: WorktreePrEntry) {
  const key = keys.head(path, branch);
  return useQuery({
    queryKey: key, enabled: !!path && !!branch, refetchInterval: 10_000,
    select: (head: PublishedHead) => (head.changed ? head.sha : null),
    queryFn: async ({ signal }) => {
      const previous = queryClient.getQueryData<PublishedHead>(key);
      if (previous !== undefined) await queryClient.invalidateQueries({ queryKey: keys.worktree(path, branch) });
      const next = await github(() => commands.getWorktreePublishedHead(path, branch));
      signal.throwIfAborted();
      const changed = previous !== undefined && next !== previous.sha;
      if (changed && next) void queryClient.invalidateQueries(remoteFilter(entry));
      return { sha: next, changed: changed || previous?.changed === true };
    },
  }, queryClient);
}

/** The pushed commit that GitHub does not show yet. */
function awaitedHead({ snapshot, awaitingHead }: WorktreePrEntry, head: string | null | undefined) {
  return head && snapshot && head !== snapshot.headSha ? head : awaitingHead;
}

export function useWorktreePr(worktreePath?: string | null, ref?: string | null) {
  const path = worktreePath ?? "";
  const branch = ref ?? "";
  const base = useBranchPr(path, branch);
  const head = usePublishedHead(path, branch, base).data;
  const reviewThreads = useReview(path, branch, base.link?.pr ?? null, base.fetchedAt, base.snapshot?.headSha);
  const { projected } = useCheckWrites(path, branch, base);
  const entry: WorktreePrEntry = {
    ...base, ...projected, reviewThreads,
    awaitingHead: awaitedHead(base, head),
  };
  return {
    entry, linked: entry.link?.pr ?? null, counts: countChecks(viewChecks(entry)),
    reviewThreads: entry.reviewThreads, openThreads: openThreadCount(entry.reviewThreads),
  };
}

export function useNow(intervalMs: number | null): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    setNow(Date.now());
    if (intervalMs === null) return;
    const timer = setInterval(() => { setNow(Date.now()); }, intervalMs);
    return () => { clearInterval(timer); };
  }, [intervalMs]);
  return now;
}

export function useChecksFreshness(entry: WorktreePrEntry) {
  const counting = entry.read.status === "failed" && entry.read.retryAt !== null;
  const now = useNow(counting ? 1_000 : entry.fetchedAt === null ? null : 15_000);
  return { now, freshness: checksFreshness(entry, now) };
}
