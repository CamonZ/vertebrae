import { CHANGES_LABELS_KEY } from "../chatShortcuts";
import type { WorktreeChanges as Changes } from "../../../bindings";
import { SegmentedControl } from "../../molecules/SegmentedControl";

/** How Changes is read: as one diff, or walked hunk by hunk. */
export interface ChangesReading {
  labelsOn?: boolean;
  toggleLabels?: (() => void) | null;
  walk: boolean;
  onWalkChange(walk: boolean): void;
}

const READINGS = [
  { value: "diff", label: "Line diff" },
  { value: "walk", label: "Hunk walk" },
] as const;

/** The loaded comparison's totals, what it includes, and how it is read. */
export function ChangesSummary({
  data,
  viewedCount,
  prNumber = null,
  reading = null,
  localWork = null,
}: {
  data: Changes;
  viewedCount: number;
  /** The linked PR whose changes these are. */
  prNumber?: number | null;
  reading?: ChangesReading | null;
  /** What the PR head lacks of the shown work, said on hover. */
  localWork?: string | null;
}) {
  const fileCount = data.files.length;
  return (
    <div className="changes-summary" role="status">
      <div className="changes-totals" aria-label="Comparison totals">
        <span className="changes-total-files">
          {fileCount} <span>{fileCount === 1 ? "file" : "files"}</span>
        </span>
        <span className="changes-total-added">+{data.totals.additions}</span>
        <span className="changes-total-deleted">−{data.totals.deletions}</span>
        {viewedCount > 0 && (
          <span className="changes-total-viewed">
            {viewedCount}/{fileCount} viewed
          </span>
        )}
        {data.totals.binary_files > 0 && (
          <span className="changes-total-binary">
            {data.totals.binary_files} binary
          </span>
        )}
      </div>
      <span className="changes-summary-note" title={localWork ?? undefined}>
        {prNumber !== null
          ? data.comparison.working_tree
            ? `PR #${prNumber} against its base · includes your working tree`
            : `PR #${prNumber} as GitHub compares it · read-only`
          : data.comparison.working_tree
            ? "Includes active working tree: staged, unstaged and untracked"
            : "Committed contents only · read-only · linked worktree dirty files excluded"}
      </span>
      {reading?.toggleLabels && (
        <button
          type="button"
          className="changes-label-toggle"
          aria-pressed={reading.labelsOn}
          aria-keyshortcuts={CHANGES_LABELS_KEY.toUpperCase()}
          onClick={reading.toggleLabels}
        >
          Block labels <kbd>{CHANGES_LABELS_KEY}</kbd>
        </button>
      )}
      {reading && fileCount > 0 && (
        <SegmentedControl
          ariaLabel="Read changes as"
          className="changes-reading"
          options={READINGS}
          value={reading.walk ? "walk" : "diff"}
          onChange={(value) => reading.onWalkChange(value === "walk")}
        />
      )}
    </div>
  );
}
