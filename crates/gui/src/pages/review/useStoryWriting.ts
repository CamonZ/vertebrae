import { useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { commands, type StoryMode } from "../../bindings";
import { queryKeys, unwrapCommand } from "../../query";
import { LOCAL_REVIEWS } from "../../query/reviewQueries";
import { useSelectedProjectScope } from "../../stores/projectSelection";
import { reviewStoryModel } from "../../utils/reviewStoryModel";

export type StoryWriting = ReturnType<typeof useStoryWriting>;

/** Begins and stops writing a review's story; the daemon says how it goes. */
export function useStoryWriting(reviewId: string) {
  const scope = useSelectedProjectScope();
  const client = useQueryClient();
  /** Whether to replace the story there is, which is asked first. */
  const [asking, setAsking] = useState(false);
  const onSettled = () =>
    client.invalidateQueries({
      queryKey: queryKeys.reviews.detail(scope, reviewId),
    });

  const starting = useMutation({
    ...LOCAL_REVIEWS,
    mutationFn: async (mode: StoryMode) =>
      unwrapCommand(
        commands.updateBranchStory(reviewId, mode, await reviewStoryModel())
      ),
    onSettled,
  });
  const stopping = useMutation({
    ...LOCAL_REVIEWS,
    mutationFn: () => unwrapCommand(commands.stopBranchStory(reviewId)),
    onSettled,
  });

  return {
    asking,
    setAsking,
    start: (mode: StoryMode) => {
      setAsking(false);
      starting.mutate(mode);
    },
    stop: () => {
      stopping.mutate();
    },
    isStarting: starting.isPending,
    isStopping: stopping.isPending,
    error: starting.error ?? stopping.error,
  };
}
