import type { BackgroundOutputs } from "../../background/types";
import { commands, type WorktreeChanges } from "../../bindings";
import { cutSteps } from "../../components/ChatWindow/workspace/hunkWalk/cutSteps";
import type { WalkStep } from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import { parseChanges } from "../../components/ChatWindow/workspace/parseChanges";
import { unwrapCommand } from "../../query";

/** One revision of a review, ready to read. */
export interface Revision {
  id: string;
  /** The checkout its files are read from. */
  root: string;
  changes: WorktreeChanges;
  parsed: BackgroundOutputs["patch"];
  steps: readonly WalkStep[];
}

export async function loadRevision(
  id: string,
  signal: AbortSignal
): Promise<Revision> {
  const { root, changes } = await unwrapCommand(commands.getReviewChanges(id));
  const parsed = await parseChanges(changes.files, signal);
  const steps = await cutSteps(changes.files, parsed);

  return { id, root, changes, parsed, steps };
}
