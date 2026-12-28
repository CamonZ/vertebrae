import { useEffect, useMemo, useRef } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { commands, type BranchStanding, type GithubPullRequest, type PrBranch, type ReviewRecord } from "../../bindings";
import { standingToShow, useBranchPrs, useStandings, type FoundPr } from "../../hooks/useBranchRemotes";
import { useCheckWrites } from "../../hooks/useWorktreePr";
import { queryClient as githubClient, queryKeys, unwrapCommand } from "../../query";
import { checkKey, githubPrRemoteQuery, readStatus, recentlyWritten } from "../../query/githubPrQueries";
import { IDLE_PR_ENTRY, type WorktreePrEntry } from "../../query/githubPrView";
import { useReview as useThreads } from "../../query/githubReview";
import { linkedPrFrom, type LinkedPr } from "../../query/prLinks";
import { LOCAL_REVIEWS } from "../../query/reviewQueries";
import { useSelectedProjectScope } from "../../stores/projectSelection";

/** The remote is asked again this often while the review is open. */
const ASK_INTERVAL_MS = 5 * 60_000;
/** How soon GitHub is asked again for a push it does not show yet. */
const PUSH_INTERVAL_MS = 30_000;

export type ReviewRemote = ReturnType<typeof useReviewRemote>;

const linkTo = (pr: LinkedPr, worktreePath: string, branch: string) => ({ worktreePath, branch, pr, changedAt: null });

const isLive = ({ state }: LinkedPr) => state === "open" || state === "draft";

/** A pull request the lookup found, read with its checks. */
function useFoundPr(found: FoundPr | null, root: string, branch: string) {
  const pr = useMemo(() => (found ? linkedPrFrom(found.host, found.pr) : null), [found]);
  const options = githubPrRemoteQuery(
    pr
      ? { host: pr.host, repo: `${pr.owner}/${pr.repo}`, branches: [], numbers: [pr.number] }
      : { host: "", repo: "", branches: [], numbers: [] },
    pr !== null && isLive(pr),
    recentlyWritten(checkKey(root, branch, pr ? linkTo(pr, root, branch) : undefined))
  );
  const read = useQuery({ ...options, networkMode: "always", enabled: pr !== null }, githubClient);

  return {
    pr,
    read,
    pull: pr ? read.data?.pull : undefined,
    refresh: () => { void githubClient.invalidateQueries({ queryKey: options.queryKey }); },
  };
}

/** Either the lookup or the checks may be the last to have heard that it was merged. */
function useLatest(pr: LinkedPr | null, foundAt: number, pull: { pr: GithubPullRequest } | undefined, pulledAt: number) {
  const latest = pulledAt >= foundAt ? pull : undefined;
  return useMemo(() => (pr && latest ? linkedPrFrom(pr.host, latest.pr) : pr), [pr, latest]);
}

/** The pull request as last read, by the lookup or with its checks. */
function usePullRequest(found: FoundPr | null, foundAt: number, root: string, branch: string) {
  const { pr, read, pull, refresh } = useFoundPr(found, root, branch);
  const linked = useLatest(pr, foundAt, pull, read.dataUpdatedAt);

  return {
    linked,
    live: linked !== null && isLive(linked),
    head: pull?.checks.headSha ?? found?.head ?? null,
    snapshot: pull?.checks ?? null,
    fetchedAt: pull ? read.dataUpdatedAt : null,
    read: pr ? readStatus(null, [read]) : IDLE_PR_ENTRY.read,
    refresh,
  };
}

/**
 * Asks GitHub again once the branch is pushed, here or in a terminal, and
 * goes on until its pull request has the pushed commit.
 */
function useFollowPushes(standing: BranchStanding | undefined, head: string | null, live: boolean, refresh: () => void) {
  const latest = useRef(refresh);
  useEffect(() => { latest.current = refresh; });
  const pushed = standing?.pushed;
  const before = useRef(pushed);

  useEffect(() => {
    const moved = before.current !== undefined && pushed !== undefined && before.current !== pushed;
    before.current = pushed;
    if (moved) latest.current();
  }, [pushed]);

  const awaited = live && head !== null && !!pushed && pushed === standing.local && pushed !== head;
  useEffect(() => {
    if (!awaited) return;
    const timer = setInterval(() => { latest.current(); }, PUSH_INTERVAL_MS);
    return () => { clearInterval(timer); };
  }, [awaited]);
}

