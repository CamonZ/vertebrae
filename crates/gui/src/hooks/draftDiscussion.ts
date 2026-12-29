import type { ComponentProps } from "react";
import { supportsInlineDiscussion } from "../components/ChatWindow/reviewAnchors";
import type { DiscussionActions } from "../components/ChatWindow/selectionDiscussionState";
import type { CodeSelection } from "../components/ChatWindow/selectionDiscussions";
import type { DiffCommentThread } from "../components/thread/toolChange/DiffCommentThread";

/** How a draft on lines that can be discussed starts a discussion. */
export function draftDiscussion(
  discussion: DiscussionActions | null,
  anchor: CodeSelection | undefined,
  onStarted: (started: boolean) => void,
): Pick<ComponentProps<typeof DiffCommentThread>, "onDiscussDraft" | "onEditDraft"> {
  if (!discussion?.canAsk || !anchor || !supportsInlineDiscussion(anchor)) return {};
  const { editing } = discussion;

  return {
    onDiscussDraft: (body, links) => { void discussion.discuss(anchor, body, links).then(onStarted); },
    ...(editing && { onEditDraft: (request: string) => { void editing.start(anchor, request).then(onStarted); } }),
  };
}
