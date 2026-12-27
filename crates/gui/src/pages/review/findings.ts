import type { PlacedFinding } from "../../bindings";
import type { LineNote } from "../../components/ChatWindow/workspace/githubReview/diffAnnotations";
import {
  stepLines,
  type WalkStep,
} from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";

export const isOpen = ({ finding }: PlacedFinding) =>
  finding.status.kind === "open";

/** Where a finding's code is in the file, in the diff or not. */
export function lineOf({ finding: { anchor }, placement }: PlacedFinding) {
  return anchor && "line" in placement
    ? { path: anchor.path, line: placement.line }
    : null;
}

/** The step that shows a finding's line; none for code outside the diff. */
export function stepShowing(
  finding: PlacedFinding,
  steps: readonly WalkStep[]
): WalkStep | null {
  const at = lineOf(finding);
  if (!at) return null;

  return (
    steps.find((step) => {
      const lines = step.path === at.path ? stepLines(step, "new") : null;
      return lines && lines.start <= at.line && at.line <= lines.end;
    }) ?? null
  );
}

/** The open findings on lines the diff shows, by file. */
export function findingNotes(
  findings: readonly PlacedFinding[],
  steps: readonly WalkStep[]
): ReadonlyMap<string, readonly LineNote[]> {
  const notes = new Map<string, LineNote[]>();
  for (const placed of findings) {
    const at = lineOf(placed);
    if (!at || !isOpen(placed) || !stepShowing(placed, steps)) continue;
    const note = { line: at.line, id: placed.finding.id };
    notes.set(at.path, [...(notes.get(at.path) ?? []), note]);
  }
  return notes;
}
