import type { AssociationWorktree, LocalChatReviewContext } from "../../bindings";

/** Where a new chat works, and the review it is opened over, if one is. */
export type ChatPlace = AssociationWorktree & { review?: LocalChatReviewContext };

export const isReviewContext = (value: unknown): value is LocalChatReviewContext =>
  typeof value === "object" &&
  value !== null &&
  ["id", "branch", "base"].every(
    (key) => typeof (value as Record<string, unknown>)[key] === "string"
  );

/** The place a chat opened over a review keeps; null for any other chat. */
export function reviewPlaceOf(association: unknown): Required<ChatPlace> | null {
  if (typeof association !== "object" || association === null) return null;
  const { review, worktreePath } = association as Record<string, unknown>;

  return isReviewContext(review) && typeof worktreePath === "string"
    ? { path: worktreePath, branch: review.branch, review }
    : null;
}
