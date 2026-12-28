import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { commands, type ReviewTicket } from "../bindings";
import { queryKeys, unwrapCommand } from "../query";
import { LOCAL_REVIEWS } from "../query/reviewQueries";
import { requireProjectScope, useSelectedProjectScope } from "../stores/projectSelection";

/** Reading them lists the project's tasks, and a ticket seldom changes its worktree. */
const STALE_TIME_MS = 30_000;
const INTERVAL_MS = 5 * 60_000;

/** The ticket each review is for. Until that is known, and when it cannot be, there is none. */
export function useReviewTickets(reviewIds: readonly string[]) {
  const scope = useSelectedProjectScope();
  const asked = [...reviewIds].sort();
  const { data } = useQuery({
    ...LOCAL_REVIEWS,
    queryKey: queryKeys.reviewTickets(scope, asked),
    queryFn: async () => {
      const tickets = await unwrapCommand(commands.getReviewTickets(requireProjectScope(scope).project_id, asked));
      return Object.fromEntries(asked.map((id, index) => [id, tickets[index] ?? null]));
    },
    enabled: scope !== null && asked.length > 0,
    staleTime: STALE_TIME_MS,
    refetchInterval: INTERVAL_MS,
    refetchOnWindowFocus: true,
    placeholderData: keepPreviousData,
  });

  return (reviewId: string): ReviewTicket | null => data?.[reviewId] ?? null;
}
