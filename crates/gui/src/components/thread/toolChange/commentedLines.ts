import { useCallback, type RefObject } from "react";
import type { CodeViewHandle } from "@pierre/diffs/react";
import type { ReviewAnnotation } from "./DiffCommentThread";
import { useLineMarks, type LineMark } from "./lineMarks";

/** Lines a diff comment or inline discussion is about, on one side. */
export interface CommentedRange {
  side: "additions" | "deletions";
  start: number;
  end: number;
  /** The comment whose chip or card is hovered, pinned or focused. */
  active: boolean;
}

type ViewRef = RefObject<CodeViewHandle<ReviewAnnotation, undefined> | null>;

export const COMMENTED_LINE_ATTRIBUTE = "data-review-comment";
/** Set on the line-number cell where a comment's range ends (its speech-bubble glyph). */
export const COMMENT_END_ATTRIBUTE = "data-review-comment-end";

/** A filled speech bubble; only its alpha is used as a mask. */
const COMMENT_GLYPH = `url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'%3E%3Cpath d='M5 3h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H10l-5 4v-4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z'/%3E%3C/svg%3E")`;

/**
 * Commented rows: a quiet accent tint over the diff colours, a range bar on
 * the gutter's inner edge and, where the comment ends, a speech-bubble glyph
 * in the gutter's left slot. All are stronger for the active comment, with
 * no size change. The transient selection is a plain fill without a glyph,
 * so the two never read alike.
 */
export const COMMENTED_LINES_CSS = `
[data-line][${COMMENTED_LINE_ATTRIBUTE}] {
  background-image: linear-gradient(var(--review-comment-tint), var(--review-comment-tint));
}
[data-column-number][${COMMENTED_LINE_ATTRIBUTE}] {
  background-image: linear-gradient(var(--review-comment-edge), var(--review-comment-edge));
  background-repeat: no-repeat;
  background-position: right top;
  background-size: var(--review-comment-bar) 100%;
}
/* A speech-bubble glyph in the reserved left slot (the one the semantic
   indicator uses), so it never touches the digits and is not a circle. A row
   that already carries a semantic indicator keeps only the bar and tint. */
[data-column-number][${COMMENT_END_ATTRIBUTE}]::after {
  content: "";
  position: absolute;
  inset-inline-start: 6px;
  inset-block-start: calc((1lh - 10px) / 2);
  width: 10px;
  height: 10px;
  background: var(--color-accent);
  opacity: var(--review-comment-glyph-opacity);
  -webkit-mask: ${COMMENT_GLYPH} center / contain no-repeat;
  mask: ${COMMENT_GLYPH} center / contain no-repeat;
  pointer-events: none;
}
[data-column-number][${COMMENT_END_ATTRIBUTE}]:has([data-semantic-indicator])::after {
  display: none;
}
[${COMMENTED_LINE_ATTRIBUTE}] {
  --review-comment-tint: color-mix(in oklab, var(--color-accent) 9%, transparent);
  --review-comment-edge: color-mix(in oklab, var(--color-accent) 55%, transparent);
  --review-comment-bar: 2px;
  --review-comment-glyph-opacity: 0.7;
}
[${COMMENTED_LINE_ATTRIBUTE}="active"] {
  --review-comment-tint: color-mix(in oklab, var(--color-accent) 17%, transparent);
  --review-comment-edge: var(--color-accent);
  --review-comment-bar: 3px;
  --review-comment-glyph-opacity: 1;
}
`;

/**
 * Mark the rows each comment covers in Pierre's rendered diffs. Rows mount
 * and unmount as the view virtualizes, so call the returned `schedule` from
 * the view's `onPostRender`; range changes repaint on their own.
 */
export function useCommentedLines(
  viewRef: ViewRef,
  /** The commented ranges of one rendered item, by item id. */
  rangesFor: (itemId: string) => readonly CommentedRange[]
): () => void {
  const marksFor = useCallback(
    (itemId: string) =>
      rangesFor(itemId).map(
        (range): LineMark => ({
          ...range,
          value: range.active ? "active" : "",
        })
      ),
    [rangesFor]
  );
  return useLineMarks(viewRef, marksFor, {
    line: COMMENTED_LINE_ATTRIBUTE,
    end: COMMENT_END_ATTRIBUTE,
  });
}
