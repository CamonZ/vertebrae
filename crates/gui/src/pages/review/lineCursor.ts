import { captureCodeSelection } from "../../components/ChatWindow/selectionDiscussions";
import type { WalkPlace } from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import { worktreeHome } from "../../components/thread/toolChange/diffComments";
import { DIFF_CURSOR_HOST_ATTRIBUTE } from "../../components/thread/toolChange/diffCursor";
import { canonicalPath } from "../../components/thread/toolChange/diffLineMapper";
import type { DiffCursor } from "../../stores/panels";
import { changesCursor, type ChangesKey } from "../../stores/uiSelectors";
import { useUIStore } from "../../stores/uiStore";
import { revisionSnapshot } from "./discussionPlaces";
import { discussionsOf } from "./discussionSessions";
import type { Revision } from "./revision";

/** Lines on one side of a file; one line unless `endLine` says otherwise. */
export type LinePlace = WalkPlace & { endLine?: number };

/** The diff's line cursor: where ↑/↓ go on from, and `c` asks. */
export const cursorKey = (reviewId: string): ChangesKey => ({
  sessionId: `review:${reviewId}`,
  worktreePath: "",
});

export const cursorOf = (reviewId: string) =>
  changesCursor(cursorKey(reviewId));

const columnOf = (side: WalkPlace["side"]) =>
  side === "old" ? ("deletions" as const) : ("additions" as const);
const sideOf = (column: "deletions" | "additions" | undefined) =>
  column === "deletions" ? ("old" as const) : ("new" as const);

function saveCursor(reviewId: string, cursor: DiffCursor) {
  const { sessionId, worktreePath } = cursorKey(reviewId);
  useUIStore.getState().saveChanges(sessionId, worktreePath, { cursor });
}

/** Put the cursor on a place of a revision, or take it away where there is no line. */
export function placeCursor(
  reviewId: string,
  { path, line, side, endLine = line }: LinePlace,
  revision: Revision
) {
  if (line === undefined || endLine === undefined) {
    clearCursor(reviewId);
    return;
  }
  const range = { start: line, end: endLine, side: columnOf(side) };
  const snapshot = revisionSnapshot(revision);
  const file = snapshot.files.find((each) => canonicalPath(each) === path);
  saveCursor(reviewId, { path, range });
  discussionsOf(reviewId).select(
    file ? captureCodeSelection(file, range, worktreeHome(snapshot)) : null
  );
}

export function clearCursor(reviewId: string) {
  saveCursor(reviewId, null);
  discussionsOf(reviewId).select(null);
}

/** The line the cursor is on: of several picked, the one ↑/↓ go on from. */
export function lineOf({ path, range }: NonNullable<DiffCursor>) {
  return { path, line: range.end, side: sideOf(range.endSide ?? range.side) };
}

/** Where the lines picked begin; the cursor's own line when it is one. */
export function firstLineOf({ path, range }: NonNullable<DiffCursor>) {
  return { path, line: range.start, side: sideOf(range.side) };
}

/** Whether the cursor is on one line, and that line is `place`. */
export function isOn(cursor: NonNullable<DiffCursor>, place: WalkPlace) {
  const { path, line, side } = lineOf(cursor);
  return (
    path === place.path &&
    line === place.line &&
    side === (place.side ?? "new") &&
    cursor.range.start === cursor.range.end
  );
}

/** Calls back with each line the cursor comes to, whatever moved it. */
export function onCursorMoved(
  reviewId: string,
  moved: (cursor: NonNullable<DiffCursor>) => void
) {
  let last = cursorOf(reviewId);
  return useUIStore.subscribe(() => {
    const cursor = cursorOf(reviewId);
    if (cursor === last) return;
    last = cursor;
    if (cursor) moved(cursor);
  });
}

export const focusDiff = (page: HTMLElement) =>
  page
    .querySelector<HTMLElement>(`[${DIFF_CURSOR_HOST_ATTRIBUTE}]`)
    ?.focus({ preventScroll: true });
