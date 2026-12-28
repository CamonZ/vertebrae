import { createContext } from "react";
import type {
  DiffCommentHome,
  PendingDiffComment,
} from "../../ChatWindow/assistantTextComments";
import type { Placement, WorktreeSnapshot } from "./diffComments";
import type { FilePatch, LineSpan } from "./diffLineMapper";

/** A request to bring one comment into view. */
export interface DiffReviewFocus {
  commentId: string;
  /** Distinguishes repeated requests for the same comment. */
  nonce: number;
}

export interface NewDiffComment {
  home: DiffCommentHome;
  file: FilePatch;
  span: LineSpan;
  body: string;
}

/**
 * Pending comments on code, for the diffs of a chat's tool calls. A branch
 * review has none, but gives the code it shows.
 */
export interface DiffReviewValue {
  comments: readonly PendingDiffComment[];
  /** Where each comment is drawn. */
  placements: readonly Placement[];
  /** The review's diff; null in a chat. */
  worktree: WorktreeSnapshot | null;
  focus: DiffReviewFocus | null;
  /** The comment whose composer chip is hovered or pinned. */
  activeCommentId?: string | null;
  addComment(comment: NewDiffComment): void;
  updateComment(id: string, body: string): void;
  removeComment(id: string): void;
}

export const DiffReviewContext = createContext<DiffReviewValue | null>(null);
