import { useMutation, useQueryClient } from "@tanstack/react-query";
import { commands } from "../../bindings";
import { queryKeys, unwrapCommand } from "../../query";
import { LOCAL_REVIEWS } from "../../query/reviewQueries";
import { useSelectedProjectScope } from "../../stores/projectSelection";

type Change = { kind: "dismiss"; reason: string } | { kind: "reopen" };

/** Dismisses or reopens a finding; pending until the page shows it so. */
export function useFindingStatus(reviewId: string, findingId: string) {
  const client = useQueryClient();
  const scope = useSelectedProjectScope();

  return useMutation({
    ...LOCAL_REVIEWS,
    mutationFn: (change: Change) =>
      unwrapCommand(
        change.kind === "dismiss"
          ? commands.dismissReviewFinding(reviewId, findingId, change.reason)
          : commands.reopenReviewFinding(reviewId, findingId)
      ),
    // Also when it failed: another window may have closed it.
    onSettled: () =>
      client.invalidateQueries({
        queryKey: queryKeys.reviews.detail(scope, reviewId),
      }),
  });
}
