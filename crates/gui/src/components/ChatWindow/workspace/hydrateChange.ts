import {
  hydratePartialDiff,
  type FileDiffLoadedChangedFiles,
  type FileDiffMetadata,
} from "@pierre/diffs";

export interface HydratedChange {
  diff: FileDiffMetadata;
  /** Lines the gap above the first hunk spans. */
  above: number;
  /** Each file's lines, by line number, through the last the diff shows. */
  oldLines: readonly string[];
  newLines: readonly string[];
}

/** Lines before a hunk on one side (`@@ -5,0` sits after line 5). */
const linesBefore = (start: number, count: number) =>
  count === 0 ? start : start - 1;

/**
 * A patch diff hydrated with both full files, its unchanged lines above the
 * first hunk and below the last confined to those that read the same on
 * both sides at the same distance from the hunk. Line numbers stay the
 * files' own. Null when the diff cannot be laid out that way.
 *
 * A whole file's patch keeps all of them. A patch narrowed to some of a
 * file's hunks (a hunk walk step) leaves out changes above or below, so the
 * two sides there differ in length and text; the step's context then ends
 * where the neighbouring change begins.
 *
 * Pierre reads a hydrated diff's rows from where its first hunk's context
 * begins, by index into each side's lines, so each side's lines start
 * there. It counts the lines below the last hunk from line numbers, so each
 * side runs to the line the numbers say it ends at; the lines past the
 * shown context are never read.
 */
export function hydrateChange(
  fileDiff: FileDiffMetadata,
  contents: FileDiffLoadedChangedFiles
): HydratedChange | null {
  const diff = hydratePartialDiff("clone", fileDiff, contents);
  const { deletionLines: old, additionLines: next } = diff;
  const first = diff.hunks[0];
  const last = diff.hunks.at(-1);
  if (!first || !last) return { diff, above: 0, oldLines: old, newLines: next };

  const oldAbove = linesBefore(first.deletionStart, first.deletionCount);
  const newAbove = linesBefore(first.additionStart, first.additionCount);
  let above = 0;
  while (
    above < first.collapsedBefore &&
    above < oldAbove &&
    old[oldAbove - 1 - above] === next[newAbove - 1 - above]
  )
    above++;

  const oldEnd =
    linesBefore(last.deletionStart, last.deletionCount) + last.deletionCount;
  const newEnd =
    linesBefore(last.additionStart, last.additionCount) + last.additionCount;
  let below = 0;
  while (
    oldEnd + below < old.length &&
    newEnd + below < next.length &&
    old[oldEnd + below] === next[newEnd + below]
  )
    below++;

  const oldLines = old.slice(0, oldEnd + below);
  const newLines = next.slice(0, newEnd + below);
  const oldSkipped = oldAbove - above;
  const newSkipped = newAbove - above;
  const hiddenAbove = first.collapsedBefore - above;
  const hiddenBelow = Math.max(next.length - newEnd, 0) - below;
  if (
    oldSkipped === 0 &&
    newSkipped === 0 &&
    hiddenBelow === 0 &&
    old.length - oldEnd === below
  )
    return { diff, above, oldLines, newLines };
  // A side a hunk does not touch is read at its line number, not its index.
  if (
    diff.hunks.some(
      (hunk) =>
        (hunk.deletionCount === 0 && oldSkipped > 0) ||
        (hunk.additionCount === 0 && newSkipped > 0)
    )
  )
    return null;

  diff.hunks = diff.hunks.map((hunk, index) => ({
    ...hunk,
    collapsedBefore: index === 0 ? above : hunk.collapsedBefore,
    deletionLineIndex: hunk.deletionLineIndex - oldSkipped,
    additionLineIndex: hunk.additionLineIndex - newSkipped,
    splitLineStart: hunk.splitLineStart - hiddenAbove,
    unifiedLineStart: hunk.unifiedLineStart - hiddenAbove,
  }));
  diff.splitLineCount -= hiddenAbove + hiddenBelow;
  diff.unifiedLineCount -= hiddenAbove + hiddenBelow;
  const unread = (count: number) => Array.from({ length: count }, () => "");
  diff.deletionLines = [...oldLines.slice(oldSkipped), ...unread(oldSkipped)];
  diff.additionLines = [...newLines.slice(newSkipped), ...unread(newSkipped)];
  return { diff, above, oldLines, newLines };
}
