import type { DiffCommentHome } from "../components/ChatWindow/assistantTextComments";
import { captureCodeSelection } from "../components/ChatWindow/selectionDiscussions";
import {
  cursorPast,
  type CursorView,
  type DiffCursor,
} from "../components/thread/toolChange/diffCursor";
import {
  canonicalPath,
  type FilePatch,
} from "../components/thread/toolChange/diffLineMapper";

interface ViewOptions extends Pick<CursorView, "context" | "folded"> {
  onRevealGap?: unknown;
}

/** What the cursor can stop on: collapsed lines only where they can be expanded. */
export const cursorViewOf = (
  layout: CursorView["layout"],
  { context, folded, onRevealGap }: ViewOptions
): CursorView => ({
  layout,
  ...(onRevealGap && context ? { context } : {}),
  ...(folded ? { folded } : {}),
});

/** What the cursor and its selection become when the file it is in is folded. */
export function leavingFile(
  files: readonly FilePatch[],
  view: CursorView,
  current: DiffCursor,
  home: DiffCommentHome
) {
  const next = cursorPast(files, view, current);
  if (next?.kind !== "line")
    return { selection: null, gap: next, anchor: null };
  const { path, range } = next;
  const file = files.find((each) => canonicalPath(each) === path);
  return {
    selection: { path, range },
    gap: null,
    anchor: file ? captureCodeSelection(file, range, home) : null,
  };
}
