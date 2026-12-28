import type { BackgroundOutputs } from "../../background/types";
import { commands, type Outline, type WorktreeChanges } from "../../bindings";
import { cutSteps } from "../../components/ChatWindow/workspace/hunkWalk/cutSteps";
import type { WalkStep } from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import { inDiffOrder } from "../../components/ChatWindow/workspace/diffOrder";
import { parseChanges } from "../../components/ChatWindow/workspace/parseChanges";
import { unwrapCommand } from "../../query";

/** One revision of a review, ready to read. */
export interface Revision {
  id: string;
  /** The checkout its files are read from. */
  root: string;
  /** Its files are in the diff's order, which the list and walk then share. */
  changes: WorktreeChanges;
  parsed: BackgroundOutputs["patch"];
  steps: readonly WalkStep[];
  outline: Outline;
}

export async function loadRevision(
  id: string,
  signal: AbortSignal
): Promise<Revision> {
  const { root, changes, outline } = await unwrapCommand(commands.getReviewChanges(id));
  const { files, parsed } = inDiffOrder(
    changes.files,
    await parseChanges(changes.files, signal)
  );
  const steps = await cutSteps(files, parsed);

  return { id, root, changes: { ...changes, files }, parsed, steps, outline };
}
