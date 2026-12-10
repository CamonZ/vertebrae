import { useCallback, useContext, useMemo } from "react";
import type { SelectedLineRange } from "@pierre/diffs";
import type { Signal } from "../../../../bindings";
import {
  captureCodeSelection,
  type CodeSelection,
} from "../../selectionDiscussions";
import { SelectionDiscussionActionsContext } from "../../selectionDiscussionState";
import { supportsInlineDiscussion } from "../../reviewAnchors";
import { DiffReviewContext } from "../../../thread/toolChange/DiffReviewContext";
import { worktreeHome } from "../../../thread/toolChange/diffComments";
import type { FilePatch } from "../../../thread/toolChange/diffLineMapper";
import { SCOPE_NAMES, type ReviewEntry } from "./probeCatalog";

/** New-file lines a signal covers; omit `end` for the whole file. */
export interface SignalScope {
  start: number;
  end?: number;
}

/**
 * The changed lines a discussion of a signal anchors to: the new-side rows of
 * the first hunk that shows any line of the scope, clipped to the scope; for
 * the whole file, the first of those lines. Null when the diff shows none of
 * its lines.
 */
export function signalLines(
  file: FilePatch,
  scope: SignalScope
): SelectedLineRange | null {
  for (const hunk of file.hunks) {
    const lines = hunk.rows.flatMap((row) =>
      row.newLine !== null &&
      row.newLine >= scope.start &&
      (scope.end === undefined || row.newLine <= scope.end)
        ? [row.newLine]
        : []
    );
    if (lines.length)
      return {
        start: lines[0],
        end: scope.end === undefined ? lines[0] : lines[lines.length - 1],
        side: "additions",
      };
  }
  return null;
}

/** What Dig deeper asks the discussion model about a signal. */
export function signalQuestion(entry: ReviewEntry, signal: Signal): string {
  const { probe, scope } = entry;
  return [
    `A quick heuristic classifier flagged “${probe.label}” for this ${SCOPE_NAMES[scope]} (a ${signal.band} signal). It is a fast estimate, not a verdict.`,
    ...(scope === "file" || scope === "diff"
      ? [
          `The signal is about ${scope === "file" ? "the whole file" : "the file's whole change"}, not only the lines this discussion is anchored to: read the rest of the file before judging.`,
        ]
      : []),
    `What it means: ${probe.meaning}`,
    "Verify it against the code in context:",
    ...probe.review.verify.map((check) => `- ${check}`),
    `Is it a real issue here? If it is, suggest a concrete fix. Usual remedy: ${probe.review.guidance}`,
  ].join("\n");
}

/**
 * Start an inline discussion that asks the model to verify a signal on the
 * lines it covers; undefined where inline discussions are unavailable.
 */
export function useDigDeeper(
  file: FilePatch | undefined,
  scope: SignalScope
): ((entry: ReviewEntry, signal: Signal) => void) | undefined {
  const discussion = useContext(SelectionDiscussionActionsContext);
  const worktree = useContext(DiffReviewContext)?.worktree;
  const wholeBranch = worktree?.wholeBranch ?? false;
  const comparisonIdentity = worktree?.comparisonIdentity;
  const { start, end } = scope;
  const anchor = useMemo((): CodeSelection | null => {
    if (!file) return null;
    const range = signalLines(file, { start, end });
    return range
      ? captureCodeSelection(
          file,
          range,
          worktreeHome({ wholeBranch, comparisonIdentity })
        )
      : null;
  }, [file, start, end, wholeBranch, comparisonIdentity]);
  const ask = useCallback(
    (entry: ReviewEntry, signal: Signal) => {
      if (anchor)
        void discussion?.openDiscussion(anchor, signalQuestion(entry, signal));
    },
    [anchor, discussion]
  );
  return discussion?.canAsk && anchor && supportsInlineDiscussion(anchor)
    ? ask
    : undefined;
}
