import { useQuery, useQueryClient } from "@tanstack/react-query";
import { commands, type ReviewIntent, type ReviewRecord } from "../../bindings";
import { queryKeys, unwrapCommand } from "../../query";
import { LOCAL_REVIEWS } from "../../query/reviewQueries";
import { useSelectedProjectScope } from "../../stores/projectSelection";
import type { ReviewRemote } from "./useReviewRemote";

/** Neither GitHub nor Sacrum announces a new text. */
const STALE_TIME_MS = 5 * 60_000;

/**
 * What the branch is for, as far as anyone wrote it down; undefined until
 * that is known. Asked once the pull request is found, or is known to be
 * missing, and only while it is `wanted`.
 */
export function useReviewIntent({ id }: ReviewRecord, { lookup, pr }: Pick<ReviewRemote, "lookup" | "pr">, wanted: boolean): ReviewIntent | undefined {
  const scope = useSelectedProjectScope();
  const client = useQueryClient();
  const queryKey = queryKeys.reviewIntent(scope, id, pr?.number ?? null);
  const { data, error } = useQuery({
    ...LOCAL_REVIEWS,
    queryKey,
    queryFn: async () => {
      const named = pr && { owner: pr.owner, repo: pr.repo, number: pr.number };
      const intent = await unwrapCommand(commands.getReviewIntent(id, named));
      const last = client.getQueryData<ReviewIntent>(queryKey);
      // What a pull request said stays while GitHub cannot be reached.
      return last?.kind === "pull_request" && intent.kind !== "pull_request" ? last : intent;
    },
    enabled: scope !== null && wanted && (lookup.answer !== undefined || lookup.error !== null),
    retry: false,
    staleTime: STALE_TIME_MS,
    refetchOnWindowFocus: true,
  });

  return data ?? (error ? { kind: "commits" } : undefined);
}
