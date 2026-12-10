import { useRef, type RefObject } from "react";
import type { PendingTextComment } from "./assistantTextComments";
import { useCommentHighlights } from "./commentHighlight";
import { CommentHighlightMarkers } from "./CommentHighlightMarkers";
import { useCommentHover } from "./useCommentHover";

/**
 * A transcript's pending comments, marked in its text: every quote tinted,
 * the pointer's and the shown one more strongly, and a rail marker that
 * opens the comment's card when `onOpen` is given.
 */
export function TranscriptCommentMarks({
  viewportRef,
  comments,
  activeId,
  numbers,
  revision,
  onOpen,
}: {
  viewportRef: RefObject<HTMLElement | null>;
  comments: readonly PendingTextComment[];
  activeId: string | null;
  /** Each comment's number, as on its composer chip. */
  numbers: ReadonlyMap<string, number>;
  /** Re-resolve when the rendered transcript changes. */
  revision: unknown;
  onOpen?: ((id: string) => void) | undefined;
}) {
  const rangesRef = useRef<ReadonlyMap<string, Range>>(new Map());
  const opens = comments.length > 0 && !!onOpen;
  const hoveredId = useCommentHover(viewportRef, rangesRef, opens);
  useCommentHighlights(
    viewportRef,
    comments,
    activeId,
    revision,
    hoveredId,
    rangesRef
  );

  if (!opens) return null;

  return (
    <CommentHighlightMarkers
      viewportRef={viewportRef}
      rangesRef={rangesRef}
      hoveredId={hoveredId}
      activeId={activeId}
      numbers={numbers}
      revision={revision}
      onOpen={onOpen}
    />
  );
}
