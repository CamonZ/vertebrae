import { matchPath } from "react-router-dom";
import { queryClient } from "../query/queryClient";
import { reviewDetailQueryOptions } from "../query/reviewQueries";
import { NEW_REVIEW_PATH, reviewPath } from "../reviewRoutes";
import { getSelectedProjectScope } from "../stores/projectSelection";
import type { ChatPlace } from "./chatAssociation/review";

/** The review whose page is open, by id. */
export function openReviewId(): string | null {
  const { pathname } = window.location;
  if (pathname === NEW_REVIEW_PATH) return null;

  return matchPath(reviewPath(":id"), pathname)?.params.id ?? null;
}

/**
 * Where a chat opened over the review on screen works: the review's
 * checkout. Null with no review open, or none checked out: such a chat is
 * the project's own.
 */
export async function loadReviewPlace(): Promise<Required<ChatPlace> | null> {
  const id = openReviewId();
  if (!id) return null;

  const scope = getSelectedProjectScope();
  const detail = await queryClient
    .ensureQueryData(reviewDetailQueryOptions(scope, id))
    .catch(() => null);
  if (!detail?.worktree || detail.review.project_id !== scope?.project_id)
    return null;

  const { branch, merged, revision } = detail.review;
  // Compared with its base, a merged branch has no changes to talk about.
  const base = merged ? revision.capture.merge_base : detail.review.base;
  return { path: detail.worktree.path, branch, review: { id, branch, base } };
}
