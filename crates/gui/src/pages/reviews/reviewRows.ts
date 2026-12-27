import type { BranchReview, BranchSize, Staleness, StoryState } from "../../bindings";

export const plural = (count: number, noun: string) => `${String(count)} ${noun}${count === 1 ? "" : "s"}`;

/** A review reads by what it changes; until a story says so, by its branch. */
export const reviewTitle = ({ review, story }: BranchReview) => story.title ?? review.branch;

/** How far the code is from its story: "2 new chunks, 1 changed". */
export function describeStaleness(stale: Staleness): string {
  return [
    ...(stale.new > 0 ? [plural(stale.new, "new chunk")] : []),
    ...(stale.changed > 0 ? [`${String(stale.changed)} changed`] : []),
    ...(stale.gone > 0 ? [`${String(stale.gone)} gone`] : []),
  ].join(", ");
}

/** Where a review's story stands, in a few words. */
export function storyLabel({ status, title, stale }: StoryState): string {
  if (status.kind === "writing") return status.mode === "fit" ? "Fitting in new chunks…" : "Writing…";
  if (stale) return describeStaleness(stale);
  if (title !== null) return "Current";
  return status.kind === "failed" ? "Could not be written" : "None";
}

export const shortRef = (ref: string) => ref.replace(/^refs\/(heads|remotes)\//, "");

export function sizeLabel({ files, chunks, uncommitted }: BranchSize): string {
  if (files === 0) return "No changes";

  const size = `${plural(files, "file")}, ${plural(chunks, "chunk")}`;
  return uncommitted > 0 ? `${size}, ${String(uncommitted)} not committed` : size;
}
