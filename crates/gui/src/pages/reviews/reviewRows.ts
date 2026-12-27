import type { BranchReview, BranchSize } from "../../bindings";

export const plural = (count: number, noun: string) => `${String(count)} ${noun}${count === 1 ? "" : "s"}`;

/** A review reads by what it changes; until a story says so, by its branch. */
export const reviewTitle = ({ review }: BranchReview) => review.branch;

export const shortRef = (ref: string) => ref.replace(/^refs\/(heads|remotes)\//, "");

export function sizeLabel({ files, chunks, uncommitted }: BranchSize): string {
  if (files === 0) return "No changes";

  const size = `${plural(files, "file")}, ${plural(chunks, "chunk")}`;
  return uncommitted > 0 ? `${size}, ${String(uncommitted)} not committed` : size;
}
