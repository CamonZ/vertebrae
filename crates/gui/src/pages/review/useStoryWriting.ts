import { useMutation, useQueryClient } from "@tanstack/react-query";
import { commands, type StoryMode } from "../../bindings";
import { queryKeys, unwrapCommand } from "../../query";
import { LOCAL_REVIEWS } from "../../query/reviewQueries";
import { useSelectedProjectScope } from "../../stores/projectSelection";
import { reviewStoryModel } from "../../utils/reviewStoryModel";

/** Begins and stops writing a review's story; the daemon says how it goes. */
export function useStoryWriting(reviewId: string) {
  const scope = useSelectedProjectScope();
  const client = useQueryClient();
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
    start: (mode: StoryMode) => {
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
