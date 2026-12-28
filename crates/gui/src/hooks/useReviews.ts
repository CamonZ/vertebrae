import { useEffect } from "react";
import { useMutation, useMutationState, useQuery } from "@tanstack/react-query";
import { commands, events, type ProjectScope, type ReviewBranch } from "../bindings";
import { queryClient, queryKeys, unwrapCommand } from "../query";
import {
  getSelectedProjectScope,
  listenUntilDisposed,
  requireProjectScope,
  useSelectedProjectScope,
} from "../stores/projectSelection";
import { inTurn } from "../utils/inTurn";
import { reviewStoryModel } from "../utils/reviewStoryModel";

/** Files change unannounced, so a visit measures again; filtering the rows does not. */
const SIZE_STALE_TIME_MS = 10_000;

/** The project's reviews, most recently updated first. */
export function useReviews() {
  const scope = useSelectedProjectScope();

  return useQuery({
    queryKey: queryKeys.reviews.list(scope),
    queryFn: () => unwrapCommand(commands.listReviews(requireProjectScope(scope).project_id)),
    enabled: scope !== null,
    refetchOnMount: "always",
  });
}

export function useReview(reviewId: string) {
  const scope = useSelectedProjectScope();

  return useQuery({
    queryKey: queryKeys.reviews.detail(scope, reviewId),
    queryFn: () => unwrapCommand(commands.getReview(reviewId)),
    enabled: scope !== null,
    refetchOnMount: "always",
  });
}

export function useReviewChangeListener() {
  useEffect(
    () =>
      listenUntilDisposed(events.branchReviewChanged, ({ payload }) => {
        const selected = getSelectedProjectScope();
        if (!selected) return;

        void queryClient.invalidateQueries({
          queryKey: queryKeys.reviews.all({ ...selected, project_id: payload.projectId }),
        });
      }),
    []
  );
}

/** Nothing announces a new branch, so the list is read again on every visit. */
export function useReviewBranches() {
  const scope = useSelectedProjectScope();

  return useQuery({
    queryKey: queryKeys.reviewBranches.list(scope),
    queryFn: () => unwrapCommand(commands.listReviewBranches(requireProjectScope(scope).project_id)),
    enabled: scope !== null,
    refetchOnMount: "always",
  });
}

export function useBranchSize({ name, remote }: ReviewBranch, enabled: boolean) {
  const scope = useSelectedProjectScope();

  return useQuery({
    queryKey: queryKeys.reviewBranches.size(scope, name, remote),
    queryFn: ({ signal }) =>
      inTurn(signal, () =>
        unwrapCommand(commands.measureReviewBranch(requireProjectScope(scope).project_id, name, remote))
      ),
    enabled: enabled && scope !== null,
    staleTime: SIZE_STALE_TIME_MS,
  });
}

/** Fetch every remote. No local branch and no file changes. */
export async function fetchBranches(scope: ProjectScope | null) {
  const branches = await unwrapCommand(commands.fetchReviewBranches(requireProjectScope(scope).project_id));
  queryClient.setQueryData(queryKeys.reviewBranches.list(scope), branches);
  void queryClient.invalidateQueries({ queryKey: queryKeys.reviewBranches.sizes(scope) });
}

export function useFetchBranches() {
  const scope = useSelectedProjectScope();

  return useMutation({ mutationFn: () => fetchBranches(scope) });
}

/** Open a branch's review, making it, checking the branch out and starting its story if needed. */
export async function openBranchReview(projectId: string, { name, remote }: Pick<ReviewBranch, "name" | "remote">) {
  // Without a model the review still opens; its page offers the story and says what is missing.
  const model = await reviewStoryModel().catch(() => null);
  return unwrapCommand(commands.openReview(projectId, { branch: name, remote, story: model && { model } }));
}

export function useOpenReview() {
  const scope = useSelectedProjectScope();

  return useMutation({
    mutationKey: [...queryKeys.project(scope), "openReview"],
    mutationFn: async (branch: ReviewBranch) => openBranchReview(requireProjectScope(scope).project_id, branch),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: queryKeys.reviews.list(scope) }),
  });
}

/** The branch being checked out, also when that began on an earlier visit. */
export function useBranchBeingOpened(): ReviewBranch | undefined {
  const scope = useSelectedProjectScope();

  return useMutationState({
    filters: { mutationKey: [...queryKeys.project(scope), "openReview"], status: "pending" },
    select: ({ state }) => state.variables as ReviewBranch,
  }).at(-1);
}
