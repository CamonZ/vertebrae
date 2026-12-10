import { useContext } from "react";
import type { SelectedLineRange } from "@pierre/diffs";
import type { Signal } from "../../../../bindings";
import { captureCodeSelection } from "../../selectionDiscussions";
import { SelectionDiscussionActionsContext } from "../../selectionDiscussionState";
import type { CodeEntity } from "../../codeEntity";
import { DiffReviewContext } from "../../../thread/toolChange/DiffReviewContext";
import { worktreeHome } from "../../../thread/toolChange/diffComments";
import type { FilePatch } from "../../../thread/toolChange/diffLineMapper";
import {
  findings,
  SCOPE_NAMES,
  type Finding,
  type ReviewEntry,
} from "./probeCatalog";

export interface SignalScope {
  start: number;
  end?: number;
}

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

const entityScope = (entity: CodeEntity): SignalScope =>
  "start" in entity ? entity : { start: 1 };

const VERDICT = "Is it a real issue here? If it is, suggest a concrete fix.";

function describe({ entry: { probe }, signal }: Finding): string {
  return [
    `“${probe.label}” (a ${signal.band} signal)`,
    `What it means: ${probe.meaning}`,
    "Verify it against the code:",
    ...probe.review.verify.map((check) => `- ${check}`),
    `Usual remedy: ${probe.review.guidance}`,
  ].join("\n");
}

export function findingsQuestion(
  entity: CodeEntity,
  found: readonly Finding[]
): string {
  const count =
    found.length === 1 ? "one finding" : `${String(found.length)} findings`;

  return [
    `A quick heuristic classifier flagged ${count} on this ${SCOPE_NAMES[entity.kind]}. Each is a fast estimate, not a verdict.`,
    ...found.map(
      (finding, index) => `${String(index + 1)}. ${describe(finding)}`
    ),
    `For each finding: ${VERDICT}`,
  ].join("\n\n");
}

export function findingQuestion(finding: Finding): string {
  return [`Look closer at ${describe(finding)}`, VERDICT].join("\n\n");
}

export function useDigDeeper(
  file: FilePatch | undefined,
  entity: CodeEntity,
  signals: readonly Signal[]
): ((entry: ReviewEntry, signal: Signal) => void) | undefined {
  const discussion = useContext(SelectionDiscussionActionsContext);
  const worktree = useContext(DiffReviewContext)?.worktree;
  const range = file && signalLines(file, entityScope(entity));
  const anchor =
    file && range && captureCodeSelection(file, range, worktreeHome(worktree));

  if (!discussion?.canAsk || !anchor) return undefined;

  return (entry, signal) =>
    void discussion.discussEntity(anchor, entity, {
      first: findingsQuestion(entity, findings(signals)),
      followUp: findingQuestion({ entry, signal }),
    });
}
