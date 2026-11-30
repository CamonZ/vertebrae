import type {
  ChangedSymbols,
  PublishedPr,
  WorktreeChange,
} from "../../../../bindings";
import type { BackgroundOutputs } from "../../../../background/types";
import type { ReviewScope } from "../hunkWalk/reviewedSteps";
import {
  useHunkWalk,
  useWalkSteps,
  type HunkWalk,
} from "../hunkWalk/useHunkWalk";
import type { WalkPlace } from "../hunkWalk/walkSteps";
import type { StoryWalkQueue } from "../ChangesQueue";
import { useReviewStory, type ReviewStoryState } from "./useReviewStory";

/** Where a PR's story is kept and read for: the chat's ticket and project. */
export interface StoryTicket {
  ticketId: string | null;
  projectPath: string | null;
}

/**
 * Changes' hunk walk with the PR's review story: the steps are cut once,
 * the story is laid over them, and the walk takes the story's order when
 * it has one; the sidebar's queue follows the order (the story's
 * chapters, or the files with their steps).
 */
export function useStoryWalk({
  files,
  parsed,
  pr,
  title,
  ticket,
  worktreePath,
  symbols,
  place,
  goTo,
  scope,
}: {
  files: readonly WorktreeChange[];
  /** Null while Changes is not walked. */
  parsed: BackgroundOutputs["patch"] | null;
  /** The PR whose comparison is walked; null otherwise. */
  pr: PublishedPr | null;
  title: string | null;
  ticket: StoryTicket | null;
  worktreePath: string;
  symbols: (() => Promise<ChangedSymbols>) | undefined;
  place: WalkPlace | null;
  goTo(place: WalkPlace): void;
  scope: ReviewScope;
}): {
  walk: HunkWalk;
  story: ReviewStoryState | null;
  queue: StoryWalkQueue;
} {
  const steps = useWalkSteps(files, parsed);
  const story = useReviewStory({
    pr,
    title,
    ticketId: ticket?.ticketId ?? null,
    projectPath: ticket?.projectPath ?? null,
    worktreePath,
    steps,
    symbols,
  });
  const walk = useHunkWalk({ steps, order: story.order, place, goTo, scope });
  // The current step is held by its place: pin it before the order changes,
  // or a walk not yet moved would start the new order from its top.
  const setOrder: ReviewStoryState["setOrder"] = (key) => {
    if (walk.step) walk.goToStep(walk.step);
    story.setOrder(key);
  };
  return {
    walk,
    story: pr ? { ...story, setOrder } : null,
    queue: {
      ...walk,
      chapters:
        pr && story.orderKey === "story"
          ? (story.walk?.chapters ?? null)
          : null,
    },
  };
}
