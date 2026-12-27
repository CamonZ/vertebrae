import { queryOptions } from "@tanstack/react-query";
import { commands, type ProjectScope } from "../bindings";
import { unwrapCommand } from "./commandResult";
import { queryKeys } from "./queryKeys";

/** Reviews are on this machine: they are read without a network too. */
export const LOCAL_REVIEWS = { networkMode: "always" } as const;

export const reviewDetailQueryOptions = (
  scope: ProjectScope | null,
  reviewId: string
) =>
  queryOptions({
    ...LOCAL_REVIEWS,
    queryKey: queryKeys.reviews.detail(scope, reviewId),
    queryFn: () => unwrapCommand(commands.getReview(reviewId)),
  });
