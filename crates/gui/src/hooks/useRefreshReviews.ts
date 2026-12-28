import { useCallback } from "react";
import { useMutation, useMutationState } from "@tanstack/react-query";
import type { ProjectScope } from "../bindings";
import { queryClient, queryKeys } from "../query";
import { LOCAL_REVIEWS } from "../query/reviewQueries";
import { useSelectedProjectScope } from "../stores/projectSelection";
import { fetchBranches } from "./useReviews";

/**
 * Reads what is on screen again. Resolves with each query's answer or first
 * failure: what a query then retries by itself is not waited for. What another
 * page read is read again when that page is next shown.
 */
async function readAgain(queryKey: readonly unknown[]) {
  const cache = queryClient.getQueryCache();
  void queryClient.invalidateQueries({ queryKey, type: "inactive", refetchType: "none" });
  await Promise.all(
    cache.findAll({ queryKey, type: "active" }).map(async (query) => {
      const read = async (cancelRefetch: boolean) => {
        let stop = () => {};
        const failure = new Promise<void>((resolve) => {
          stop = cache.subscribe((event) => {
            if (event.query === query && event.type === "updated" && event.action.type === "failed") resolve();
          });
        });
        const answer = queryClient.refetchQueries({ queryKey: query.queryKey, exact: true }, { cancelRefetch });
        await Promise.race([answer, failure]);
        stop();
      };
      // One already under way may have been answered before the change this is asked for.
      if (query.state.fetchStatus === "fetching" && query.state.fetchFailureCount === 0) await read(false);
      await read(true);
    })
  );
}

async function readGithub(scope: ProjectScope | null) {
  await readAgain(queryKeys.github.branchPrs(scope));
  await Promise.all([readAgain(queryKeys.github.listsChecks), readAgain(queryKeys.github.remotes)]);
}

/** The remote answers again, so what could not be asked of it is asked anew. */
const askAgain = (scope: ProjectScope | null) =>
  queryClient.refetchQueries({
    queryKey: queryKeys.reviewBranches.asks(scope),
    type: "active",
    predicate: ({ state }) => state.status === "error",
  });

async function readOutside(scope: ProjectScope | null) {
  const [, fetched] = await Promise.allSettled([readGithub(scope), fetchBranches(scope)]);
  if (fetched.status === "fulfilled") await askAgain(scope);
  await queryClient.refetchQueries({ queryKey: queryKeys.reviews.standings(scope), type: "active" });
  if (fetched.status === "rejected") throw fetched.reason;
}

/**
 * Reads GitHub now and fetches the remote, for the reviews on screen. One
 * runs at a time per project, wherever it was started. What GitHub could not
 * say is with the pull requests (`useBranchPrs`).
 */
export function useRefreshReviews() {
  const scope = useSelectedProjectScope();
  const mutationKey = queryKeys.reviewBranches.refresh(scope);
  const { mutate } = useMutation({ ...LOCAL_REVIEWS, mutationKey, mutationFn: () => readOutside(scope) }, queryClient);
  const runs = useMutationState({ filters: { mutationKey }, select: ({ state }) => state }, queryClient);
  const last = runs.filter(({ status }) => status !== "pending").at(-1);

  const refresh = useCallback(() => {
    if (queryClient.isMutating({ mutationKey: queryKeys.reviewBranches.refresh(scope) }) === 0) mutate();
  }, [scope, mutate]);

  return {
    refresh,
    isRefreshing: runs.some(({ status }) => status === "pending"),
    /** Why the remote could not be fetched the last time. */
    fetchError: last?.error ?? null,
  };
}
