import { createContext, useContext, useMemo } from "react";
import type {
  PendingComment,
  PendingTextComment,
} from "./assistantTextComments";

/** The main chat's pending comments, for the discussions they quote. */
export interface MainChatComments {
  comments: readonly PendingComment[];
  activeId: string | null;
  /** Each comment's number, as on its main composer chip. */
  numbers: ReadonlyMap<string, number>;
  open: (id: string) => void;
}

export const MainChatCommentsContext = createContext<MainChatComments | null>(
  null
);

const NONE: readonly PendingComment[] = [];

function quoting(
  comments: readonly PendingComment[],
  discussionId: string
): PendingTextComment[] {
  return comments.flatMap((comment) =>
    comment.kind === "diff" && comment.discussion?.id === discussionId
      ? [
          {
            ...comment.discussion,
            kind: "text" as const,
            id: comment.id,
            body: comment.body,
          },
        ]
      : []
  );
}

/** The main chat's comments quoting one discussion, as transcript comments. */
export function useMainChatCommentsOn(discussionId: string) {
  const main = useContext(MainChatCommentsContext);
  const all = main?.comments ?? NONE;
  const comments = useMemo(
    () => quoting(all, discussionId),
    [all, discussionId]
  );

  return main && { ...main, comments };
}
