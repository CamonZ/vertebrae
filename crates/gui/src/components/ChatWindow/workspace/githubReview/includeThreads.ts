/**
 * The selection box's "Include thread by @x" chips: the GitHub threads
 * the diff draws on lines a new discussion is about. Context is offered,
 * not forced: a chip starts on when the thread is on exactly the selected
 * lines, and off when it only shares some of them.
 */
import { createContext } from "react";
import type { CodeSelection } from "../../selectionDiscussions";
import type { GithubReviewModel, PlacedThread } from "./model";

/** The PR's threads as the diff places them; null with no linked PR. */
export const GithubReviewModelContext = createContext<GithubReviewModel | null>(
  null
);

export interface IncludableThread {
  placed: Extract<PlacedThread, { kind: "line" }>;
  /** On exactly the selected lines: included unless the user turns it off. */
  exact: boolean;
}

/**
 * The line threads on `anchor`'s file and side whose lines overlap it, in
 * the model's order; none for a selection outside the worktree's Changes.
 */
export function includableThreads(
  model: Pick<GithubReviewModel, "byThread"> | null,
  anchor: Pick<CodeSelection, "path" | "side" | "startLine" | "endLine"> & {
    fullFile?: unknown;
    home: { kind: string };
  }
): IncludableThread[] {
  if (!model || anchor.fullFile || anchor.home.kind !== "worktree") return [];
  const side = anchor.side === "old" ? "deletions" : "additions";
  const found: IncludableThread[] = [];
  for (const placed of model.byThread.values()) {
    if (
      placed.kind !== "line" ||
      placed.side !== side ||
      placed.thread.anchor.path !== anchor.path ||
      placed.startLine > anchor.endLine ||
      placed.line < anchor.startLine
    )
      continue;
    found.push({
      placed,
      exact:
        placed.startLine === anchor.startLine && placed.line === anchor.endLine,
    });
  }
  return found;
}

/**
 * The threads a new discussion reads: each exact match unless turned off,
 * each partial one only if turned on. `toggled` holds the chips the user
 * flipped from their default.
 */
export function includedThreads(
  offered: readonly IncludableThread[],
  toggled: ReadonlySet<string>
): string[] {
  return offered
    .filter(({ placed, exact }) => exact !== toggled.has(placed.thread.id))
    .map(({ placed }) => placed.thread.id);
}
