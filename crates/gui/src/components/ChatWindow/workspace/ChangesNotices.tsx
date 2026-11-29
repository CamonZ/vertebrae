import { ChangesSummary, type ChangesReading } from "./ChangesSummary";
import { localWorkText } from "./changesQuery";
import type { LoadState } from "./useWorktreeChangesLoad";

/**
 * The notices above the diff: what the comparison includes, which of it
 * the PR head lacks, and what is unavailable. The PR view compares against
 * the PR's own base, so the worktree selects' notices do not apply to it.
 */
export function ChangesNotices({
  state,
  prNumber,
  jumpPath,
  choicesError,
  watchError,
  viewedCount,
  reading,
}: {
  state: LoadState;
  /** The PR whose changes are shown; null on the worktree view. */
  prNumber: number | null;
  /** A file jumped to, which may have no diff here. */
  jumpPath: string | null;
  choicesError: string | null;
  watchError: string | null;
  viewedCount: number;
  reading: ChangesReading;
}) {
  const ready = state.status === "ready" ? state : null;
  const files = ready?.data.files ?? [];
  const leftOut =
    prNumber !== null && ready?.localWork
      ? localWorkText(ready.localWork)
      : null;
  return (
    <>
      {jumpPath &&
        files.length > 0 &&
        !files.some((file) => file.path === jumpPath) && (
          <p role="status" className="changes-notice">
            {jumpPath} has no diff against this baseline. Choose another
            comparison to inspect its changes.
          </p>
        )}
      {choicesError && prNumber === null && (
        <p role="status" className="changes-notice">
          Comparison choices unavailable: {choicesError}. Refresh to retry.
        </p>
      )}
      {ready && (
        <ChangesSummary
          data={ready.data}
          viewedCount={viewedCount}
          prNumber={prNumber}
          reading={reading}
        />
      )}
      {leftOut && (
        <p role="status" className="changes-notice">
          {leftOut} Their lines are tagged Local: teal for additions, violet for
          removals.
        </p>
      )}
      {watchError && (
        <p role="status" className="changes-notice">
          Automatic refresh unavailable: {watchError}. Run "Refresh changes"
          from ⌘K to update.
        </p>
      )}
      {ready?.data.base_unavailable && prNumber === null && (
        <p role="status" className="changes-notice">
          {ready.data.base_unavailable}
        </p>
      )}
    </>
  );
}
