import type { BranchReviewDetail } from "../../bindings";
import type { PaletteItem } from "../../components/CommandPalette/paletteModel";
import type { StoryWriting } from "./useStoryWriting";

/** What the story can be asked for now, under the names the page uses too. */
export type StoryAction = "Write story" | "Update story" | "Rewrite story" | "Stop writing";

/** The model reads the branch's files, so it must be checked out. */
export const canBeWritten = ({ review, worktree }: BranchReviewDetail) =>
  worktree !== null && review.revision.chunk_count > 0;

export function storyActions(detail: BranchReviewDetail): StoryAction[] {
  const { story, told } = detail;
  if (story.status.kind === "writing") return ["Stop writing"];
  if (!canBeWritten(detail)) return [];
  if (!told) return ["Write story"];
  return story.stale ? ["Update story", "Rewrite story"] : ["Rewrite story"];
}

export function storyCommands(detail: BranchReviewDetail, writing: StoryWriting): PaletteItem[] {
  if (writing.isStarting || writing.isStopping) return [];
  const run: Record<StoryAction, () => void> = {
    "Write story": () => { writing.start("rewrite"); },
    "Update story": () => { writing.start("fit"); },
    "Rewrite story": () => { writing.setAsking(true); },
    "Stop writing": writing.stop,
  };

  return storyActions(detail).map((label) => ({
    id: `review-story-${label.toLowerCase().replace(" ", "-")}`,
    scope: "review",
    label,
    keywords: "story explain summary diagrams chapters model",
    run: run[label],
  }));
}
