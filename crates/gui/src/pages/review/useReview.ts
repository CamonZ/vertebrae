import { useCallback, useEffect, useMemo, useState } from "react";
import {
  skipToken,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { commands, events, type ReviewRecord } from "../../bindings";
import { queryKeys, unwrapCommand } from "../../query";
import { LOCAL_REVIEWS, reviewDetailQueryOptions } from "../../query/reviewQueries";
import {
  listenUntilDisposed,
  useSelectedProjectScope,
} from "../../stores/projectSelection";
import { loadRevision } from "./revision";
import { toldStory } from "./story";
import type { Subject } from "./useReviewPlace";

/** Reads the review again when its branch moves, or the daemon comes back. */
function useReviewEvents(reviewId: string, refresh: () => void) {
  const [deleted, setDeleted] = useState(false);

  useEffect(() => {
    const stopReviews = listenUntilDisposed(
      events.branchReviewChanged,
      ({ payload }) => {
        if (payload.reviewId !== reviewId) return;
        if (payload.change === "deleted") setDeleted(true);
        else refresh();
      }
    );
    const stopConnection = listenUntilDisposed(
      events.daemonConnectionStateEvent,
      ({ payload }) => {
        if (payload.kind === "connected") refresh();
      }
    );
    return () => {
      stopReviews();
      stopConnection();
    };
  }, [reviewId, refresh]);

  return deleted;
}

/**
 * A review, and what its current revision changed, with the story and the
 * findings over it.
 * `subject` stays the last one read while the next loads, or fails to: the
 * page never goes blank as the branch moves.
 */
export function useReview(reviewId: string) {
  const scope = useSelectedProjectScope();
  const client = useQueryClient();
  const refresh = useCallback(() => {
    void client.invalidateQueries({
      queryKey: queryKeys.reviews.detail(scope, reviewId),
    });
  }, [client, scope, reviewId]);
  const deleted = useReviewEvents(reviewId, refresh);
  const detail = useQuery(reviewDetailQueryOptions(scope, reviewId));
  const revisionId = detail.data?.review.revision.id;
  const revision = useQuery({
    ...LOCAL_REVIEWS,
    queryKey: queryKeys.reviewChanges(revisionId ?? ""),
    queryFn: revisionId
      ? ({ signal }) => loadRevision(revisionId, signal)
      : skipToken,
    structuralSharing: false,
  });
  const { told, chunks, findings } = detail.data ?? {};
  const loaded = revision.data;
  // Apart from the findings: a story that stays keeps its identity.
  const story = useMemo(
    () => (loaded && told && chunks ? toldStory(told, chunks, loaded.steps) : null),
    [loaded, told, chunks]
  );
  const latest = useMemo(
    (): Subject | undefined =>
      loaded && findings && { revision: loaded, story, findings },
    [loaded, story, findings]
  );
  const [read, setRead] = useState<Subject>();
  if (latest && latest !== read) setRead(latest);

  return {
    detail: detail.data,
    subject: read,
    deleted,
    error: detail.error ?? revision.error,
    retry: () => {
      refresh();
      if (revision.isError) void revision.refetch();
    },
  };
}

/** Checks the review's branch out again, once its checkout is gone. */
export function useCheckOut(review: ReviewRecord) {
  const scope = useSelectedProjectScope();
  const client = useQueryClient();

  return useMutation({
    ...LOCAL_REVIEWS,
    mutationFn: async () => {
      const { worktree } = await unwrapCommand(
        commands.openReview(review.project_id, { branch: review.branch })
      );
      if (!worktree) throw new Error(`${review.branch} could not be checked out`);
    },
    onSettled: () =>
      client.invalidateQueries({
        queryKey: queryKeys.reviews.detail(scope, review.id),
      }),
  });
}