/**
 * Keeps what is known of the remote's branch fresh. With a pull request
 * GitHub says where it is, and Git is only asked for a commit missing here.
 */
function useAskRemote(review: ReviewRecord, prHead: string | null, standing: BranchStanding | undefined, ready: boolean) {
  const scope = useSelectedProjectScope();
  const client = useQueryClient();
  const missing = standing?.sync.state === "not_fetched";
  const enabled = ready && !!standing && (prHead === null ? standing.remote !== null : missing);
  const asked = useQuery({
    ...LOCAL_REVIEWS,
    queryKey: queryKeys.reviewBranches.asked(scope, review.id, prHead),
    queryFn: async () => {
      const now = await unwrapCommand(commands.fetchReviewBranch(review.id, prHead));
      // A comparison begun before this one's answer would take it back.
      const queryKey = queryKeys.reviews.standing(scope, [{ name: review.branch, pr_head: prHead }]);
      await client.cancelQueries({ queryKey });
      client.setQueryData(queryKey, { [review.branch]: now });
      return now;
    },
    enabled,
    retry: false,
    staleTime: ASK_INTERVAL_MS,
    refetchInterval: prHead === null ? ASK_INTERVAL_MS : false,
  });

  return {
    asking: enabled && asked.isFetching,
    error: enabled && !asked.isFetching ? asked.error : null,
  };
}

/** Moves the branch forward, or says why Git would not. */
function useUpdate(review: ReviewRecord, prHead: string | null) {
  const scope = useSelectedProjectScope();
  const client = useQueryClient();

  return useMutation({
    ...LOCAL_REVIEWS,
    mutationFn: () => unwrapCommand(commands.updateReviewBranch(review.id, prHead)),
    onSettled: () => client.invalidateQueries({ queryKey: queryKeys.reviews.all(scope) }),
  });
}

/**
 * A review's branch outside this machine: its pull request with the checks
 * and comments, and what the two sides do not share. Found by the branch
 * alone, so no chat is needed.
 */
export function useReviewRemote(review: ReviewRecord) {
  const { branch } = review;
  const asked: PrBranch = { name: branch, remote: null, pr: review.pr };
  const lookup = useBranchPrs([asked]);
  const answer = lookup.prOf(asked);
  const root = lookup.data?.root ?? "";
  const pr = usePullRequest(answer?.status === "found" ? answer : null, lookup.readAt ?? 0, root, branch);
  const { linked, head } = pr;

  const standings = useStandings([{ name: branch, pr_head: head }]);
  const known = standings.standingOf(branch);
  const standing = lookup.isPending ? undefined : standingToShow(linked, known);
  const refresh = () => {
    pr.refresh();
    void lookup.refetch();
  };
  useFollowPushes(known, head, pr.live, refresh);
  const remote = useAskRemote(review, head, known, !lookup.isPending);
  const update = useUpdate(review, head);

  const threads = useThreads(root, branch, linked, pr.fetchedAt, pr.snapshot?.headSha);
  const entry: WorktreePrEntry = {
    ...IDLE_PR_ENTRY,
    link: linked ? linkTo(linked, root, branch) : undefined,
    snapshot: pr.snapshot,
    fetchedAt: pr.fetchedAt,
    read: pr.read,
    reviewThreads: threads,
  };
  const { projected, rerun, cancel } = useCheckWrites(root, branch, entry, pr.refresh);

  return {
    root,
    lookup: { answer, error: lookup.error, failure: lookup.failure, readAt: lookup.readAt },
    pr: linked,
    head,
    entry: { ...entry, ...projected },
    rerun,
    cancel,
    refresh,
    standing,
    /** Known also when `standing` is left out, as for a merged pull request. Undefined until it has been read. */
    branchMissing: known && known.sync.state === "no_branch",
    standingError: standings.error,
    remote,
    update,
  };
}
