import type { GithubReviewThread } from "../../../../bindings";
import type { ChatMessage } from "../../../../stores/chatStore";
import type { PendingGithubThreadComment } from "../../assistantTextComments";
import type { SelectionThread } from "../../selectionDiscussions";
import { authorOf } from "./model";

/** The GitHub thread a private discussion's first turn carries. */
export interface GithubDiscussionContext {
  resolved: boolean;
  outdated: boolean;
  comments: { author: string; body: string; createdAt: string | null }[];
  /** GitHub returned only the first comments of a longer thread. */
  commentsTruncated: boolean;
}

export function githubDiscussionContext(
  thread: GithubReviewThread
): GithubDiscussionContext {
  return {
    resolved: thread.resolved,
    outdated: thread.anchor.outdated,
    comments: thread.comments.map((comment) => ({
      author: authorOf(comment),
      body: comment.body,
      createdAt: comment.createdAt,
    })),
    commentsTruncated: thread.commentsTruncated,
  };
}

/** The question and reply text of a discussion's transcript, in order. */
export function discussionTurns(
  messages: readonly ChatMessage[]
): PendingGithubThreadComment["turns"] {
  return messages.flatMap((message) =>
    (message.kind === "user" || message.kind === "assistant") &&
    !(message.kind === "assistant" && message.parentToolUseId) &&
    message.text.trim()
      ? [{ role: message.kind, text: message.text }]
      : []
  );
}

/** Where a GitHub thread's attachment points: its lines and their code. */
export type GithubThreadPlace = Pick<
  PendingGithubThreadComment,
  "path" | "side" | "startLine" | "endLine" | "code"
>;

/** A discussion's place: the lines it captured. */
export function discussionPlace({
  anchor,
}: SelectionThread): GithubThreadPlace {
  return {
    path: anchor.path,
    side: anchor.side,
    startLine: anchor.startLine,
    endLine: anchor.endLine,
    code: anchor.code,
  };
}

/**
 * Send to main chat for a discussion that reads a GitHub thread: the thread
 * as GitHub has it and the discussion so far. An unsent question stays
 * the discussion's draft; the note is written in the main composer.
 */
export function githubThreadAttachment(
  githubThreadId: string,
  /** As the PR's review state has it; undefined once it no longer does. */
  thread: GithubReviewThread | undefined,
  place: GithubThreadPlace,
  discussion: { id: string; messages: readonly ChatMessage[] },
  id: string
): PendingGithubThreadComment {
  return {
    kind: "github_thread",
    id,
    body: "",
    githubThreadId,
    discussionId: discussion.id,
    ...place,
    author: thread ? authorOf(thread.comments[0]) : null,
    comments: (thread?.comments ?? []).map((comment) => ({
      author: authorOf(comment),
      body: comment.body,
    })),
    turns: discussionTurns(discussion.messages),
  };
}
