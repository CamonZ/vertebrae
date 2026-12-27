import { useMemo } from "react";
import {
  useMutation,
  useMutationState,
  useQueryClient,
} from "@tanstack/react-query";
import { commands, type BranchReviewDetail } from "../../bindings";
import {
  markedSteps,
  type ReviewedSteps,
} from "../../components/ChatWindow/workspace/hunkWalk/reviewedSteps";
import type { WalkStep } from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import { queryKeys, unwrapCommand } from "../../query";
import { LOCAL_REVIEWS } from "../../query/reviewQueries";
import { useSelectedProjectScope } from "../../stores/projectSelection";

interface Mark {
  fingerprint: string;
  reviewed: boolean;
}

/** `marks` with each of `changes` made, in order. */
export function withMarks(
  marks: readonly string[],
  changes: readonly Mark[]
): string[] {
  const marked = new Set(marks);
  for (const { fingerprint, reviewed } of changes) {
    if (reviewed) marked.add(fingerprint);
    else marked.delete(fingerprint);
  }
  return [...marked];
}

/**
 * The review's marks, kept by the daemon. A mark shows at once and is
 * saved behind it, one at a time in the order they were made; one that
 * fails goes back and says why.
 */
export function useReviewMarks(
  { review, reviewed: saved }: BranchReviewDetail,
  steps: readonly WalkStep[]
): ReviewedSteps & { error: Error | null } {
  const client = useQueryClient();
  const scope = useSelectedProjectScope();
  const queryKey = queryKeys.reviews.detail(scope, review.id);
  const mutationKey = ["reviewMark", review.id];

  const mark = useMutation({
    mutationKey,
    scope: { id: mutationKey.join(":") },
    ...LOCAL_REVIEWS,
    mutationFn: ({ fingerprint, reviewed }: Mark) =>
      unwrapCommand(
        commands.setChunkReviewed(review.id, fingerprint, reviewed)
      ),
    onSuccess: async (_, change) => {
      // A read begun before this mark was saved would take it back.
      await client.cancelQueries({ queryKey });
      client.setQueryData<BranchReviewDetail>(
        queryKey,
        (detail) =>
          detail && {
            ...detail,
            reviewed: withMarks(detail.reviewed, [change]),
          }
      );
      void client.invalidateQueries({ queryKey });
    },
  });
  const saving = useMutationState({
    filters: { mutationKey, status: "pending" },
    select: ({ state }) => state.variables as Mark,
  });
  const reviewed = useMemo(
    () => markedSteps(new Set(withMarks(saved, saving)), steps),
    [saved, saving, steps]
  );

  return {
    reviewed,
    setReviewed: ({ fingerprint }, on) => {
      mark.mutate({ fingerprint, reviewed: on });
    },
    error: mark.error,
  };
}
