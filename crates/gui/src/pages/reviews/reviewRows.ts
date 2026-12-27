import type { BranchReview, BranchSize } from "../../bindings";

export const plural = (count: number, noun: string) => `${String(count)} ${noun}${count === 1 ? "" : "s"}`;

/** A review reads by what it changes; until a story says so, by its branch. */
export const reviewTitle = ({ review }: BranchReview) => review.branch;

/** Nothing can be marked reviewed yet: marks come with the review page (VTB-2448). */
export const reviewedCount = () => 0;

export const shortRef = (ref: string) => ref.replace(/^refs\/(heads|remotes)\//, "");

export function sizeLabel({ files, chunks, uncommitted }: BranchSize): string {
  if (files === 0) return "No changes";

  const size = `${plural(files, "file")}, ${plural(chunks, "chunk")}`;
  return uncommitted > 0 ? `${size}, ${String(uncommitted)} not committed` : size;
}
