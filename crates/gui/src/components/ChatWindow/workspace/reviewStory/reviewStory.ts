import type { WalkOrder } from "../hunkWalk/useHunkWalk";
import type { WalkStep } from "../hunkWalk/walkSteps";

export const NOT_IN_STORY = "Not in the story";
export const NEW_SINCE_STORY = "New since the story";

/** A step in a story's walk: its chapter and why. */
export interface StoryEntry {
  step: WalkStep;
  /** Null in the app's last chapter. */
  why: string | null;
  /** Found by its declaration: its code changed since the why was written. */
  changed: boolean;
}

export interface WalkChapter {
  title: string;
  /** The story's own (markdown), or the app's plain note on its chapter. */
  summary: string;
  /** Its number among the story's chapters as told; null for the app's. */
  number: number | null;
  /** The story's own, or the app's for the hunks the story does not place. */
  kind: "story" | "unplaced" | "new";
  entries: StoryEntry[];
}

/** Where a step is in a story's walk. */
export interface StoryPlace {
  chapter: number;
  /** Its position in the chapter, from 0. */
  position: number;
  entry: StoryEntry;
}

/** Chapters as a walk of their steps. */
export interface ChapterWalk {
  /** Every chapter with a step in it, in the story's order, the app's last. */
  chapters: WalkChapter[];
  byStep: ReadonlyMap<string, StoryPlace>;
  order: WalkOrder;
}

/** `chapters` as walked: the empty ones left out, the story's numbered. */
export function chapterWalk(
  chapters: readonly Omit<WalkChapter, "number">[]
): ChapterWalk {
  let told = 0;
  const shown = chapters
    .filter((chapter) => chapter.entries.length)
    .map((chapter) => ({
      ...chapter,
      number: chapter.kind === "story" ? ++told : null,
    }));
  const byStep = new Map<string, StoryPlace>();
  shown.forEach((chapter, c) =>
    { chapter.entries.forEach((entry, position) =>
      byStep.set(entry.step.id, { chapter: c, position, entry })
    ); }
  );
  return {
    chapters: shown,
    byStep,
    order: {
      key: "story",
      steps: shown.flatMap((chapter) => chapter.entries.map((e) => e.step)),
      groupOf: (step) => String(byStep.get(step.id)?.chapter ?? -1),
    },
  };
}

/** `count` and `one`, made plural past one: "1 hunk", "3 hunks". */
export const plural = (count: number, one: string) =>
  `${String(count)} ${count === 1 ? one : `${one}s`}`;
