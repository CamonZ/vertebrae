import type { ComponentProps } from "react";
import { ChangedFilesList, type WalkQueue } from "./ChangedFilesList";
import type { WalkChapter } from "./reviewStory/reviewStory";
import { StoryQueue } from "./reviewStory/StoryQueue";

/** A walk's queue, with the story's chapters when walked in its order. */
export type StoryWalkQueue = WalkQueue & {
  chapters: readonly WalkChapter[] | null;
};

/**
 * The Changes sidebar's list: the changed files (with a walk's steps in
 * source order), or, walking a story in its order, the story's queue.
 */
export function ChangesQueue({
  walk,
  ...list
}: Omit<ComponentProps<typeof ChangedFilesList>, "walk"> & {
  walk: StoryWalkQueue | null;
}) {
  return walk?.chapters ? (
    <StoryQueue listRef={list.listRef} chapters={walk.chapters} walk={walk} />
  ) : (
    <ChangedFilesList {...list} walk={walk} />
  );
}
