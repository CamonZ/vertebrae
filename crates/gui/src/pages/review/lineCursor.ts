import { captureCodeSelection } from "../../components/ChatWindow/selectionDiscussions";
import type { WalkStep } from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import {
  worktreeHome,
  type WorktreeSnapshot,
} from "../../components/thread/toolChange/diffComments";
import { DIFF_CURSOR_HOST_ATTRIBUTE } from "../../components/thread/toolChange/diffCursor";
import { canonicalPath } from "../../components/thread/toolChange/diffLineMapper";
import { changesCursor, type ChangesKey } from "../../stores/uiSelectors";
import { useUIStore } from "../../stores/uiStore";
import { discussionsOf } from "./discussionSessions";

/** The diff's line cursor: where `c` asks, and ↑/↓ go on from. */
export const cursorKey = (reviewId: string): ChangesKey => ({
  sessionId: `review:${reviewId}`,
  worktreePath: "",
});

/** Put the cursor on a step's first changed line; false when it has none. */
export function placeCursor(
  reviewId: string,
  step: WalkStep | null,
  snapshot: WorktreeSnapshot
): boolean {
  const { path, line, side } = step?.anchor ?? {};
  const file = snapshot.files.find((each) => canonicalPath(each) === path);
  if (path === undefined || line === undefined || !file) return false;

  const column =
    side === "old" ? ("deletions" as const) : ("additions" as const);
  const range = { start: line, end: line, side: column };
  const { sessionId, worktreePath } = cursorKey(reviewId);
  useUIStore
    .getState()
    .saveChanges(sessionId, worktreePath, { cursor: { path, range } });
  discussionsOf(reviewId).select(
    captureCodeSelection(file, range, worktreeHome(snapshot))
  );
  return true;
}

/** Take the cursor, when lines are being picked, along to another step. */
export function carryCursor(
  reviewId: string,
  step: WalkStep,
  snapshot: WorktreeSnapshot
) {
  if (
    changesCursor(cursorKey(reviewId)) &&
    !placeCursor(reviewId, step, snapshot)
  )
    clearCursor(reviewId);
}

export function clearCursor(reviewId: string) {
  const { sessionId, worktreePath } = cursorKey(reviewId);
  useUIStore.getState().saveChanges(sessionId, worktreePath, { cursor: null });
  discussionsOf(reviewId).select(null);
}

export const focusDiff = (page: HTMLElement) =>
  page
    .querySelector<HTMLElement>(`[${DIFF_CURSOR_HOST_ATTRIBUTE}]`)
    ?.focus({ preventScroll: true });
